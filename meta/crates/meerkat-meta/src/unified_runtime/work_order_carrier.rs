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
use std::sync::Arc;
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

mod relay;
use relay::{OrderRelayMachineAuthority, OrderRelayMachineMutator, RelayEffect, RelayInput};

use super::work_order_exchange_host::{WorkOrderHost, named_to_the_other_side};
use crate::work_order_exchange::{CarriedRow, DisclosedField};

/// The host principal the carrier reads a successor order as: its own, and
/// no caller's. It is bound with the operator's mark for the read of one
/// order by its id, and for nothing else.
const CARRIER_PRINCIPAL: &str = "work-order-carrier";

/// How many hand-overs of one receiving half the carrier follows. A longer
/// chain is not followed, and the pass says so.
const HAND_OVERS_FOLLOWED: u64 = 64;

/// Which way something the carrier did not carry was to go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NotCarriedDirection {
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
#[derive(Debug, Clone, PartialEq, Eq)]
enum NotCarriedCause {
    /// The offering mob is not loaded, or is loaded with no WorkGraph: a
    /// pass writes only where both mobs of a row are loaded.
    OfferingMobNotLoaded,
    /// The accepting mob is not loaded.
    AcceptingMobNotLoaded,
    /// The accepting mob is loaded and has no WorkGraph.
    AcceptingMobHasNoWorkGraph,
    /// Keep Core's typed refusal until the presentation boundary.
    Refused(meerkat::WorkOrderRefusal),
    /// A read or a store failed; the host's log holds what it said.
    Failed,
}

impl NotCarriedCause {
    /// The name on the wire.
    const fn as_str(&self) -> &'static str {
        match self {
            Self::OfferingMobNotLoaded => "offering_mob_not_loaded",
            Self::AcceptingMobNotLoaded => "accepting_mob_not_loaded",
            Self::AcceptingMobHasNoWorkGraph => "accepting_mob_has_no_workgraph",
            Self::Refused(_) => "refused",
            Self::Failed => "failed",
        }
    }
}

/// What a pass could not carry for one sending half.
#[derive(PartialEq, Eq)]
struct NotCarried {
    direction: NotCarriedDirection,
    cause: NotCarriedCause,
}

/// One relay result. An outstanding decision can coexist with an offer
/// the pass saw on both sides.
struct HalfPassed {
    left: Option<NotCarried>,
    offer_carried: bool,
}

#[derive(Default)]
struct RowPassed {
    // Keep the iteration order of the pass for the operator. Look up an
    // individual answer or a previous refusal by the same typed key.
    halves: indexmap::IndexMap<WorkOrderId, HalfPassed>,
}

impl RowPassed {
    fn outstanding(&self) -> impl Iterator<Item = (&WorkOrderId, &NotCarried)> {
        self.halves
            .iter()
            .filter_map(|(id, half)| Some((id, half.left.as_ref()?)))
    }
}

/// The wake instruction is consumed by this pass alone. Only its
/// observation can be retained for later readers.
#[derive(Default)]
struct RelayResult<T> {
    observation: T,
    await_roster: bool,
    failure: Option<String>,
}

/// A reader can examine a whole page from the same observation without
/// holding the carrier lock. Each pass is immutable once published.
pub(crate) struct PassedOffers(Vec<Arc<RowPassed>>);

impl PassedOffers {
    fn read(&self, order: &WorkOrderId) -> WorkOrderCarried {
        let mut answer = WorkOrderCarried::NotKnown;
        for half in self.0.iter().filter_map(|row| row.halves.get(order)) {
            if half
                .left
                .as_ref()
                .is_some_and(|left| left.direction == NotCarriedDirection::Offer)
            {
                return WorkOrderCarried::NotYet;
            }
            if half.offer_carried {
                answer = WorkOrderCarried::Carried;
            }
        }
        answer
    }

