//! The carrier of work orders between two mobs of one gateway.
//!
//! An order between mobs is two halves, each in its own mob's WorkGraph and
//! each decided by Core's order service there: the SENDING half, which a
//! member of the offering mob offers to the other side of a declared pair,
//! and the RECEIVING half, which the other side offers to the pair's
//! accepting member and which names the sending half as the other side's
//! order. Core writes neither half for the other mob. This module is the
//! host code that does, and it is all of what crosses:
//!
//! - for a sending half that is offered and has no receiving half, it
//!   offers the receiving half in the accepting mob, as the host-built
//!   counterpart of the offering member;
//! - it brings the receiving half's decision back to the sending half, as
//!   the host-built counterpart of the accepting member: its accept, its
//!   decline with its reason, and its closure with the outcome and, for
//!   each piece of evidence the closure is bound to, the evidence's kind
//!   and a digest. The content of evidence never crosses;
//! - a half is bound to the two seats it was written for. A receiving
//!   half that is still offered when this host knows that the seat it was
//!   offered to, or the seat that offered it, has ended is taken back, and
//!   the sending half reads declined, in the same pass: a later holder of
//!   either name is no party of a half written for the earlier seat and
//!   reads nothing of it;
//! - an accepted receiving half whose holder's seat this host knows to
//!   have ended is ended by the other side's own sever of it, which ends
//!   the order alone (A HOLDER'S SEAT THAT ENDED, below), and the sending
//!   half is told what the receiving half became, in the same pass. A
//!   receiving half that an operator of its mob severed for that cause
//!   (Core's own sever in that mob, which releases the item there) is
//!   mirrored to the sending half likewise: the offerer reads its order
//!   severed with the cause `party_seat_ended`.
//!
//! WHAT DECIDES. Nothing here decides who may use a pair: every write goes
//! through Core's order service with this host's answers
//! ([`super::work_order_exchange_host`]), which admit a use only for the
//! row in force, between two mobs this gateway hosts, for the members the
//! row names or, where the row admits every member of its offering mob,
//! for the members of that mob. A member is named by the name its mob
//! holds it under, read from the order's own party; no name a request or
//! a model gave is read.
//!
//! IT LOADS NO MOB. A pass writes only where both mobs of a row are
//! loaded. A half whose other mob is not loaded, or whose accepting member
//! has no apply in this load of its mob, waits: a load begins with no
//! member marked, so loading the mob would deliver nothing by itself. The
//! operator's apply in that load starts a pass. Where a mob of a row is
//! not loaded, a pass still reads the row's orders, from the launch's one
//! WorkGraph store, to say what waits (WHAT IS NOT CARRIED, below).
//!
//! EVERY WRITE IS A REPLAY BY THE OTHER HALF'S ID. The receiving half is
//! offered under a key made from the sending order's id, and each mirrored
//! input under a key made from the receiving order's id, so a pass that is
//! repeated (after a commit, an apply, a restart between the offer and the
//! mirror) writes nothing twice. A pass that fails part way is tried again
//! by the next one; nothing is kept between passes but the orders
//! themselves.
//!
//! WHEN A PASS RUNS. After every committed step of an order an exchange
//! carries: Core's order service tells the host of each
//! (`WorkOrderHostFacts::exchange_order_moved`: an offer across, an accept,
//! a decline, a closure, an offer whose time ran out, on either half), and
//! the host's answer is to ask for a pass, off that call. At the
//! operator's apply, before it answers. When the entry of a mob leaves the
//! host's table (a destroyed mob's does). When a member's seat ends in a
//! mob this host hosts: the mob's own events say that a retirement
//! reached its record (a plain one, or that of the incarnation a new
//! placement replaced), that a member was reset, or that the mob was, and
//! the host asks for a pass once the mob's own answer about that seat
//! reads that it ended (a mob writes the event first and shows the end on
//! its roster after it; the host is woken by what the mob publishes, and
//! at a bound it asks all the same), for every such end and whatever
//! orders name the seat. No timer looks for an ended seat. Each of these is a
//! prompt and not the record: a notice that is lost when the process ends
//! between a commit and the call, and a seat's end the host was not told
//! of (its reader of the mob's events lagged, or the process was started
//! again), are made up for by the next pass any moved order or the
//! operator's apply starts, which reads the orders and the seats
//! themselves.
//!
//! WHAT IS NOT CARRIED. A pass keeps, for each row, what it left not
//! carried and why: an offer that has no receiving half, or a decision of
//! the other side that the sending half does not read yet, with the cause
//! (a mob of the row is not loaded; the accepting mob has no WorkGraph;
//! Core refused the carrier's input, with Core's code, read as
//! `order_refusal`; or a read or a store failed). It is kept in memory
//! only, written by the pass and by
//! nothing else, and replaced whole for a row by that row's next pass:
//! the orders are the record, and the first pass of a run says it again.
//! The operator's read of the exchange shows it under each pair, with the
//! cause; a follower of a pair is told of an offer that it is not yet
//! carried, and no cause.
//!
//! A pass keeps as well, for each row, the offered sending halves it read
//! with their receiving half: the offers it saw carried. From the two the
//! host answers Core, for the offering member's own read of its order,
//! whether the order's offer is carried: not yet for an offer the last
//! pass left not carried; carried only for an offer that pass saw
//! carried; and not known for every other (an order offered since that
//! pass, a run before its first pass, a pair this host carries no row
//! of). The answer reads what the pass kept and nothing else.
//!
//! Three more prompts start a pass, each an event and none a timer: the
//! exchange is opened; the entry of a mob comes to stand in the host's
//! table after a load; and an apply that began its record's write ends
//! with another answer than applied (the apply's door asks for a pass at
//! every end of such an apply, as it makes one before it answers
//! applied). Where the mob that was loaded is a row's accepting mob, the
//! pass at its load carries no offer to it by itself: the load begins
//! with no member of it marked, and the pass says that the offer is
//! refused until the operator applies. Where it is the row's offering
//! mob and the accepting member stands applied, that pass carries what
//! waited.
//!
//! ASK AGAIN. Where Core told the carrier to ask again
//! (`authority_not_known`), nothing was written, and nothing of an order
//! moves when the cause is over. Core's code does not tell the cause: it
//! is the answer where a mob's roster was being changed at that instant,
//! and where an answer of this host's own could not be read or is not
//! decided (a seat or an apply that could not be read, an apply inside
//! its record's write). The carrier does not tell them apart. Two events
//! ask for one pass each:
//!
//! - the next change one of the row's two mobs publishes. Each mob is
//!   followed from before the pass's first input, and what it published
//!   before then counts as seen: a change published during the pass is
//!   not missed, and one published before it wakes nothing;
//! - the rosters of the row's two mobs being free. The waiter takes the
//!   read side of each roster once and lets it go, which waits out a
//!   change of the roster that is in progress, and then asks for one
//!   pass; nothing is held when it asks. That wake is used once for a
//!   row. It is given back when a pass of the row is not told to ask
//!   again, and when one of the row's mobs publishes a change, and by
//!   nothing else: a cause that lasts costs one more pass and no further
//!   one.
//!
//! A STATED LIMIT of that: a mob does not publish a change for every
//! change of its roster (its publish is not tied to the roster's write
//! side). Where the cause ends after the row's wake by the rosters was
//! used, and nothing is published, the order is carried by the next pass
//! another prompt starts (a moved order, the operator's apply). Until
//! then the operator's read shows it not carried, refused with Core's
//! code, and the member that offered it reads `not_yet`.
//!
//! A PAIR THAT IS GONE. Where the host removed a pair (or declared its id
//! again with other parties), and where the other mob of a pair is a mob
//! this host destroyed (its mob set's own record of the destroy, with no
//! mob under the id since), every half still open under the pair is
//! ended by the HOST's own sever of it (Core's `sever_order`, made by no
//! party, under this host's origin and the pair's exchange id): the order
//! reads severed with the cause `exchange_withdrawn` to its party. That is
//! all it ends. Nothing is done to the receiving mob's item: no release,
//! no stop of its attention, no close, no reassignment; a claim that is
//! live goes on under its own rules. The open halves are found by Core's
//! own listing for the host's sever, in each graph, at the row's
//! generation and whatever member offered them: a member that offered
//! under a row of every member may be gone, and no name is needed to find
//! its half. Each sever is made under one
//! reference per row (the pair's id and the row's generation), so a pass
//! that is repeated is answered from the first. Once neither graph holds an
//! open half of a removed row, the row is settled in the host's table. A
//! mob that is merely not loaded is read at its load, not before.
//!
//! WHAT OF AN OFFER CROSSES. Of what the offering member wrote: the
//! fields the row discloses (`disclose`: title, description, terms; a row
//! that names none discloses all three), and no other. A title that is
//! not disclosed is replaced by one that names the pair; a description
//! and terms that are not disclosed are left out, so the receiving half
//! states no time, no lease and no note of the offerer's.
//!
//! Beside those fields the receiving half states what it is made of,
//! whatever the row discloses: that it is an assignment under the pair
//! (the pair's id and the row's generation); the name the offering mob
//! holds the offering member under, as the half's offerer on the other
//! side (the declaration names that member, or admits every member of its
//! mob: the accepting side must be able to tell who offered, and the host
//! declared the row); and the sending order's id,
//! as the half's reference to the other side's order (every write is
//! keyed by it, and an accept is checked against the order it names).
//! `disclose` does not govern these three: they are not fields of an
//! offer.
//!
//! A STATED LIMIT follows from the fields: `disclose` is literal, the time
//! included. An offer whose terms are not disclosed has no time on the
//! other side: it is not ended there when the sending half's time passes,
//! and it stands until the accepting member decides it or the host removes
//! the pair. A host that wants the offer's time to bound the other side
//! discloses the terms.
//!
//! Back to the offerer come the decision, a reason the member it offered
//! to stated on the receiving half (said to the other side: a decline's,
//! a closure's), the closure's outcome and, for each piece of evidence,
//! its kind and a digest (never the evidence). With a completed closure
//! comes the result text its holder stated: what the holder says to the
//! other side of what it did, in its own words. A closure's reason is the
//! reason of the closure itself, and no earlier step's.
//!
//! AN OFFER'S TIME. A sending half is decided on the other side, its time
//! included: Core ends none by itself. Where the receiving half's offer
//! ran out (Core records that at the input that meets it), and where the
//! time ran out before the half was carried at all, the sending half reads
//! declined with the reason code `offer_expired` and a note that says
//! which.
//!
//! One more end of a half whose other half cannot answer: a sending half
//! that was accepted and whose receiving half the accepting mob's graph
//! holds no longer is severed the same way. Nothing this host does takes
//! an order out of a graph: a mob's graph is its realm of the launch's
//! WorkGraph, a destroy of the mob removes nothing of it, and a mob made
//! again under the id reads the orders of the mob before it (their seats
//! are of an earlier incarnation, which the host knows to have ended: A
//! HOLDER'S SEAT THAT ENDED, below). So this end is for a graph that lost
//! the half, as a store that was replaced or restored without it.
//!
//! A HALF HANDED ON. Where the accepting member hands the item on to a
//! colleague of its own mob, Core closes the receiving half as handed over
//! and names the successor order. The sending half stays accepted: the
//! work is still held. A pass follows the successors to the order the work
//! is held under now and tells the sending half what that order came to:
//! its closure (the outcome, and kinds and digests of its evidence), or
//! that it ended with its holder gone. No reason comes back from it: what
//! a member states on an order between two members of its own mob is said
//! to a colleague, and neither its note nor its code is the other side's
//! to read. Whether the order judged is such a one is told by the orders'
//! ids, never by a text. A successor is an order
//! between two members of the accepting mob, of which the other side is no
//! party: the carrier reads it by its id as a host principal of its own,
//! and nothing of it crosses but that end. Core tells the host of a step
//! of a successor order as it tells it of an order the pair carries, so
//! the pass that brings the end back is started by that step. Where a mob
//! of the row is not loaded, the pass follows the successors in the store
//! all the same, and writes nothing: an end of the work that the sending
//! half does not read yet is said as a decision not carried, and work
//! that is still held is said as nothing.
//!
//! A ROW OF EVERY MEMBER. A row may admit every member of its offering mob
//! in place of naming them. It is carried as a row of named members is:
//! the offering member is read from the sending half's own party, and its
//! name is the receiving half's offerer on the other side. Such a row is a
//! scope, not a grant beyond it: the members of that one mob that it seats
//! as active at the operator's apply (a member whose retirement is under
//! way is not marked; a temporary helper the mob seats is), each from the
//! seat that apply marked in this load, to the row's one accepting member.
//!
//! A HOLDER'S SEAT THAT ENDED. An accepted half is held from the seat that
//! accepted it. Where this host KNOWS that seat to have ended (the member's
//! retirement is on its mob's record, or the member was placed again; a
//! retirement that is still under way has ended no seat), a pass ends the
//! receiving half by the other side's own sever of it, as that half's
//! offerer. That ends the ORDER and nothing else: for an input of the other
//! side of a pair Core releases nothing, so the item in the accepting mob,
//! its claim and its attention stay exactly as they were and go on under
//! that mob's own lease and retirement rules. The pass then reads the half
//! again and brings back what it BECAME, never what it asked for: a half
//! that reads severed with the cause `party_seat_ended` is mirrored by the
//! other side's sever of the sending half, which reads the same; a half
//! whose holder held the item no longer (its claim was released or ran out,
//! or the item was ended outside the order) reads lapsed, and the sending
//! half is closed as failed, as for every half that ended with its holder
//! gone. Where the carrier has not yet, an operator of that mob may still
//! sever the half there, which releases the item. Nothing is written where
//! the end is not known: a seat that stands, a record that does not say
//! that it ended, and a roster that could not be read at that moment leave
//! both halves accepted, and a later pass asks again. ONE STATED LIMIT.
//! Work that was handed on is held under a successor order between two
//! members of the accepting mob, of which the other side is no party: the
//! carrier ends nothing for the end of that holder's seat. An operator of
//! that mob may sever the successor, and that end is brought back as every
//! end of a successor is.
//!
//! AN OFFER TAKEN BACK. An offer across is decided on the other side, so
//! its offerer cannot end it; it asks. Core records the offering member's
//! withdraw of a still-offered sending half as a request, a step of its
//! own that leaves the half offered, and tells the host. A pass carries
//! the request to the other side as what it is there: the withdrawal of
//! the receiving half by its offerer, which the carrier is in that mob. It
//! states the typed cause of the request where the request states one and
//! never its note: the carrier reads the sending half as the other side
//! reads it, and Core shows that reader no note. The pass then reads the
//! receiving half again and brings back what it BECAME, never what it
//! asked for:
//!
//! - withdrawn: the sending half is ended by the other side's own withdraw
//!   of it, which honours the request, and reads withdrawn;
//! - accepted or declined, where the accepting member decided first: that
//!   decision is mirrored as ever, one version on, and the request stays
//!   on the record of the sending half;
//! - expired, where the receiving half's stated time had run out (Core
//!   records that at the withdrawal that meets it): the sending half reads
//!   declined with the reason code `offer_expired`, as every offer across
//!   whose time ran out on the other side.
//!
//! The sending half's own stated time ends nothing here, as everywhere on
//! a sending half: a request honoured after it is recorded as what it is,
//! a withdrawal. So under a pair that discloses no terms (the receiving
//! half then states no time) an offer asked back reads withdrawn whenever
//! it is asked back. A request made before the offer was carried at all is
//! honoured at once, and nothing is offered to the other side. A request
//! ends nothing by itself: while the other mob is not loaded, or the
//! receiving half cannot be written to, both halves stay offered and a
//! later pass asks again.
//!
//! NOT CARRIED YET, a stated limit: a pair whose other mob is another
//! gateway's.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};