    pub(crate) fn not_yet_carried(&self, order: &WorkOrderId) -> bool {
        self.read(order) == WorkOrderCarried::NotYet
    }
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

/// The receiving side of one sending half, as a pass reads it: the
/// accepting mob's service bound as the offering member's counterpart, the
/// sending half's id as that side names it, and the receiving half where
/// that graph holds one.
struct ReceivingSide {
    outbox: WorkGraphService,
    theirs: WorkCounterpartOrderRef,
    received: Option<WorkOrderRead>,
    // The counterpart id remains the replay key even after a hand-over.
    original: Option<WorkOrderId>,
}

#[derive(Clone, Copy)]
enum Route<'a> {
    Loaded {
        sending: &'a LoadedGraph,
        receiving: &'a LoadedGraph,
    },
    Stored {
        offering: &'a MobId,
        accepting: &'a MobId,
        receiving: &'a WorkGraphService,
    },
}

impl Route<'_> {
    fn service(&self) -> &WorkGraphService {
        match self {
            Self::Loaded { receiving, .. } => &receiving.service,
            Self::Stored { receiving, .. } => receiving,
        }
    }
}

fn relay_command(
    owner: &mut OrderRelayMachineAuthority,
    input: RelayInput,
) -> Result<RelayEffect, String> {
    let mut effects = owner
        .apply(input)
        .map_err(|error| format!("work order relay rejected an observation: {error:?}"))?
        .into_effects()
        .into_iter();
    match (effects.next(), effects.next()) {
        (Some(effect), None) => Ok(effect),
        _ => Err("the work order relay did not issue exactly one instruction".into()),
    }
}

// Read one order at a time. No adapter compares the states of two orders.
fn sending_observation(sent: &WorkOrderRead) -> Result<RelayInput, String> {
    Ok(match sent.state {
        WorkOrderState::Offered => RelayInput::Offer {
            recall: sent.take_back_requested(),
        },
        WorkOrderState::Accepted => RelayInput::Acceptance {
            handovers: HAND_OVERS_FOLLOWED,
        },
        _ => {
            return Err(format!(
                "unexpected sending order in the open set: {}",
                sent.id.as_str()
            ));
        }
    })
}

fn receiving_observation(order: &WorkOrderRead) -> Result<RelayInput, String> {
    Ok(match order.state {
        WorkOrderState::Offered => RelayInput::Offered,
        WorkOrderState::Accepted => RelayInput::Accepted,
        WorkOrderState::Declined => RelayInput::Declined,
        WorkOrderState::Withdrawn => RelayInput::Withdrawn,
        WorkOrderState::Expired => RelayInput::Expired,
        WorkOrderState::Closed => RelayInput::Closed {
            handed_on: order
                .closure
                .as_ref()
                .ok_or_else(|| "closed receiving order has no closure".to_owned())?
                .outcome
                == WorkOrderCloseOutcome::HandedOver,
        },
        WorkOrderState::Lapsed => RelayInput::Lapsed,
        WorkOrderState::Severed => RelayInput::Severed {
            seat: order.decisions.last().and_then(|step| step.sever_cause)
                == Some(WorkOrderSeverCause::PartySeatEnded),
            accepted: order
                .decision(WorkOrderStep::Decision)
                .is_some_and(|step| step.input == meerkat::WorkOrderInputKind::Accept),
        },
        _ => {
            return Err(format!(
                "unsupported receiving order state for {}",
                order.id.as_str()
            ));
        }
    })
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
    /// One immutable observation per pair and generation. An offer may
    /// already have crossed while a decision still needs to come back.
    /// Both views are replaced and retired as one, never stored on disk.
    last_pass: std::sync::Mutex<BTreeMap<(String, u64), Arc<RowPassed>>>,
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
    /// The instant the receiving lookup finishes, for a deadline crossed during that read.
    #[cfg(test)]
    pub(super) lookup_finished_at: std::sync::OnceLock<chrono::DateTime<chrono::Utc>>,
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
    /// answer is Core's refusal where it refused, for the pass to keep as
    /// the cause of what it did not carry.
    fn tried<T>(
        &self,
        what: &str,
        outcome: Result<T, WorkOrderError>,
    ) -> Result<Option<meerkat::WorkOrderRefusal>, String> {
        match outcome {
            Ok(_) => Ok(None),
            Err(WorkOrderError::Refused(refusal)) => {
                tracing::debug!(
                    what,
                    refusal = %refusal,
                    "Core refused an input of the carrier of work orders between two mobs"
                );
                self.note(|| format!("{what}: refused: {refusal}"));
                Ok(Some(refusal))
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
        let last = self
            .carrier
            .last_pass
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&(pair.to_string(), generation))
            .cloned();
        last.iter()
            .flat_map(|pass| pass.outstanding())
            .map(|(order, left)| {
                let mut entry = serde_json::Map::new();
                entry.insert("order_id".to_string(), order.as_str().into());
                entry.insert("direction".to_string(), left.direction.as_str().into());
                entry.insert("cause".to_string(), left.cause.as_str().into());
                if let NotCarriedCause::Refused(refusal) = &left.cause {
                    entry.insert("order_refusal".to_string(), refusal.code().into());
                }
                serde_json::Value::Object(entry)
            })
            .collect()
    }

    /// Read all generations of the pair together, as the offering member does.
    pub(crate) fn passed_offers(&self, pair: &str) -> PassedOffers {
        let passes = self
            .carrier
            .last_pass
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        PassedOffers(
            passes
                .range((pair.to_owned(), 0)..)
                .take_while(|((of_pair, _), _)| of_pair == pair)
                .map(|(_, row)| Arc::clone(row))
                .collect(),
        )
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
    pub(super) fn offer_as_last_passed(
        &self,
        pair: &WorkExchangeId,
        order: &WorkOrderId,
    ) -> WorkOrderCarried {
        self.passed_offers(pair.as_str()).read(order)
    }

    /// Keep what this pass saw under `row`, in place of what the pass
    /// before it saw: what it left not carried, and the offers it saw
    /// carried. A refusal of Core's that is new, or whose code changed, is
    /// logged once: the pair, the generation and Core's code, and nothing
    /// of the order or of who it was offered to, so the line is the same
    /// whatever the accepting name is.
    fn keep_what_the_pass_saw(&self, row: &CarriedRow, passed: RowPassed) {
        let key = (row.pair.clone(), row.generation);
        let mut kept = self
            .carrier
            .last_pass
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if passed.halves.is_empty() {
            let removed = kept.remove(&key);
            drop(kept);
            drop(removed);
            return;
        }
        let next = Arc::new(passed);
        let before = kept.insert(key, Arc::clone(&next));
        drop(kept);

        for (id, now) in next.outstanding() {
            let NotCarriedCause::Refused(refusal) = &now.cause else {
                continue;
            };
            let previous = before
                .as_ref()
                .and_then(|pass| pass.halves.get(id))
                .and_then(|half| half.left.as_ref());
            let told = previous == Some(now);
            if !told {
                tracing::warn!(
                    pair = row.pair,
                    generation = row.generation,
                    refusal = refusal.code(),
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
                Ok(RelayResult {
                    observation,
                    await_roster,
                    failure,
                }) => {
                    // A pass of the row that was not told to ask again
                    // gives the row its wake by the rosters back.
                    if !await_roster {
                        self.rows_whose_roster_wake_is_used()
                            .remove(&(row.pair.clone(), row.generation));
                    }
                    self.keep_what_the_pass_saw(row, observation);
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
            .last_pass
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
    ) -> Result<Option<meerkat::WorkOrderRefusal>, String> {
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
    async fn carry_row(&self, row: &CarriedRow) -> Result<RelayResult<RowPassed>, String> {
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
                return Ok(RelayResult::default());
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
        let result = self
            .pass_over_orders(
                row,
                &exchange,
                &inbox,
                Route::Loaded {
                    sending: &sending,
                    receiving: &receiving,
                },
            )
            .await?;

        // Subscription began before this read, so a change during the pass
        // is already visible to the waiter.
        if result.await_roster {
            for (mob, mut changes) in published {
                self.carry_after_the_next_change_of(&mob, async move {
                    changes.changed().await.is_ok()
                });
            }
            self.carry_once_the_rosters_are_free(row, [&sending, &receiving]);
        }
        Ok(result)
    }

    /// Reconstruct the same relay from the stored graphs. The absence
    /// of a live writer is feedback to the relay, including when both
    /// halves are offered and a return was requested. A launch without a
    /// WorkGraph has no orders. A failed read cannot clear a prior pass.
    async fn seen_while_a_mob_is_not_loaded(
        &self,
        row: &CarriedRow,
        offering: &MobId,
        accepting: &MobId,
    ) -> Result<RelayResult<RowPassed>, String> {
        let (Some(sent_in), Some(received_in)) = (
            self.graph_for_a_read(offering).map_err(text)?,
            self.graph_for_a_read(accepting).map_err(text)?,
        ) else {
            return Ok(RelayResult::default());
        };
        let exchange = WorkExchangeId::new(row.pair.as_str()).map_err(text)?;
        let acceptor = WorkCounterpartPartyRef::new(row.acceptor.as_str()).map_err(text)?;
        let inbox = sent_in.bound_to(WorkActor::counterpart(
            exchange.clone(),
            row.generation,
            acceptor,
        ));
        self.pass_over_orders(
            row,
            &exchange,
            &inbox,
            Route::Stored {
                offering,
                accepting,
                receiving: &received_in,
            },
        )
        .await
    }

    /// The same pass drives a live write and the read of what must wait.
    /// Only a loaded route can realize the owner's write instructions.
    async fn pass_over_orders(
        &self,
        row: &CarriedRow,
        exchange: &WorkExchangeId,
        inbox: &WorkGraphService,
        route: Route<'_>,
    ) -> Result<RelayResult<RowPassed>, String> {
        let sending = orders(inbox, &open_halves(exchange)).await?;
        let mut result = RelayResult::<RowPassed>::default();
        result.observation.halves.reserve(sending.len());
        for sent in sending {
            let RelayResult {
                observation: half,
                await_roster,
                failure,
            } = self.carry_half(row, exchange, inbox, route, &sent).await?;
            result.await_roster |= await_roster;
            if (half.left.is_some() || half.offer_carried)
                && result.observation.halves.insert(sent.id, half).is_some()
            {
                return Err("the pass observed the same sending half twice".to_owned());
            }
            if result.failure.is_none() {
                result.failure = failure;
            }
        }
        // A sparse receipt must not keep the capacity of the full open set.
        result.observation.halves.shrink_to_fit();
        Ok(result)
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
        route: Route<'_>,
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
        let outbox = route.service().clone().bound_to(WorkActor::counterpart(
            exchange.clone(),
            row.generation,
            WorkCounterpartPartyRef::new(offerer.as_str()).map_err(text)?,
        ));
        let outbox = match route {
            Route::Loaded { receiving, .. } => {
                outbox.with_order_host_facts(self.carried_facts_of(receiving.mob.clone()))
            }
            Route::Stored { .. } => outbox,
        };
        let theirs = WorkCounterpartOrderRef::new(sent.id.as_str()).map_err(text)?;
        let mut half_of = WorkOrderFilter::default();
        half_of.counterpart_order = Some(theirs.clone());
        let mut matches = orders(&outbox, &half_of).await?.into_iter();
        let received = matches.next();
        if matches.next().is_some() {
            return Err(format!(
                "multiple counterparts for sending order {}",
                sent.id.as_str()
            ));
        }
        Ok(Some(ReceivingSide {
            outbox,
            theirs,
            original: received.as_ref().map(|order| order.id.clone()),
            received,
        }))
    }

    /// One instruction at a time. Neither a refusal nor a failed read
    /// completes a write. The relay decides whether a re-read is due
    /// (notably a refused take-back) and what the row can report.
    async fn carry_half(
        &self,
        row: &CarriedRow,
        exchange: &WorkExchangeId,
        inbox: &WorkGraphService,
        route: Route<'_>,
        sent: &WorkOrderRead,
    ) -> Result<RelayResult<HalfPassed>, String> {
        let start = sending_observation(sent)?;
        let mut owner = OrderRelayMachineAuthority::new();
        let mut effect = relay_command(&mut owner, start)?;
        let mut io = RelayIo {
            host: self,
            route,
            row,
            exchange,
            inbox,
            sent,
            side: None,
            refusal: None,
        };
        let mut failure = None;
        loop {
            let feedback = match effect {
                RelayEffect::Complete { carried } => {
                    return Ok(RelayResult {
                        observation: HalfPassed {
                            left: None,
                            offer_carried: carried,
                        },
                        await_roster: false,
                        failure: None,
                    });
                }
                RelayEffect::Backlog {
                    offer,
                    carried,
                    chain_exhausted,
                    await_roster,
                } => {
                    if chain_exhausted {
                        failure = Some(format!(
                            "the receiving half of {} was handed on more than {HAND_OVERS_FOLLOWED} times: a longer chain is not followed",
                            sent.id.as_str()
                        ));
                    }
                    let direction = if offer {
                        NotCarriedDirection::Offer
                    } else {
                        NotCarriedDirection::Decision
                    };
                    let cause = match (failure.is_some(), route) {
                        (true, _) => NotCarriedCause::Failed,
                        (
                            false,
                            Route::Stored {
                                offering,
                                accepting,
                                ..
                            },
                        ) => self.why_not_both_loaded(offering, accepting, direction),
                        (false, Route::Loaded { .. }) => NotCarriedCause::Refused(
                            io.refusal.ok_or("work order backlog has no cause")?,
                        ),
                    };
                    return Ok(RelayResult {
                        observation: HalfPassed {
                            left: Some(NotCarried { direction, cause }),
                            offer_carried: carried,
                        },
                        await_roster,
                        failure,
                    });
                }
                instruction => io.perform(instruction).await,
            };
            // A malformed pair is a failure of this half. Keep the others
            // moving, and let the next pass read the orders afresh.
            effect = match feedback.and_then(|input| relay_command(&mut owner, input)) {
                Ok(next) => next,
                Err(detail) => {
                    failure = Some(detail);
                    relay_command(&mut owner, RelayInput::Blocked)?
                }
            };
        }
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
    ) -> Result<Option<meerkat::WorkOrderRefusal>, String> {
        // An order between mobs is an assign: it names an item its
        // acceptance creates, in the accepting mob's graph.
        let WorkOrderSubject::Proposed(item) = &sent.subject else {
            return Err("the sending order has no proposed item to carry".into());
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

/// Borrowed endpoints and values of this pass. The replay key always
/// names the original counterpart. A successor replaces only the order
/// being read, and a reread replaces only its observed contents.
struct RelayIo<'a> {
    host: &'a WorkOrderHost,
    route: Route<'a>,
    row: &'a CarriedRow,
    exchange: &'a WorkExchangeId,
    inbox: &'a WorkGraphService,
    sent: &'a WorkOrderRead,
    side: Option<ReceivingSide>,
    refusal: Option<meerkat::WorkOrderRefusal>,
}

impl RelayIo<'_> {
    fn side(&self) -> Result<&ReceivingSide, String> {
        self.side
            .as_ref()
            .ok_or_else(|| "relay requested a missing receiving side".to_owned())
    }

    fn received(&self) -> Result<&WorkOrderRead, String> {
        self.side()?
            .received
            .as_ref()
            .ok_or_else(|| "relay requested an absent order".to_owned())
    }

    async fn perform(&mut self, command: RelayEffect) -> Result<RelayInput, String> {
        match command {
            RelayEffect::Find => {
                self.side = self
                    .host
                    .receiving_side_of(self.row, self.exchange, self.route, self.sent)
                    .await?;
                Ok(match &self.side {
                    None => RelayInput::Outside,
                    Some(side) if side.received.is_some() => RelayInput::Present,
                    Some(_) => {
                        // The deadline can pass during the lookup. If the row
                        // withholds terms, the receiving half has no deadline.
                        let now = chrono::Utc::now();
                        #[cfg(test)]
                        let now = self
                            .host
                            .carrier
                            .lookup_finished_at
                            .get()
                            .copied()
                            .unwrap_or(now);
                        RelayInput::Missing {
                            expired: self.sent.terms.offer_expires_at.is_some_and(|at| at <= now),
                        }
                    }
                })
            }
            RelayEffect::Inspect => receiving_observation(self.received()?),
            RelayEffect::Refresh => {
                let side = self.side()?;
                let id = side.original.as_ref().ok_or("no receiving id to refresh")?;
                let order = side.outbox.get_order(id).await.map_err(text)?;
                self.observe(order)
            }
            RelayEffect::Follow => {
                let hand = self.received()?;
                let successor = hand
                    .closure
                    .as_ref()
                    .and_then(|closure| closure.successor.as_ref())
                    .ok_or_else(|| {
                        format!(
                            "the handed-over order {} names no successor",
                            hand.id.as_str()
                        )
                    })?;
                let carrier = WorkActor::host_principal(
                    WorkOwnerKey::principal(CARRIER_PRINCIPAL).map_err(text)?,
                )
                .map_err(text)?;
                let reader = self
                    .route
                    .service()
                    .clone()
                    .bound_to(carrier)
                    .as_order_operator();
                let order = reader.get_order(successor).await.map_err(text)?;
                self.observe(order)
            }
            RelayEffect::ReadSeats => {
                let Route::Loaded { sending, receiving } = self.route else {
                    return Ok(RelayInput::NoRoster);
                };
                let receiving_ended = self
                    .host
                    .seat_ended(receiving, &self.received()?.acceptor)
                    .await;
                let sending_ended =
                    !receiving_ended && self.host.seat_ended(sending, &self.sent.offerer).await;
                Ok(RelayInput::Seats {
                    receiving_ended,
                    sending_ended,
                })
            }
            RelayEffect::ReadHolder => {
                let Route::Loaded { receiving, .. } = self.route else {
                    return Ok(RelayInput::NoRoster);
                };
                Ok(RelayInput::Holder {
                    ended: self
                        .host
                        .seat_ended(receiving, &self.received()?.acceptor)
                        .await,
                })
            }
            write => {
                // Stored reads have no write endpoints. Return that fact
                // to the very instruction a live pass would execute.
                let Route::Loaded { sending, receiving } = self.route else {
                    return Ok(RelayInput::Blocked);
                };
                self.refusal = self.write(write, sending, receiving).await?;
                Ok(match &self.refusal {
                    Some(reason) => RelayInput::Refused {
                        facts_unavailable: matches!(
                            reason,
                            meerkat::WorkOrderRefusal::AuthorityNotKnown
                        ),
                    },
                    None => RelayInput::Written,
                })
            }
        }
    }

    fn observe(&mut self, order: WorkOrderRead) -> Result<RelayInput, String> {
        let input = receiving_observation(&order)?;
        self.side
            .as_mut()
            .ok_or("no receiving side for the relay observation")?
            .received = Some(order);
        Ok(input)
    }

    async fn write(
        &self,
        command: RelayEffect,
        sending: &LoadedGraph,
        receiving: &LoadedGraph,
    ) -> Result<Option<meerkat::WorkOrderRefusal>, String> {
        let side = self.side()?;
        let sent = self.sent;
        let seat_reason = |receiving: bool| {
            WorkOrderReason::default().with_note(if receiving {
                "the seat this work was offered to has ended"
            } else {
                "the seat that offered this work has ended"
            })
        };
        let last_reason = || -> Result<WorkOrderReason, String> {
            Ok(self
                .received()?
                .decisions
                .iter()
                .rev()
                .find_map(|decision| decision.reason.clone())
                .unwrap_or_default())
        };

        // Keep the durable admission keys byte-for-byte, including the
        // different keys for a withdrawal and a decline after a withdrawal.
        let (input, what) =
            match command {
                RelayEffect::Publish => {
                    return self
                        .host
                        .offer_the_receiving_half(self.row, &side.outbox, sent, side.theirs.clone())
                        .await;
                }
                RelayEffect::SeverLost => {
                    return self.host.sever_the_half(self.row, sending, &sent.id).await;
                }
                RelayEffect::HonorUnsent => return self
                    .on_unsent(
                        WorkOrderInput::withdraw(),
                        "unsent-taken-back",
                        "the honouring of a request to take back an offer that was not carried yet",
                    )
                    .await,
                RelayEffect::ExpireUnsent => {
                    return self
                        .on_unsent(
                            WorkOrderInput::decline(
                                WorkOrderReason::new(WorkOrderReasonCode::OfferExpired).with_note(
                                    "the offer's time ran out before it reached the other side",
                                ),
                            ),
                            "unsent",
                            "the decline of a sending half whose time ran out unsent",
                        )
                        .await;
                }
                RelayEffect::TakeBack => {
                    let input = match sent
                        .decision(WorkOrderStep::TakeBack)
                        .and_then(|asked| asked.reason.as_ref())
                    {
                        Some(reason) => {
                            WorkOrderInput::withdraw_because(WorkOrderReason::new(reason.code))
                        }
                        None => WorkOrderInput::withdraw(),
                    };
                    return self
                        .on_received(
                            input,
                            "take-back",
                            "the taking back of a receiving half its offerer asked back",
                        )
                        .await;
                }
                RelayEffect::SeverHolder => {
                    return self
                        .on_received(
                            WorkOrderInput::sever(),
                            "holder-seat-ended",
                            "the sever of a receiving half whose holder's seat ended",
                        )
                        .await;
                }
                RelayEffect::WithdrawSeat { receiving } => {
                    return self
                        .on_received(
                            WorkOrderInput::withdraw_because(seat_reason(receiving)),
                            "seat-ended",
                            "the taking back of a receiving half whose seat ended",
                        )
                        .await;
                }
                RelayEffect::DeclineSeat { receiving } => (
                    WorkOrderInput::decline(seat_reason(receiving)),
                    "taken-back",
                ),
                RelayEffect::Accept => (WorkOrderInput::accept(), "accept"),
                RelayEffect::Decline => (WorkOrderInput::decline(last_reason()?), "decline"),
                RelayEffect::Honor => (WorkOrderInput::withdraw(), "honoured"),
                RelayEffect::DeclineWithdrawal => {
                    (WorkOrderInput::decline(last_reason()?), "taken-back")
                }
                RelayEffect::DeclineExpired => (
                    WorkOrderInput::decline(
                        WorkOrderReason::new(WorkOrderReasonCode::OfferExpired)
                            .with_note("the offer's time ran out before the other side accepted"),
                    ),
                    "expired",
                ),
                RelayEffect::Close { successor } => {
                    let received = self.received()?;
                    let closure = received.closure.as_ref().ok_or("no closure to carry")?;
                    let evidence = self.host.digests_of(receiving, received).await?;
                    // Only the outcome and digests travel from a successor.
                    let (stated, result) = if successor {
                        (None, None)
                    } else {
                        (
                            received
                                .decision(WorkOrderStep::Closure)
                                .and_then(|closed| closed.reason.clone()),
                            closure.result.clone(),
                        )
                    };
                    (
                        WorkOrderInput::close_with(closure.outcome, evidence, stated, result),
                        "close",
                    )
                }
                RelayEffect::Sever => (WorkOrderInput::sever(), "seat-ended-sever"),
                RelayEffect::HolderGone => (
                    WorkOrderInput::close_because(
                        WorkOrderCloseOutcome::Failed,
                        Vec::new(),
                        WorkOrderReason::default()
                            .with_note("the other side's order ended with its holder gone"),
                    ),
                    "holder-gone",
                ),
                RelayEffect::Find
                | RelayEffect::Inspect
                | RelayEffect::Refresh
                | RelayEffect::Follow
                | RelayEffect::ReadSeats
                | RelayEffect::ReadHolder
                | RelayEffect::Complete { .. }
                | RelayEffect::Backlog { .. } => {
                    return Err("non-write relay instruction at the write endpoint".into());
                }
            };
        let original = side
            .original
            .as_ref()
            .ok_or("no receiving order for a mirrored input")?;
        let request = WorkOrderInputRequest::new(sent.id.clone(), sent.version, input);
        let key =
            WorkAdmissionKey::new(format!("carried-{what}-{}", original.as_str())).map_err(text)?;
        self.host.tried(
            &format!("the {what} brought back to a sending half"),
            self.inbox.order_input(request, key).await,
        )
    }

    async fn on_received(
        &self,
        input: WorkOrderInput,
        key: &str,
        what: &str,
    ) -> Result<Option<meerkat::WorkOrderRefusal>, String> {
        let order = self.received()?;
        let request = WorkOrderInputRequest::new(order.id.clone(), order.version, input);
        let key =
            WorkAdmissionKey::new(format!("carried-{key}-{}", order.id.as_str())).map_err(text)?;
        self.host
            .tried(what, self.side()?.outbox.order_input(request, key).await)
    }

    async fn on_unsent(
        &self,
        input: WorkOrderInput,
        key: &str,
        what: &str,
    ) -> Result<Option<meerkat::WorkOrderRefusal>, String> {
        let request = WorkOrderInputRequest::new(self.sent.id.clone(), self.sent.version, input);
        let key = WorkAdmissionKey::new(format!("carried-{key}-{}", self.sent.id.as_str()))
            .map_err(text)?;
        self.host
            .tried(what, self.inbox.order_input(request, key).await)
    }
}