use meerkat::{
    OfferWorkOrderRequest, ProposedWorkItem, SeverWorkOrderRequest, WorkActor, WorkAdmissionKey,
    WorkCounterpartOrderRef, WorkCounterpartPartyRef, WorkExchangeGraphReading, WorkExchangeId,
    WorkGraphService, WorkOrderCarried, WorkOrderCloseOutcome, WorkOrderDesignation,
    WorkOrderError, WorkOrderEvidenceRef, WorkOrderFilter, WorkOrderId, WorkOrderInput,
    WorkOrderInputRequest, WorkOrderParty, WorkOrderRead, WorkOrderReason, WorkOrderReasonCode,
    WorkOrderRole, WorkOrderSeverCause, WorkOrderSeverOrigin, WorkOrderSeverReference,
    WorkOrderState, WorkOrderStep, WorkOrderSubject, WorkOwnerKey, WorkSeatEndFact,
};
use meerkat_mob::{AgentIdentity, MobHandle, MobId, MobMachineStateChanges};
use sha2::{Digest, Sha256};

use super::work_order_exchange_host::{WorkOrderHost, named_to_the_other_side};
use crate::work_order_exchange::{CarriedRow, DisclosedField};

/// The host principal the carrier reads a successor order as: its own, and
/// no caller's. It is bound with the operator's mark for the read of one
/// order by its id, and for nothing else.
const CARRIER_PRINCIPAL: &str = "work-order-carrier";

/// How many hand-overs of one receiving half the carrier follows. A longer
/// chain is not followed, and the pass says so.
const HAND_OVERS_FOLLOWED: usize = 64;

/// Whether `order` ended by a hand-over: its holder handed the item on,
/// and a successor order holds it.
fn was_handed_over(order: &WorkOrderRead) -> bool {
    order.state == WorkOrderState::Closed
        && order
            .closure
            .as_ref()
            .is_some_and(|closure| closure.outcome == WorkOrderCloseOutcome::HandedOver)
}

/// Which way something the carrier did not carry was to go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NotCarriedDirection {
    /// An offer: the sending half is offered and the accepting mob's graph
    /// holds no receiving half of it.
    Offer,
    /// A decision: what the other side did to the receiving half (its
    /// accept, its decline, its closure, its end) is not on the sending
    /// half yet.
    Decision,
}

impl NotCarriedDirection {
    /// The name on the wire.
    const fn as_str(self) -> &'static str {
        match self {
            Self::Offer => "offer",
            Self::Decision => "decision",
        }
    }
}

/// Why a pass did not carry something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NotCarriedCause {
    /// The offering mob is not loaded, or is loaded with no WorkGraph: a
    /// pass writes only where both mobs of a row are loaded.
    OfferingMobNotLoaded,
    /// The accepting mob is not loaded.
    AcceptingMobNotLoaded,
    /// The accepting mob is loaded and has no WorkGraph.
    AcceptingMobHasNoWorkGraph,
    /// Core refused the carrier's input, with this code.
    Refused(&'static str),
    /// A read or a store failed; the host's log holds what it said.
    Failed,
}

impl NotCarriedCause {
    /// The name on the wire.
    const fn as_str(self) -> &'static str {
        match self {
            Self::OfferingMobNotLoaded => "offering_mob_not_loaded",
            Self::AcceptingMobNotLoaded => "accepting_mob_not_loaded",
            Self::AcceptingMobHasNoWorkGraph => "accepting_mob_has_no_workgraph",
            Self::Refused(_) => "refused",
            Self::Failed => "failed",
        }
    }
}

/// One thing a pass left not carried under a row: an order of the offering
/// mob (the sending half), which way, and why. The orders are the record
/// of what waits; this is what the last pass saw of it, and only the pass
/// knows the cause.
#[derive(Clone)]
pub(super) struct NotCarried {
    direction: NotCarriedDirection,
    /// The sending half.
    order: WorkOrderId,
    cause: NotCarriedCause,
}

/// What a pass that did not fail at it made of one sending half.
#[derive(Default)]
struct HalfPassed {
    /// What it left not carried of the half: a refusal of Core's.
    left: Option<NotCarried>,
    /// The half is offered and the pass read it with its receiving half:
    /// its offer is carried.
    offer_carried: bool,
}

/// What one pass saw of the sending halves of a row.
#[derive(Default)]
struct RowPassed {
    /// What it left not carried.
    left: Vec<NotCarried>,
    /// The offered sending halves it read with their receiving half, by
    /// order id: the offers it saw carried.
    offers_carried: BTreeSet<String>,
}

/// What the mob `mob` publishes from now on: its change signal, for which
/// everything the mob published up to now counts as seen. The signal a
/// mob's handle gives out has seen nothing of what the mob published
/// since the handle was made, so its first wait would answer at once.
/// One poll that waits for nothing takes that as seen, outside the task's
/// budget so that the poll is made; a mob whose actor is gone answers its
/// follower that it is, at the wait.
fn followed_from_now(mob: &MobHandle) -> MobMachineStateChanges {
    let mut changes = mob.machine_state_changes();
    let _ = futures::FutureExt::now_or_never(tokio::task::unconstrained(changes.changed()));
    changes
}

/// Whether `left` is something Core told the carrier to ask again for.
fn told_to_ask_again(left: &NotCarried) -> bool {
    left.cause == NotCarriedCause::Refused(meerkat::WorkOrderRefusal::AuthorityNotKnown.code())
}

/// The receiving side of one sending half, as a pass reads it: the
/// accepting mob's service bound as the offering member's counterpart, the
/// sending half's id as that side names it, and the receiving half where
/// that graph holds one.
struct ReceivingSide {
    outbox: WorkGraphService,
    theirs: WorkCounterpartOrderRef,
    received: Option<WorkOrderRead>,
}

/// What the host keeps of its carrier between passes: whether a pass runs
/// and whether another is owed, what the last pass left not carried and
/// which offers it saw carried, the mobs whose next published change a
/// pass waits for, and the rows whose one wake by their mobs' rosters is
/// used.
#[derive(Default)]
pub(super) struct CarrierState {
    /// One pass at a time.
    passing: tokio::sync::Mutex<()>,
    /// A pass was asked for and has not started.
    owed: AtomicBool,
    /// What the last pass of each row left not carried, by the row's pair
    /// id and generation. Memory only, written by a pass and by nothing
    /// else, replaced whole for a row by that row's next pass.
    not_carried: std::sync::Mutex<BTreeMap<(String, u64), Vec<NotCarried>>>,
    /// The offered sending halves the last pass of each row read with
    /// their receiving half, by the row's pair id and generation and by
    /// order id. Memory only, written by a pass and by nothing else,
    /// replaced whole for a row by that row's next pass, together with
    /// what that pass left not carried. An order a pass read as offered
    /// with its receiving half stays in it until that row's next pass,
    /// also where the same pass went on to move the order: Core asks only
    /// about an order that is still offered.
    offers_carried: std::sync::Mutex<BTreeMap<(String, u64), BTreeSet<String>>>,
    /// The mobs, by id, whose next published change a pass waits for: one
    /// wait for a mob at a time.
    awaiting: std::sync::Mutex<BTreeSet<String>>,
    /// The rows, by pair id and generation, whose one wake by their mobs'
    /// rosters is used, each with the ids of its two mobs. Such a row is
    /// given no further wake of that kind until a pass of it is not told
    /// to ask again, or one of its mobs publishes a change.
    roster_wake_used: std::sync::Mutex<BTreeMap<(String, u64), [String; 2]>>,
    /// How many waits for the rosters of a row's mobs are in flight:
    /// begun, and not yet turned into the pass they ask for. For a row
    /// that waits for the carrier to come to rest.
    #[cfg(test)]
    roster_waits_in_flight: std::sync::atomic::AtomicUsize,
    /// A row holds the carrier: a pass does nothing while it is held.
    #[cfg(test)]
    held: AtomicBool,
    /// How often a pass was asked for at a seat's end, for a row that
    /// waits for the one its own seat end asks for.
    #[cfg(test)]
    seat_end_asks: std::sync::atomic::AtomicUsize,
    /// How often the host, told of a seat's end, found that the mob did
    /// not say yet that the seat ended and waited for it to, for a row
    /// that holds a mob in between.
    #[cfg(test)]
    seat_end_waits: std::sync::atomic::AtomicUsize,
    /// What the passes were refused or failed at, for a row to print.
    #[cfg(test)]
    notes: std::sync::Mutex<Vec<String>>,
}

/// One loaded mob as the carrier uses it: its handle and its WorkGraph.
pub(super) struct LoadedGraph {
    pub(super) mob: MobHandle,
    pub(super) service: WorkGraphService,
}

fn text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// Every order `service`'s bound actor is a party of that `filter` selects.
async fn orders(
    service: &WorkGraphService,
    filter: &WorkOrderFilter,
) -> Result<Vec<WorkOrderRead>, String> {
    let mut found = Vec::new();
    let mut cursor = None;
    loop {
        let mut page = filter.clone();
        page.cursor = cursor;
        let (mut orders, next) = service.orders_page(page).await.map_err(text)?;
        found.append(&mut orders);
        match next {
            Some(next) => cursor = Some(next),
            None => return Ok(found),
        }
    }
}

/// The filter of the sending halves of the pair `exchange` that are still
/// open, as the accepting side's counterpart reads them: offered or
/// accepted.
fn open_halves(exchange: &WorkExchangeId) -> WorkOrderFilter {
    let mut open = WorkOrderFilter::default();
    open.mine = Some(WorkOrderRole::Acceptor);
    open.exchange = Some(exchange.clone());
    open.states = [WorkOrderState::Offered, WorkOrderState::Accepted]
        .into_iter()
        .collect();
    open
}

/// The orders still open under the pair `row` in `graph`, at the row's
/// generation: Core's listing for the host's own sever, read to its end.
/// The listing finds an order by the exchange its party on the other side
/// was pinned to, whatever member offered it and whether or not that
/// member is still seated, and it lists every generation of the exchange:
/// a row is one of them.
async fn open_halves_of(row: &CarriedRow, graph: &LoadedGraph) -> Result<Vec<WorkOrderId>, String> {
    let exchange = WorkExchangeId::new(row.pair.as_str()).map_err(text)?;
    let listing = graph
        .service
        .clone()
        .with_sever_origin(WorkOrderSeverOrigin::ThisHost, exchange);
    let mut open = Vec::new();
    let mut cursor = None;
    loop {
        let (page, next) = listing
            .orders_of_the_withdrawn_exchange(None, cursor)
            .await
            .map_err(text)?;
        open.extend(
            page.into_iter()
                .filter(|half| half.generation == row.generation)
                .map(|half| half.order_id),
        );
        match next {
            Some(next) => cursor = Some(next),
            None => return Ok(open),
        }
    }
}

impl WorkOrderHost {
    /// An input the carrier made (`what`): committed, replayed, and
    /// refused by Core are all an end of this pass's try (a refusal waits
    /// for what it stands on: a mark, a seat, the pair) and the refusal is
    /// logged; anything else is a failure the next pass tries again. The
    /// answer is Core's code where Core refused, for the pass to keep as
    /// the cause of what it did not carry.
    fn tried<T>(
        &self,
        what: &str,
        outcome: Result<T, WorkOrderError>,
    ) -> Result<Option<&'static str>, String> {
        match outcome {
            Ok(_) => Ok(None),
            Err(WorkOrderError::Refused(refusal)) => {
                tracing::debug!(
                    what,
                    refusal = %refusal,
                    "Core refused an input of the carrier of work orders between two mobs"
                );
                self.note(|| format!("{what}: refused: {refusal}"));
                Ok(Some(refusal.code()))
            }
            Err(error) => Err(format!("{what}: {error}")),
        }
    }

    /// What the last pass left not carried under the row `pair` at
    /// `generation`, for the operator's read of the exchange: each entry
    /// names the sending half, the direction, the cause and, where Core
    /// refused, Core's code as `order_refusal` (the member is left out for
    /// every other cause).
    pub(crate) fn not_carried_json(&self, pair: &str, generation: u64) -> Vec<serde_json::Value> {
        self.carrier
            .not_carried
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&(pair.to_string(), generation))
            .into_iter()
            .flatten()
            .map(|left| {
                let mut entry = serde_json::Map::new();
                entry.insert("order_id".to_string(), left.order.as_str().into());
                entry.insert("direction".to_string(), left.direction.as_str().into());
                entry.insert("cause".to_string(), left.cause.as_str().into());
                if let NotCarriedCause::Refused(refusal) = left.cause {
                    entry.insert("order_refusal".to_string(), refusal.into());
                }
                serde_json::Value::Object(entry)
            })
            .collect()
    }

    /// The sending halves under the pair `pair` whose offer the last pass
    /// left not carried, by order id, for a follower's read: that an offer
    /// is not yet carried, and nothing of why.
    pub(crate) fn offers_not_carried(&self, pair: &str) -> Vec<String> {
        self.carrier
            .not_carried
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|((of_pair, _), _)| of_pair == pair)
            .flat_map(|(_, left)| left)
            .filter(|left| left.direction == NotCarriedDirection::Offer)
            .map(|left| left.order.as_str().to_string())
            .collect()
    }

    /// Whether the offer of the sending half `order` under the pair `pair`
    /// is carried, as the last pass saw it, for the offering member's own
    /// read of its order: "not yet" for an order that pass left not
    /// carried as an offer; "carried" only for an order that pass read,
    /// still offered, with its receiving half; "not known" for every other
    /// (an order offered since that pass, a run before its first pass, a
    /// pair this host carries no row of). It reads what the pass kept: no
    /// store is read, nothing is written and no pass is asked for. The
    /// pair's generation is not read: an order's id names one sending half
    /// under the pair, whatever generation its row is carried at.
    pub(super) fn offer_as_last_passed(&self, pair: &str, order: &str) -> WorkOrderCarried {
        // The guard of what is not carried first, as where a pass keeps
        // what it saw: the two are read as one pass left them.
        let kept = self
            .carrier
            .not_carried
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let seen = self
            .carrier
            .offers_carried
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let not_yet = kept
            .iter()
            .filter(|((of_pair, _), _)| of_pair == pair)
            .flat_map(|(_, left)| left)
            .any(|left| {
                left.direction == NotCarriedDirection::Offer && left.order.as_str() == order
            });
        let carried = seen
            .iter()
            .any(|((of_pair, _), orders)| of_pair == pair && orders.contains(order));
        if not_yet {
            WorkOrderCarried::NotYet
        } else if carried {
            WorkOrderCarried::Carried
        } else {
            WorkOrderCarried::NotKnown
        }
    }

    /// Keep what this pass saw under `row`, in place of what the pass
    /// before it saw: what it left not carried, and the offers it saw
    /// carried. A refusal of Core's that is new, or whose code changed, is
    /// logged once: the pair, the generation and Core's code, and nothing
    /// of the order or of who it was offered to, so the line is the same
    /// whatever the accepting name is.
    fn keep_what_the_pass_saw(&self, row: &CarriedRow, passed: RowPassed) {
        let RowPassed {
            left,
            offers_carried,
        } = passed;
        let key = (row.pair.clone(), row.generation);
        let before = {
            let mut kept = self
                .carrier
                .not_carried
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            // The offers seen carried are replaced under the guard of what
            // is not carried, taken first here and where the two are read:
            // no read finds the one replaced and not the other.
            let mut seen = self
                .carrier
                .offers_carried
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if offers_carried.is_empty() {
                seen.remove(&key);
            } else {
                seen.insert(key.clone(), offers_carried);
            }
            if left.is_empty() {
                kept.remove(&key)
            } else {
                kept.insert(key, left.clone())
            }
        }
        .unwrap_or_default();
        for now in &left {
            let NotCarriedCause::Refused(refusal) = now.cause else {
                continue;
            };
            let told = before.iter().any(|was| {
                was.order == now.order && was.direction == now.direction && was.cause == now.cause
            });
            if !told {
                tracing::warn!(
                    pair = row.pair,
                    generation = row.generation,
                    refusal,
                    "Core refused an input of the carrier of work orders between two mobs; it is \
                     not carried"
                );
            }
        }
    }

    /// Ask for one pass once `woke` answers that the mob `mob` published a
    /// change: the wait of a pass that Core told to ask again. A change the
    /// mob published gives every row of that mob its wake by the rosters
    /// back. One wait stands for a mob at a time, and it ends with no pass
    /// where the mob's actor is gone. Outside a runtime nothing waits.
    fn carry_after_the_next_change_of(
        &self,
        mob: &MobId,
        woke: impl Future<Output = bool> + Send + 'static,
    ) {
        let awaited = mob.to_string();
        if !self.awaited_mobs().insert(awaited.clone()) {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            self.awaited_mobs().remove(&awaited);
            return;
        };
        let host = self.clone();
        runtime.spawn(async move {
            let published = woke.await;
            host.awaited_mobs().remove(&awaited);
            if published {
                host.rows_whose_roster_wake_is_used()
                    .retain(|_, mobs| !mobs.contains(&awaited));
                host.carry_soon();
            }
        });
    }

    /// Ask for one pass once the rosters of `mobs` are free: the other
    /// wait of a pass of `row` that Core told to ask again, used once for
    /// the row until it is given back ([`CarrierState`]). The read side of
    /// each roster is taken once and let go, by the mob's own listing of
    /// its members, which waits out a change of that roster that is in
    /// progress; nothing is held when the pass is asked for. A mob does
    /// not publish a change for every change of its roster, so this is
    /// the wake for a roster that was being changed when Core asked.
    /// Outside a runtime nothing waits.
    fn carry_once_the_rosters_are_free(&self, row: &CarriedRow, mobs: [&LoadedGraph; 2]) {
        let used = [mobs[0].mob.mob_id(), mobs[1].mob.mob_id()].map(ToString::to_string);
        if self
            .rows_whose_roster_wake_is_used()
            .insert((row.pair.clone(), row.generation), used)
            .is_some()
        {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let host = self.clone();
        let rosters = mobs.map(|graph| graph.mob.clone());
        #[cfg(test)]
        self.carrier
            .roster_waits_in_flight
            .fetch_add(1, Ordering::AcqRel);
        runtime.spawn(async move {
            for mob in rosters {
                drop(mob.list_all_members().await);
            }
            host.carry_soon();
            // Counted until the pass is asked for, so that no moment
            // lies between the two at which nothing of the carrier's
            // is under way.
            #[cfg(test)]
            host.carrier
                .roster_waits_in_flight
                .fetch_sub(1, Ordering::AcqRel);
        });
    }

    /// The rows whose one wake by their mobs' rosters is used.
    fn rows_whose_roster_wake_is_used(
        &self,
    ) -> std::sync::MutexGuard<'_, BTreeMap<(String, u64), [String; 2]>> {
        self.carrier
            .roster_wake_used
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The mobs whose next published change a pass waits for.
    fn awaited_mobs(&self) -> std::sync::MutexGuard<'_, BTreeSet<String>> {
        self.carrier
            .awaiting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Keep `note` for a row to print; outside a test build nothing is
    /// kept and the note is not made.
    fn note(&self, note: impl FnOnce() -> String) {
        #[cfg(test)]
        {
            if let Ok(mut notes) = self.carrier.notes.lock() {
                notes.push(note());
            }
        }
        #[cfg(not(test))]
        {
            let _ = (self, note);
        }
    }

    /// What the passes were refused or failed at so far.
    #[cfg(test)]
    pub(crate) fn carrier_notes(&self) -> Vec<String> {
        self.carrier
            .notes
            .lock()
            .map(|notes| notes.clone())
            .unwrap_or_default()
    }

    /// Ask for a pass ([`Self::carry_soon`]) where this host carries a
    /// row at all: when the entry of a mob leaves the host's table. A host
    /// with no row between two of its mobs starts nothing.
    pub(super) fn carry_soon_where_rows_are_carried(&self) {
        if self.carries_rows() {
            self.carry_soon();
        }
    }

    /// Ask for a pass where a member's seat ended in a mob this host
    /// hosts: the mob's own events said so. It is asked for every such
    /// end, whether or not an order names the seat: that costs one owed
    /// pass at most, and nothing where no row is carried. The pass reads
    /// the seat's end itself, from the host's answers, so a prompt that
    /// comes early, late or twice ends nothing wrongly.
    pub(super) fn carry_soon_for_an_ended_seat(&self) {
        self.carry_soon_where_rows_are_carried();
        #[cfg(test)]
        self.carrier.seat_end_asks.fetch_add(1, Ordering::AcqRel);
    }

    /// The host was told of a seat's end and the mob does not say yet that
    /// the seat ended: the host waits for what the mob publishes next.
    /// Counted for a row; outside a test build nothing is kept.
    pub(super) fn waits_for_a_seats_end(&self) {
        #[cfg(test)]
        self.carrier.seat_end_waits.fetch_add(1, Ordering::AcqRel);
        #[cfg(not(test))]
        {
            let _ = self;
        }
    }

    /// How often a pass was asked for at a seat's end so far.
    #[cfg(test)]
    pub(crate) fn seat_end_asks(&self) -> usize {
        self.carrier.seat_end_asks.load(Ordering::Acquire)
    }

    /// How often the host, told of a seat's end, waited so far for the mob
    /// to say that the seat ended.
    #[cfg(test)]
    pub(crate) fn seat_end_waits(&self) -> usize {
        self.carrier.seat_end_waits.load(Ordering::Acquire)
    }

    /// Whether a pass that was asked for has not started yet.
    #[cfg(test)]
    pub(crate) fn pass_owed(&self) -> bool {
        self.carrier.owed.load(Ordering::Acquire)
    }

    /// Ask for a pass of the carrier, soon and off this call: the host's
    /// answer to Core's notice of a moved order. It waits for nothing and
    /// cannot fail. Asked again before the pass starts, it is the same
    /// pass. Outside a runtime nothing is started: the next notice or
    /// apply asks again.
    pub(crate) fn carry_soon(&self) {
        if self.carrier.owed.swap(true, Ordering::AcqRel) {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            self.carrier.owed.store(false, Ordering::Release);
            return;
        };
        let host = self.clone();
        runtime.spawn(async move {
            host.carry().await;
        });
    }

    /// One pass of the carrier, now: every row in force between two mobs
    /// this gateway hosts, both loaded. One pass runs at a time.
    pub(crate) async fn carry(&self) {
        let _one_at_a_time = self.carrier.passing.lock().await;
        self.carrier.owed.store(false, Ordering::Release);
        #[cfg(test)]
        if self.carrier.held.load(Ordering::Acquire) {
            return;
        }
        let Ok(exchange) = self.exchange().await else {
            return;
        };
        // The exchange is asked once per pass for the apply its lifecycle
        // owes, and makes one only where the lifecycle says so. What can
        // be owed is one more apply of a declaration an operator of this
        // run gave, whose apply ended with no known end (the outcome is
        // not known, or no apply of this run has answered at a table that
        // holds the declaration). What that apply then puts in force is
        // carried by this same pass. Nothing is applied from the record
        // alone: a table this run did not declare, with no apply of this
        // run owed, stays in force for nobody until an operator applies,
        // and the pass warns of it where a seat an apply of this run
        // pinned stands under it.
        match exchange
            .apply_again_what_a_lost_write_owes(self.seats())
            .await
        {
            Some(Err(error)) => {
                if matches!(
                    error,
                    crate::work_order_exchange::ExchangeApplyError::Refused(_)
                ) {
                    tracing::warn!(
                        %error,
                        "a work order exchange declaration whose record's write had no known \
                         outcome was refused when it was applied again; it is owed no more, \
                         and no later pass applies it"
                    );
                } else {
                    tracing::warn!(
                        %error,
                        "a work order exchange declaration whose record's write had no known \
                         outcome was not applied again; its apply stays owed, and each pass \
                         makes one more attempt until one answers, or until an operator's \
                         apply answers or ends with no known outcome and takes its place; an \
                         operator's apply that is refused or not recorded leaves it owed"
                    );
                }
            }
            None if exchange.stands_pinned_under_a_table_no_apply_is_owed_for() => {
                tracing::warn!(
                    "the work order exchange's record holds a table this run did not \
                     declare, and no apply of this run is owed: no pair of it is in force, \
                     an offer to a member an apply of this run pinned is told to ask again, \
                     and no pass applies it; an operator's apply of a declaration ends it"
                );
            }
            Some(Ok(_)) | None => {}
        }
        let rows = exchange.carried_rows();
        for row in &rows {
            // What the row's pass saw (what it left not carried, and the
            // offers it saw carried) is kept in place of what the pass
            // before it saw. A row whose orders could not be listed keeps
            // what was kept: nothing was read of it.
            match self.carry_row(row).await {
                Ok((passed, failure)) => {
                    // A pass of the row that was not told to ask again
                    // gives the row its wake by the rosters back.
                    if !passed.left.iter().any(told_to_ask_again) {
                        self.rows_whose_roster_wake_is_used()
                            .remove(&(row.pair.clone(), row.generation));
                    }
                    self.keep_what_the_pass_saw(row, passed);
                    if let Some(detail) = failure {
                        tracing::warn!(
                            pair = row.pair,
                            detail,
                            "a work order was not carried between two mobs; the next pass tries \
                             again"
                        );
                        self.note(|| format!("{}: failed: {detail}", row.pair));
                    }
                }
                Err(detail) => {
                    tracing::warn!(
                        pair = row.pair,
                        detail,
                        "a work order was not carried between two mobs; the next pass tries again"
                    );
                    self.note(|| format!("{}: failed: {detail}", row.pair));
                }
            }
        }
        // A row that is carried no more has nothing not carried, no offer
        // seen carried and no wake that is used.
        self.rows_whose_roster_wake_is_used()
            .retain(|(pair, generation), _| {
                rows.iter()
                    .any(|row| row.pair == *pair && row.generation == *generation)
            });
        self.carrier
            .not_carried
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|(pair, generation), _| {
                rows.iter()
                    .any(|row| row.pair == *pair && row.generation == *generation)
            });
        self.carrier
            .offers_carried
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|(pair, generation), _| {
                rows.iter()
                    .any(|row| row.pair == *pair && row.generation == *generation)
            });
        // The rows the host removed: every half still open under one is
        // severed, and a row with none left in either graph is settled.
        // The exchange is handed what this pass read of the two graphs;
        // it is asked to settle only where both were read and neither
        // holds an open half.
        for row in exchange.withdrawn_rows() {
            match self.sever_the_halves_of(&row).await {
                Ok(Some((sending, receiving)))
                    if sending != WorkExchangeGraphReading::HoldsOpen
                        && receiving != WorkExchangeGraphReading::HoldsOpen =>
                {
                    if let Err(error) = exchange
                        .settle_withdrawn(&row.pair, row.generation, sending, receiving)
                        .await
                    {
                        tracing::warn!(
                            pair = row.pair,
                            %error,
                            "a removed work order pair was not settled; the next pass tries again"
                        );
                    }
                }
                Ok(_) => {}
                Err(detail) => {
                    tracing::warn!(
                        pair = row.pair,
                        detail,
                        "a half of a removed work order pair was not severed"
                    );
                    self.note(|| format!("{}: sever failed: {detail}", row.pair));
                }
            }
        }
    }

    /// The host's own sever of the half `order` in `graph`, for the pair
    /// `row`: made by no party, under this host's origin, the pair's
    /// exchange id and the row's one reference. It ends the order and
    /// nothing else. A half that has ended already is done. The answer is
    /// Core's code where Core refused the sever.
    async fn sever_the_half(
        &self,
        row: &CarriedRow,
        graph: &LoadedGraph,
        order: &WorkOrderId,
    ) -> Result<Option<&'static str>, String> {
        let exchange = WorkExchangeId::new(row.pair.as_str()).map_err(text)?;
        let reference = WorkOrderSeverReference::new(format!("{}@{}", row.pair, row.generation))
            .map_err(text)?;
        self.tried(
            "the host's sever of a half of a pair that is gone",
            graph
                .service
                .clone()
                .with_sever_origin(WorkOrderSeverOrigin::ThisHost, exchange)
                .sever_order(SeverWorkOrderRequest::new(order.clone(), reference))
                .await,
        )
    }

    /// Sever every half still open under the pair `row`, in each of its two
    /// mobs' graphs this host can read, and answer what was then read of
    /// the two graphs, the offering mob's first: a graph read again after
    /// its severs is clear or holds an open half, and the graph of a mob
    /// this host serves no more is gone with its mob. A mob that is not
    /// loaded is not read, and the answer is `None`: nothing is said of
    /// the row.
    ///
    /// The open halves of a graph are read from Core's listing for the
    /// host's own sever ([`open_halves_of`]), in both graphs and for every
    /// row alike: no counterpart is bound for a member, so a half is found
    /// whoever offered it, also under a row that names no member.
    async fn sever_the_halves_of(
        &self,
        row: &CarriedRow,
    ) -> Result<Option<(WorkExchangeGraphReading, WorkExchangeGraphReading)>, String> {
        let mut read = [None, None];
        for (reading, mob) in read
            .iter_mut()
            .zip([row.offerer_mob.as_str(), row.acceptor_mob.as_str()])
        {
            let mob = MobId::from(mob);
            *reading = match self.loaded_graph(&mob) {
                Some(graph) => {
                    for half in open_halves_of(row, &graph).await? {
                        self.sever_the_half(row, &graph, &half).await?;
                    }
                    if open_halves_of(row, &graph).await?.is_empty() {
                        Some(WorkExchangeGraphReading::Clear)
                    } else {
                        Some(WorkExchangeGraphReading::HoldsOpen)
                    }
                }
                None => self
                    .mob_is_gone(&mob)
                    .await
                    .then_some(WorkExchangeGraphReading::GoneWithItsMob),
            };
        }
        let [sending, receiving] = read;
        Ok(sending.zip(receiving))
    }

    /// Hold the carrier, or let it go: while it is held a pass does
    /// nothing, as if none ran. For rows that move a half while no pass
    /// runs.
    #[cfg(test)]
    pub(crate) fn hold_the_carrier(&self, held: bool) {
        self.carrier.held.store(held, Ordering::Release);
    }

    /// Whether the carrier is at rest: no pass runs, none is owed, and no
    /// wait for the rosters of a row's mobs is in flight. Nothing the
    /// carrier began will then make an input again. A wait for the next
    /// change a mob publishes may stand all the same: it is nothing under
    /// way until that mob publishes. For rows that say that no further
    /// input follows.
    #[cfg(test)]
    pub(crate) fn carrier_at_rest(&self) -> bool {
        // No pass begins while the one-pass lock is held here, so the two
        // reads below are of one standing: a wait in flight is read
        // before the pass it asks for, which stays owed until the lock is
        // let go.
        let Ok(_no_pass) = self.carrier.passing.try_lock() else {
            return false;
        };
        self.carrier.roster_waits_in_flight.load(Ordering::Acquire) == 0
            && !self.carrier.owed.load(Ordering::Acquire)
    }

    /// One pass of the row `row`: what it saw (what it left not carried,
    /// and the offers it saw carried), and the first failure of a half, if
    /// one failed.
    async fn carry_row(&self, row: &CarriedRow) -> Result<(RowPassed, Option<String>), String> {
        let offering = MobId::from(row.offerer_mob.as_str());
        let accepting = MobId::from(row.acceptor_mob.as_str());
        // Both mobs loaded, or the row waits: the carrier loads no mob.
        let (Some(sending), Some(receiving)) =
            (self.loaded_graph(&offering), self.loaded_graph(&accepting))
        else {
            // A pair one of whose mobs this host serves no more carries
            // nothing: what is still open under it is severed. A mob that
            // is merely not loaded is asked nothing, and what waits for it
            // is said.
            if self.mob_is_gone(&offering).await || self.mob_is_gone(&accepting).await {
                self.sever_the_halves_of(row).await?;
                return Ok((RowPassed::default(), None));
            }
            return self
                .seen_while_a_mob_is_not_loaded(row, &offering, &accepting)
                .await;
        };
        let exchange = WorkExchangeId::new(row.pair.as_str()).map_err(text)?;
        // The accepting member, as the offering mob's graph names it: the
        // party every sending half of this row was offered to.
        let acceptor = WorkCounterpartPartyRef::new(row.acceptor.as_str()).map_err(text)?;
        let inbox = sending
            .service
            .clone()
            .bound_to(WorkActor::counterpart(
                exchange.clone(),
                row.generation,
                acceptor,
            ))
            .with_order_host_facts(self.carried_facts_of(sending.mob.clone()));
        // What each of the two mobs publishes is followed from before the
        // first input of this pass, with what it published before counted
        // as seen: a change published after an input was told to ask again
        // is then not missed, and an earlier one wakes nothing.
        let published = [
            (offering, followed_from_now(&sending.mob)),
            (accepting, followed_from_now(&receiving.mob)),
        ];
        let mut passed = RowPassed::default();
        let mut first_failure = None;
        for half in orders(&inbox, &open_halves(&exchange)).await? {
            match self
                .carry_half(row, &exchange, &inbox, &sending, &receiving, &half)
                .await
            {
                Ok(of_the_half) => {
                    passed.left.extend(of_the_half.left);
                    if of_the_half.offer_carried {
                        passed.offers_carried.insert(half.id.as_str().to_string());
                    }
                }
                Err((not_carried, detail)) => {
                    passed.left.push(not_carried);
                    first_failure.get_or_insert(detail);
                }
            }
        }
        // Core told the carrier to ask again, and its code does not say
        // why. Nothing of an order moves when the cause is over, so two
        // events ask for one pass each: what the row's mobs publish next,
        // and, once for the row, the rosters of its two mobs being free.
        if passed.left.iter().any(told_to_ask_again) {
            for (mob, mut changes) in published {
                self.carry_after_the_next_change_of(&mob, async move {
                    changes.changed().await.is_ok()
                });
            }
            self.carry_once_the_rosters_are_free(row, [&sending, &receiving]);
        }
        Ok((passed, first_failure))
    }

    /// What a pass sees of a row whose two mobs are not both loaded. The
    /// row's orders are read from the launch's one WorkGraph store, which
    /// needs no loaded mob, and nothing is written: an offered sending
    /// half with no receiving half is an offer not carried, an offered one
    /// with its receiving half is an offer seen carried, and a sending
    /// half whose receiving half stands otherwise than it does is a
    /// decision not carried. Work an accepted half's holder handed on is
    /// judged by the order it is held under now, read from the store as a
    /// pass over two loaded mobs reads it: while that order is accepted
    /// the work is held and waits for nothing, and once it ended that end
    /// is a decision not carried. A launch with no WorkGraph has no order.
    ///
    /// With what it saw comes the first failure of a half, if the
    /// hand-overs of one could not be followed: that half is kept as not
    /// carried because a read failed, and the other halves are said.
    async fn seen_while_a_mob_is_not_loaded(
        &self,
        row: &CarriedRow,
        offering: &MobId,
        accepting: &MobId,
    ) -> Result<(RowPassed, Option<String>), String> {
        let (Some(sent_in), Some(received_in)) = (
            self.graph_for_a_read(offering),
            self.graph_for_a_read(accepting),
        ) else {
            return Ok((RowPassed::default(), None));
        };
        let exchange = WorkExchangeId::new(row.pair.as_str()).map_err(text)?;
        let acceptor = WorkCounterpartPartyRef::new(row.acceptor.as_str()).map_err(text)?;
        let inbox = sent_in.bound_to(WorkActor::counterpart(
            exchange.clone(),
            row.generation,
            acceptor,
        ));
        let mut passed = RowPassed::default();
        let mut first_failure = None;
        for sent in orders(&inbox, &open_halves(&exchange)).await? {
            let Some(offerer) = sent
                .offerer
                .owner_key()
                .and_then(|key| named_to_the_other_side(key, row))
            else {
                continue;
            };
            let outbox = received_in.clone().bound_to(WorkActor::counterpart(
                exchange.clone(),
                row.generation,
                WorkCounterpartPartyRef::new(offerer.as_str()).map_err(text)?,
            ));
            let mut half_of = WorkOrderFilter::default();
            half_of.counterpart_order =
                Some(WorkCounterpartOrderRef::new(sent.id.as_str()).map_err(text)?);
            let received = orders(&outbox, &half_of).await?;
            if sent.state == WorkOrderState::Offered && !received.is_empty() {
                passed.offers_carried.insert(sent.id.as_str().to_string());
            }
            let direction = match received.first() {
                None if sent.state == WorkOrderState::Offered => NotCarriedDirection::Offer,
                // An accepted half whose holder handed the work on: what
                // waits is what the order at the end of the hand-overs
                // came to. While that order is accepted the work is held.
                Some(received)
                    if sent.state == WorkOrderState::Accepted && was_handed_over(received) =>
                {
                    match self.after_the_hand_overs(&received_in, received).await {
                        Ok(held) if held.state == WorkOrderState::Accepted => continue,
                        Ok(_) => NotCarriedDirection::Decision,
                        Err(detail) => {
                            passed.left.push(NotCarried {
                                direction: NotCarriedDirection::Decision,
                                order: sent.id.clone(),
                                cause: NotCarriedCause::Failed,
                            });
                            first_failure.get_or_insert(detail);
                            continue;
                        }
                    }
                }
                // Every other receiving half that stands otherwise than
                // its sending half, one that was accepted and handed on
                // before the accept came back included.
                Some(received) if received.state != sent.state => NotCarriedDirection::Decision,
                _ => continue,
            };
            passed.left.push(NotCarried {
                direction,
                order: sent.id.clone(),
                cause: self.why_not_both_loaded(offering, accepting, direction),
            });
        }
        Ok((passed, first_failure))
    }

    /// Which mob of a row is why a pass wrote nothing under it: for an
    /// offer the accepting mob is named first, for a decision the offering
    /// mob. A mob that is loaded with no WorkGraph is named where the
    /// other is loaded.
    fn why_not_both_loaded(
        &self,
        offering: &MobId,
        accepting: &MobId,
        direction: NotCarriedDirection,
    ) -> NotCarriedCause {
        let of_the_accepting = if !self.is_loaded(accepting) {
            Some(NotCarriedCause::AcceptingMobNotLoaded)
        } else if self.loaded_graph(accepting).is_none() {
            Some(NotCarriedCause::AcceptingMobHasNoWorkGraph)
        } else {
            None
        };
        let of_the_offering =
            (!self.is_loaded(offering)).then_some(NotCarriedCause::OfferingMobNotLoaded);
        match direction {
            NotCarriedDirection::Offer => of_the_accepting.or(of_the_offering),
            NotCarriedDirection::Decision => of_the_offering.or(of_the_accepting),
        }
        .unwrap_or(NotCarriedCause::OfferingMobNotLoaded)
    }

    /// The receiving side of the sending half `sent`. `None` where the
    /// half's offerer is no member the row names to the other side: such a
    /// half is not carried under this row.
    async fn receiving_side_of(
        &self,
        row: &CarriedRow,
        exchange: &WorkExchangeId,
        receiving: &LoadedGraph,
        sent: &WorkOrderRead,
    ) -> Result<Option<ReceivingSide>, String> {
        // The offering member, by the name its mob holds it under, read
        // from the order's own party.
        let Some(offerer) = sent
            .offerer
            .owner_key()
            .and_then(|key| named_to_the_other_side(key, row))
        else {
            return Ok(None);
        };
        let outbox = receiving
            .service
            .clone()
            .bound_to(WorkActor::counterpart(
                exchange.clone(),
                row.generation,
                WorkCounterpartPartyRef::new(offerer.as_str()).map_err(text)?,
            ))
            .with_order_host_facts(self.carried_facts_of(receiving.mob.clone()));
        let theirs = WorkCounterpartOrderRef::new(sent.id.as_str()).map_err(text)?;
        let mut half_of = WorkOrderFilter::default();
        half_of.counterpart_order = Some(theirs.clone());
        let received = orders(&outbox, &half_of).await?.into_iter().next();
        Ok(Some(ReceivingSide {
            outbox,
            theirs,
            received,
        }))
    }

    /// Carry one sending half `sent`: offer its receiving half where it has
    /// none, or bring the receiving half's decision back. The answer is
    /// what this pass made of it: what it left not carried (nothing, or a
    /// refusal of Core's) and whether it read the half, still offered,
    /// with its receiving half; or (with what failed) a failure the next
    /// pass tries again.
    async fn carry_half(
        &self,
        row: &CarriedRow,
        exchange: &WorkExchangeId,
        inbox: &WorkGraphService,
        sending: &LoadedGraph,
        receiving: &LoadedGraph,
        sent: &WorkOrderRead,
    ) -> Result<HalfPassed, (NotCarried, String)> {
        let not_carried = |direction, cause| NotCarried {
            direction,
            order: sent.id.clone(),
            cause,
        };
        let offered = sent.state == WorkOrderState::Offered;
        let as_it_stands = if offered {
            NotCarriedDirection::Offer
        } else {
            NotCarriedDirection::Decision
        };
        let side = match self.receiving_side_of(row, exchange, receiving, sent).await {
            Ok(Some(side)) => side,
            Ok(None) => return Ok(HalfPassed::default()),
            Err(detail) => {
                return Err((not_carried(as_it_stands, NotCarriedCause::Failed), detail));
            }
        };
        // An offered half read with its receiving half: its offer is
        // carried, whatever is brought back of the other side's decision.
        let offer_carried = offered && side.received.is_some();
        // An offer is what an offered half with no receiving half waits
        // for; everything else is the other side's decision, or the
        // host's own end of the half, on its way back.
        let direction = if offered && side.received.is_none() {
            NotCarriedDirection::Offer
        } else {
            NotCarriedDirection::Decision
        };
        let tried = match &side.received {
            None => {
                self.carry_a_half_with_no_receiving_half(
                    row,
                    inbox,
                    sending,
                    &side.outbox,
                    sent,
                    side.theirs,
                )
                .await
            }
            Some(received) => {
                self.bring_back(sending, receiving, inbox, &side.outbox, sent, received)
                    .await
            }
        };
        match tried {
            Ok(refusal) => Ok(HalfPassed {
                left: refusal
                    .map(|refusal| not_carried(direction, NotCarriedCause::Refused(refusal))),
                offer_carried,
            }),
            Err(detail) => Err((not_carried(direction, NotCarriedCause::Failed), detail)),
        }
    }

    /// The sending half `sent` has no receiving half in the accepting
    /// mob's graph: end it where it cannot be carried any more, or offer
    /// its receiving half.
    async fn carry_a_half_with_no_receiving_half(
        &self,
        row: &CarriedRow,
        inbox: &WorkGraphService,
        sending: &LoadedGraph,
        outbox: &WorkGraphService,
        sent: &WorkOrderRead,
        theirs: WorkCounterpartOrderRef,
    ) -> Result<Option<&'static str>, String> {
        // An accepted half whose receiving half is not in the accepting
        // mob's graph: a graph that no longer holds the half. Nothing
        // this host does takes an order out of a graph (a destroy of
        // the mob leaves its realm of the WorkGraph as it is, and a
        // mob made again under the id reads it), so this is a graph
        // that lost the half, and the sending half is severed. An
        // offered one is offered there.
        // A sever Core refused is kept as what was not carried.
        if sent.state == WorkOrderState::Accepted {
            return self.sever_the_half(row, sending, &sent.id).await;
        }
        // An offer its offerer asked to take back before it was carried
        // at all is offered to nobody: the request is honoured at once,
        // by the other side's own withdraw of the sending half at the
        // version read. It is recorded as what it is, a withdrawal,
        // also where the offer's time has run out since.
        if sent.take_back_requested() {
            let request = WorkOrderInputRequest::new(
                sent.id.clone(),
                sent.version,
                WorkOrderInput::withdraw(),
            );
            let key =
                WorkAdmissionKey::new(format!("carried-unsent-taken-back-{}", sent.id.as_str()))
                    .map_err(text)?;
            return self.tried(
                "the honouring of a request to take back an offer that was not carried yet",
                inbox.order_input(request, key).await,
            );
        }
        // An offer whose time ran out before it was carried is offered
        // to nobody. A sending half is decided on the other side, its
        // time included, and Core ends none by itself: it reads
        // declined, and the reason says why.
        if sent
            .terms
            .offer_expires_at
            .is_some_and(|at| at <= chrono::Utc::now())
        {
            let request = WorkOrderInputRequest::new(
                sent.id.clone(),
                sent.version,
                WorkOrderInput::decline(
                    WorkOrderReason::new(WorkOrderReasonCode::OfferExpired)
                        .with_note("the offer's time ran out before it reached the other side"),
                ),
            );
            let key = WorkAdmissionKey::new(format!("carried-unsent-{}", sent.id.as_str()))
                .map_err(text)?;
            return self.tried(
                "the decline of a sending half whose time ran out unsent",
                inbox.order_input(request, key).await,
            );
        }
        self.offer_the_receiving_half(row, outbox, sent, theirs)
            .await
    }

    /// Whether this host knows that the seat the party `party` of an order
    /// in `graph` was pinned to has ended.
    async fn seat_ended(&self, graph: &LoadedGraph, party: &WorkOrderParty) -> bool {
        match (party.owner_key(), party.seat()) {
            (Some(key), Some(seat)) => {
                self.facts_of(graph.mob.clone()).seat_end(key, seat).await == WorkSeatEndFact::Ended
            }
            _ => false,
        }
    }

    /// Offer the receiving half of `sent` to the row's accepting member,
    /// under a key made from the sending order's id.
    async fn offer_the_receiving_half(
        &self,
        row: &CarriedRow,
        outbox: &WorkGraphService,
        sent: &WorkOrderRead,
        theirs: WorkCounterpartOrderRef,
    ) -> Result<Option<&'static str>, String> {
        if sent.state != WorkOrderState::Offered {
            return Ok(None);
        }
        // An order between mobs is an assign: it names an item its
        // acceptance creates, in the accepting mob's graph.
        let WorkOrderSubject::Proposed(item) = &sent.subject else {
            return Ok(None);
        };
        let acceptor = meerkat_mob::lower_agent_identity_owner_key(
            &MobId::from(row.acceptor_mob.as_str()),
            &AgentIdentity::from(row.acceptor.as_str()),
        )
        .map_err(text)?;
        // Only what the row discloses crosses. A title that is not
        // disclosed is replaced by one that names the pair and nothing of
        // the work (an item has a title): Core's own, the title a follower
        // of the pair reads on the sending half; a description and terms that
        // are not disclosed are left out, so the receiving half then
        // states no time, no lease and no note of the offerer's.
        let title = if row.disclose.contains(&DisclosedField::Title) {
            item.title.clone()
        } else {
            meerkat::undisclosed_work_title(&WorkExchangeId::new(row.pair.as_str()).map_err(text)?)
        };
        let mut proposed = ProposedWorkItem::new(title);
        if row.disclose.contains(&DisclosedField::Description)
            && let Some(description) = &item.description
        {
            proposed = proposed.with_description(description.clone());
        }
        let mut request =
            OfferWorkOrderRequest::assign(WorkOrderDesignation::local(acceptor), proposed)
                .with_counterpart_order(theirs);
        if row.disclose.contains(&DisclosedField::Terms) {
            request.terms = sent.terms.clone();
        }
        let key =
            WorkAdmissionKey::new(format!("carried-offer-{}", sent.id.as_str())).map_err(text)?;
        self.tried(
            "the offer of a receiving half",
            outbox.offer_order(request, key).await,
        )
    }

    /// Bring the state of the receiving half `received` back to the
    /// sending half `sent`, each input under a key made from the receiving
    /// order's id.
    async fn bring_back(
        &self,
        sending: &LoadedGraph,
        receiving: &LoadedGraph,
        inbox: &WorkGraphService,
        outbox: &WorkGraphService,
        sent: &WorkOrderRead,
        half: &WorkOrderRead,
    ) -> Result<Option<&'static str>, String> {
        // Every input brought back is keyed by the receiving half's id,
        // also where the work was handed on.
        let half_id = half.id.clone();
        // A half its holder handed on: the work is held under the order
        // at the end of the hand-overs, and what that order comes to is
        // what the sending half is told.
        let handed_on;
        let received = if sent.state == WorkOrderState::Accepted && was_handed_over(half) {
            handed_on = self.after_the_hand_overs(&receiving.service, half).await?;
            &handed_on
        } else {
            half
        };
        // An accepted half whose holder's seat this host KNOWS to have
        // ended, where the work was not handed on (the order judged is the
        // half itself, of which the other side is the offerer): the
        // carrier ends the ORDER by the other side's own sever of it. For
        // an input of the other side Core ends the order alone: the item,
        // its claim and its attention in the accepting mob are not
        // touched. Where the host cannot say that the seat ended (it
        // stands, as while a retirement is under way; the record does not
        // say; or it could not be read now), nothing is written.
        let ended;
        let received = if sent.state == WorkOrderState::Accepted
            && received.state == WorkOrderState::Accepted
            && received.id == half_id
            && self.seat_ended(receiving, &received.acceptor).await
        {
            let request = WorkOrderInputRequest::new(
                received.id.clone(),
                received.version,
                WorkOrderInput::sever(),
            );
            let key =
                WorkAdmissionKey::new(format!("carried-holder-seat-ended-{}", half_id.as_str()))
                    .map_err(text)?;
            if let Err(error) = outbox.order_input(request, key).await {
                return self.tried::<()>(
                    "the sever of a receiving half whose holder's seat ended",
                    Err(error),
                );
            }
            // Ended, now or by an earlier pass under this key. What the
            // half BECAME is what is brought back, below: severed with the
            // cause that its party's seat ended, or lapsed where its
            // holder held the item no longer. The sending half is told
            // nothing the receiving half does not read.
            ended = outbox.get_order(&half_id).await.map_err(text)?;
            &ended
        } else {
            received
        };
        // A sending half its offerer asked to take back, whose receiving
        // half is still offered: the request is carried to the other side
        // as the withdrawal of the receiving half by its offerer, which the
        // carrier is there. It states the typed cause of the request where
        // the request states one, and never its note: the carrier read the
        // sending half as the other side reads it, and Core shows that
        // reader no note; only the code is taken from what was read.
        // Whatever the withdrawal came to (admitted; refused because the
        // half's time had run out, which Core records as its expiry;
        // refused because the accepting member decided in between), the
        // half is read again, and what it BECAME is what is brought back,
        // below. Where it reads offered still and nothing else is done,
        // Core's refusal of the withdrawal is what this pass did not
        // carry.
        let mut take_back_refused = None;
        let taken_back;
        let received = if sent.state == WorkOrderState::Offered
            && sent.take_back_requested()
            && received.state == WorkOrderState::Offered
        {
            let input = match sent
                .decision(WorkOrderStep::TakeBack)
                .and_then(|asked| asked.reason.as_ref())
            {
                Some(reason) => WorkOrderInput::withdraw_because(WorkOrderReason::new(reason.code)),
                None => WorkOrderInput::withdraw(),
            };
            let request = WorkOrderInputRequest::new(received.id.clone(), received.version, input);
            let key = WorkAdmissionKey::new(format!("carried-take-back-{}", half_id.as_str()))
                .map_err(text)?;
            take_back_refused = self.tried(
                "the taking back of a receiving half its offerer asked back",
                outbox.order_input(request, key).await,
            )?;
            taken_back = outbox.get_order(&half_id).await.map_err(text)?;
            &taken_back
        } else {
            received
        };
        // The order judged is the receiving half itself or, where the work
        // was handed on, the order at the end of the hand-overs: an order
        // between two members of the accepting mob, which has another id.
        let of_a_successor = received.id != half_id;
        let last_reason = || {
            received
                .decisions
                .iter()
                .rev()
                .find_map(|decision| decision.reason.clone())
        };
        let on_sent = |input: WorkOrderInput, what: &str| {
            let request = WorkOrderInputRequest::new(sent.id.clone(), sent.version, input);
            let key = WorkAdmissionKey::new(format!("carried-{what}-{}", half_id.as_str()));
            let what = format!("the {what} brought back to a sending half");
            async move {
                let key = key.map_err(text)?;
                self.tried(&what, inbox.order_input(request, key).await)
            }
        };
        match (received.state, sent.state) {
            // A half is bound to the two seats it was written for. One
            // that is still offered when this host knows that the seat it
            // was offered to, or the seat that offered it, has ended is
            // nobody's to accept: it is taken back, and that is brought
            // back as a decline at once.
            (WorkOrderState::Offered, WorkOrderState::Offered) => {
                let note = if self.seat_ended(receiving, &received.acceptor).await {
                    "the seat this work was offered to has ended"
                } else if self.seat_ended(sending, &sent.offerer).await {
                    "the seat that offered this work has ended"
                } else {
                    return Ok(take_back_refused);
                };
                let reason = WorkOrderReason::default().with_note(note);
                let request = WorkOrderInputRequest::new(
                    received.id.clone(),
                    received.version,
                    WorkOrderInput::withdraw_because(reason.clone()),
                );
                let key =
                    WorkAdmissionKey::new(format!("carried-seat-ended-{}", received.id.as_str()))
                        .map_err(text)?;
                match outbox.order_input(request, key).await {
                    // Taken back, now or by an earlier pass under this key.
                    Ok(_) => on_sent(WorkOrderInput::decline(reason), "taken-back").await,
                    refused_or_failed => self.tried(
                        "the taking back of a receiving half whose seat ended",
                        refused_or_failed,
                    ),
                }
            }
            (WorkOrderState::Accepted | WorkOrderState::Closed, WorkOrderState::Offered) => {
                // A closure is brought back by the pass the accept's own
                // commit asks for.
                on_sent(WorkOrderInput::accept(), "accept").await
            }
            (WorkOrderState::Declined, WorkOrderState::Offered) => {
                on_sent(
                    WorkOrderInput::decline(last_reason().unwrap_or_default()),
                    "decline",
                )
                .await
            }
            // The receiving half was withdrawn, and the offering member
            // had asked to take the offer back: the sending half is ended
            // by the other side's own withdraw of it, which honours the
            // request, and reads withdrawn.
            (WorkOrderState::Withdrawn, WorkOrderState::Offered) if sent.take_back_requested() => {
                on_sent(WorkOrderInput::withdraw(), "honoured").await
            }
            // Withdrawn with no request of the offering member: the half
            // was taken back for a seat that ended, and the sending half
            // reads declined.
            (WorkOrderState::Withdrawn, WorkOrderState::Offered) => {
                on_sent(
                    WorkOrderInput::decline(last_reason().unwrap_or_default()),
                    "taken-back",
                )
                .await
            }
            // The receiving offer's time ran out. A sending half is decided
            // on the other side, its time included: it reads declined, and
            // the reason's code says why.
            (WorkOrderState::Expired, WorkOrderState::Offered) => {
                on_sent(
                    WorkOrderInput::decline(
                        WorkOrderReason::new(WorkOrderReasonCode::OfferExpired)
                            .with_note("the offer's time ran out before the other side accepted"),
                    ),
                    "expired",
                )
                .await
            }
            (WorkOrderState::Closed, WorkOrderState::Accepted) => {
                let Some(closure) = &received.closure else {
                    return Ok(None);
                };
                // The order at the end of the hand-overs is never one
                // that was handed over itself.
                if closure.outcome == WorkOrderCloseOutcome::HandedOver {
                    return Ok(None);
                }
                let evidence = self.digests_of(receiving, received).await?;
                // What the holder said to the other side with its closure:
                // the reason of the closure itself (no earlier step's)
                // and its result text, which Core keeps on a completed
                // closure only. What was stated on a successor was said
                // by a member of the accepting mob to a colleague of its
                // own mob. It is not the other side's to read, neither a
                // reason's note nor its code nor a result: the outcome
                // and the digests are what comes back.
                let (stated, result) = if of_a_successor {
                    (None, None)
                } else {
                    (
                        received
                            .decision(WorkOrderStep::Closure)
                            .and_then(|closed| closed.reason.clone()),
                        closure.result.clone(),
                    )
                };
                on_sent(
                    WorkOrderInput::close_with(closure.outcome, evidence, stated, result),
                    "close",
                )
                .await
            }
            // The receiving half was severed because its holder's seat
            // ended: by the carrier's own sever above, in this pass or an
            // earlier one; by an operator of the holder's mob, whose sever
            // released the item there; or as the end of a successor. The
            // sending half ends the same way, by the other side's own
            // sever of it, and reads the same cause.
            (WorkOrderState::Severed, WorkOrderState::Accepted)
                if received
                    .decisions
                    .last()
                    .and_then(|decision| decision.sever_cause)
                    == Some(WorkOrderSeverCause::PartySeatEnded) =>
            {
                on_sent(WorkOrderInput::sever(), "seat-ended-sever").await
            }
            // The receiving half ended otherwise with its holder gone: the
            // work was not done, and the sending half says so.
            (WorkOrderState::Lapsed | WorkOrderState::Severed, WorkOrderState::Accepted) => {
                on_sent(
                    WorkOrderInput::close_because(
                        WorkOrderCloseOutcome::Failed,
                        Vec::new(),
                        WorkOrderReason::default()
                            .with_note("the other side's order ended with its holder gone"),
                    ),
                    "holder-gone",
                )
                .await
            }
            _ => Ok(None),
        }
    }

    /// The order the work of the handed-over receiving half `half` is held
    /// under now: the order at the end of the successors that it and they
    /// name. Each successor is an order between two parties of the
    /// accepting mob, of which the other side is no party, so it is read
    /// by its id as a host principal of the carrier's own with the
    /// operator's mark: that read gives one order and lists nothing.
    /// `receiving` is the accepting mob's WorkGraph, of the loaded mob or
    /// for a read of the store while the mob is not loaded: the orders are
    /// read and nothing else is.
    async fn after_the_hand_overs(
        &self,
        receiving: &WorkGraphService,
        half: &WorkOrderRead,
    ) -> Result<WorkOrderRead, String> {
        let carrier =
            WorkActor::host_principal(WorkOwnerKey::principal(CARRIER_PRINCIPAL).map_err(text)?)
                .map_err(text)?;
        let reader = receiving.clone().bound_to(carrier).as_order_operator();
        let mut order = half.clone();
        for _ in 0..HAND_OVERS_FOLLOWED {
            if !was_handed_over(&order) {
                return Ok(order);
            }
            let Some(successor) = order
                .closure
                .as_ref()
                .and_then(|closure| closure.successor.clone())
            else {
                return Err(format!(
                    "the handed-over order {} names no successor",
                    order.id.as_str()
                ));
            };
            order = reader.get_order(&successor).await.map_err(text)?;
        }
        Err(format!(
            "the receiving half {} was handed on more than {HAND_OVERS_FOLLOWED} times: a longer chain is not followed",
            half.id.as_str()
        ))
    }

    /// A digest for each piece of evidence the closure of `received` is
    /// bound to, over the evidence reference as the accepting mob's item
    /// holds it. The evidence itself stays in that mob's graph.
    async fn digests_of(
        &self,
        receiving: &LoadedGraph,
        received: &WorkOrderRead,
    ) -> Result<Vec<WorkOrderEvidenceRef>, String> {
        let Some(closure) = &received.closure else {
            return Ok(Vec::new());
        };
        if closure.evidence.is_empty() {
            return Ok(Vec::new());
        }
        let WorkOrderSubject::Item { item_id, .. } = &received.subject else {
            return Err("a closed receiving half names no item".to_string());
        };
        let item = receiving
            .service
            .get(None, None, item_id.clone())
            .await
            .map_err(text)?;
        let mut digests = Vec::with_capacity(closure.evidence.len());
        for reference in &closure.evidence {
            let WorkOrderEvidenceRef::Item { evidence_id, .. } = reference else {
                continue;
            };
            let Some(evidence) = item
                .evidence_refs
                .iter()
                .find(|evidence| &evidence.id == evidence_id)
            else {
                return Err(format!(
                    "the evidence {evidence_id} of a closed receiving half is not on its item"
                ));
            };
            let bytes = serde_json::to_vec(evidence).map_err(text)?;
            digests.push(WorkOrderEvidenceRef::counterpart_digest(
                evidence.kind.clone(),
                format!("sha256:{:x}", Sha256::digest(&bytes)),
            ));
        }
        Ok(digests)
    }
}
