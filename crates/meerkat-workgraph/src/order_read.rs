//! What a party reads of an order.
//!
//! A read answers a party about its own orders and nobody else. It is a
//! value of its own shape ([`WorkOrderRead`]) and never the stored record:
//! it holds no field of the record's type, so nothing can take a read back
//! as a record, and the compiler keeps that. The key and digest of an input
//! are kept only on the decisions the reader itself made, so no party can
//! rebuild another party's receipt. A read writes nothing; an order that no
//! longer stands as its stored state says (an offer whose stated time has
//! run out, an accepted order whose holder holds the subject no longer),
//! and whose end no commit has recorded, is read with that standing.
//!
//! No read is served to an actor that is no party of the order, with two
//! exceptions the host makes at binding: an operator it marked reads an
//! order of its scope as a party does, one by its id or each of them in a
//! page of their own, and an observer it marked for one exchange reads the
//! orders this graph sent under that exchange, reduced
//! ([`WorkOrderObservation`], [`read_for_observer`]).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::machine::WorkGraphMachine;
use crate::order::{
    ProposedWorkItem, WorkActorRecord, WorkAuthorityBasis, WorkCounterpartOrderRef, WorkExchangeId,
    WorkOrder, WorkOrderCarried, WorkOrderClosure, WorkOrderDecision, WorkOrderDesignation,
    WorkOrderId, WorkOrderInputKind, WorkOrderKind, WorkOrderLapseCause, WorkOrderParent,
    WorkOrderParty, WorkOrderReason, WorkOrderReasonCode, WorkOrderSeverCause, WorkOrderStanding,
    WorkOrderState, WorkOrderStep, WorkOrderSubject, WorkOrderTerms,
};
use crate::types::{WorkAdmission, WorkItem, WorkNamespace};

/// What a party reads of an order: the order's own fields, made for one
/// reader.
///
/// The fields are the record's ([`WorkOrder`]), by the same names and with
/// the same wire form, with two differences: `decisions` holds the key and
/// digest of an input only where the reader made it, and `standing` says
/// how the order stood when it was read. One member is no field of the
/// record: `carried`, what the host answered the offerer of an order sent
/// to the other side of an exchange. A read made for an observer of an
/// exchange differs in more: its parties, subject, terms, closure and
/// decisions are cut down to what the other side of the exchange is told
/// ([`WorkOrderObservation`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkOrderRead {
    /// Identity, minted at the offer.
    pub id: WorkOrderId,
    /// Realm the order lives in.
    pub realm_id: String,
    /// Namespace the order lives in.
    pub namespace: WorkNamespace,
    /// The order contract version it was offered under.
    pub protocol: u32,
    /// The record's version; a later input states the version it read.
    pub version: u64,
    /// What the order is about.
    pub kind: WorkOrderKind,
    /// Who offered.
    pub offerer: WorkOrderParty,
    /// The intended acceptor.
    pub acceptor: WorkOrderParty,
    /// What the order concerns.
    pub subject: WorkOrderSubject,
    /// For a delegated child: the parent it preserves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<WorkOrderParent>,
    /// The terms of the offer.
    #[serde(default, skip_serializing_if = "WorkOrderTerms::is_empty")]
    pub terms: WorkOrderTerms,
    /// The stored lifecycle state.
    pub state: WorkOrderState,
    /// How it was closed, once closed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closure: Option<WorkOrderClosure>,
    /// The earlier order this one replaced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<WorkOrderId>,
    /// The later order that replaced this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<WorkOrderId>,
    /// For the receiving half of an exchange: the other side's order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counterpart_order: Option<WorkCounterpartOrderRef>,
    /// Each decision, in the order made, as its reader may have it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub decisions: Vec<WorkOrderReadDecision>,
    /// When the offer committed.
    pub created_at: DateTime<Utc>,
    /// When the last input committed.
    pub updated_at: DateTime<Utc>,
    /// When the order reached a terminal state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_at: Option<DateTime<Utc>>,
    /// How the order stood when it was read. A read records nothing, so an
    /// offer whose stated time has run out is still `offered` in `state`,
    /// and says so here.
    pub standing: WorkOrderStanding,
    /// Whether the other side of its exchange has this offer yet, as the
    /// host answered when the order was read.
    ///
    /// Stated only to the offerer of an order it offered to the other side
    /// of an exchange, while the order's stored state is `offered` (and to
    /// an operator the host marked, which reads one order as a party
    /// does). It is absent on every other read: an order between two
    /// parties of this graph, an order the other side offered, an order
    /// that was decided or ended, an observer's read, and a service with
    /// no host answers. So an absent member says that nothing was asked,
    /// never that the offer was carried.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub carried: Option<WorkOrderCarried>,
    /// The party's assignment has a required file or result that cannot
    /// currently be shown. No private file metadata is provided by this flag.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub files_unavailable: bool,
}

impl WorkOrderRead {
    /// The decision of `step`, if that step was taken.
    pub fn decision(&self, step: WorkOrderStep) -> Option<&WorkOrderReadDecision> {
        self.decisions.iter().find(|decision| decision.step == step)
    }

    /// Whether the offerer asked the other side of an exchange to take
    /// this offer back: the order holds the decision entry of that step.
    /// Every reader of the order is shown that entry, so this answers
    /// alike for a party, an operator and an observer.
    pub fn take_back_requested(&self) -> bool {
        self.decision(WorkOrderStep::TakeBack).is_some()
    }

    /// The party that holds the subject under this order: the acceptor
    /// while the order is accepted, otherwise none.
    pub fn holder(&self) -> Option<&WorkOrderParty> {
        (self.state == WorkOrderState::Accepted).then_some(&self.acceptor)
    }
}

/// One decision on an order, as a reader may have it: the record's
/// decision ([`WorkOrderDecision`]), with the input's key and digest only
/// where the reader made the input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkOrderReadDecision {
    /// The step this decision took.
    pub step: WorkOrderStep,
    /// The input that made it.
    pub input: WorkOrderInputKind,
    /// Who made it; `None` when no party did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<WorkActorRecord>,
    /// The authority it stood on.
    pub authority: WorkAuthorityBasis,
    /// The input's key and digest, where the reader made the input.
    /// `None` on every other decision: another party's, and one no party
    /// made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<WorkAdmission>,
    /// The order's version after this decision.
    pub order_version: u64,
    /// The subject item's revision before the commit, when it touched an
    /// existing item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_revision_before: Option<u64>,
    /// The subject item's revision after the commit, when it touched or
    /// created the item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_revision_after: Option<u64>,
    /// The stated reason. Of a request to take an offer back, only the
    /// party that made the request reads the reason as stated; everyone
    /// else who reads the order is told its typed cause where it states
    /// one and no reason otherwise, so the read does not tell whether a
    /// note exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<WorkOrderReason>,
    /// Why the order lapsed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lapse_cause: Option<WorkOrderLapseCause>,
    /// Why the host severed this half.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sever_cause: Option<WorkOrderSeverCause>,
    /// When the commit made it.
    pub at: DateTime<Utc>,
}

/// When the offer of `order` ran out, if it has by `now`: an offer stands
/// until its stated instant and not at it (the instant a party's input is
/// refused from, in `order_lifecycle::decide`).
///
/// Read by the consumer rows only: since [`standing_at`] asks the lifecycle
/// machine, no served path compares the offer's time here.
#[cfg(test)]
pub(crate) fn offer_ran_out_at(order: &WorkOrder, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    match (order.state, order.terms.offer_expires_at) {
        (WorkOrderState::Offered, Some(expires_at)) if expires_at <= now => Some(expires_at),
        _ => None,
    }
}

/// How `order` stands at `now`, read against its subject item where a
/// local holder holds one (`subject`: that item as stored now; `None` for
/// an order that is not accepted, and for a holder on the other side of an
/// exchange, whose item is in its own graph).
///
/// The stored state is the present state unless the read shows otherwise:
/// an offer past its stated time, an accepted order whose subject item
/// was ended outside the order, or one whose holder holds the item no
/// longer (its claim is gone, another's, or past its lease). None of the
/// three is written by a read; each is recorded by the input that finds
/// it. A holder whose seat has ended while it still has the item's claim
/// is not told here: that is the host's answer, asked only by an input.
pub(crate) fn standing_at(
    order: &WorkOrder,
    subject: Option<&WorkItem>,
    now: DateTime<Utc>,
) -> WorkOrderStanding {
    // A row in the independent order listing can explicitly carry no
    // verdict. Preserve the refusal without withholding the other rows.
    try_standing_at(order, subject, now).unwrap_or(WorkOrderStanding::NotClassified)
}

pub(crate) fn try_standing_at(
    order: &WorkOrder,
    subject: Option<&WorkItem>,
    now: DateTime<Utc>,
) -> Result<WorkOrderStanding, crate::WorkGraphError> {
    let subject = subject
        .map(|item| WorkGraphMachine::classify_terminality(item).map(|terminal| (item, terminal)))
        .transpose()?;
    Ok(crate::order_lifecycle::classify_standing(
        order, subject, now,
    ))
}

/// What a reader that did not make a request to take an offer back is told
/// of its reason: the typed cause, and never the note. A cause that says
/// nothing is left out, as where no reason was stated at all, so such a
/// read is the same whether a note exists or not.
fn request_reason_as_told(reason: Option<WorkOrderReason>) -> Option<WorkOrderReason> {
    reason
        .map(|reason| reason.code)
        .filter(|code| *code != WorkOrderReasonCode::Unspecified)
        .map(WorkOrderReason::new)
}

/// The read of `order` for `reader`, a party of it, at `now`; `subject` is
/// what [`standing_at`] takes.
///
/// The record is taken apart field by field, with no rest pattern: a field
/// added to the record does not build until it is placed here, kept or
/// left out on purpose.
pub(crate) fn read_for(
    reader: &WorkOrderParty,
    order: WorkOrder,
    subject: Option<&WorkItem>,
    now: DateTime<Utc>,
) -> WorkOrderRead {
    let standing = standing_at(&order, subject, now);
    let WorkOrder {
        id,
        realm_id,
        namespace,
        protocol,
        version,
        kind,
        offerer,
        acceptor,
        subject,
        parent,
        terms,
        state,
        closure,
        supersedes,
        superseded_by,
        counterpart_order,
        decisions,
        created_at,
        updated_at,
        terminal_at,
    } = order;
    let decisions = decisions
        .into_iter()
        .map(|decision| {
            let WorkOrderDecision {
                step,
                input,
                actor,
                authority,
                identity,
                order_version,
                item_revision_before,
                item_revision_after,
                reason,
                lapse_cause,
                sever_cause,
                at,
            } = decision;
            let own = actor.as_ref().map(|record| &record.party) == Some(reader);
            // The note of a request to take an offer back stays with the
            // party that made it. Everyone else who reads the order (the
            // other party, an operator of the host) is told the typed
            // cause, where the request states one.
            let reason = if step == WorkOrderStep::TakeBack && !own {
                request_reason_as_told(reason)
            } else {
                reason
            };
            WorkOrderReadDecision {
                step,
                input,
                actor,
                authority,
                identity: identity.filter(|_| own),
                order_version,
                item_revision_before,
                item_revision_after,
                reason,
                lapse_cause,
                sever_cause,
                at,
            }
        })
        .collect();
    WorkOrderRead {
        files_unavailable: false,
        id,
        realm_id,
        namespace,
        protocol,
        version,
        kind,
        offerer,
        acceptor,
        subject,
        parent,
        terms,
        state,
        closure,
        supersedes,
        superseded_by,
        counterpart_order,
        decisions,
        created_at,
        updated_at,
        terminal_at,
        standing,
        // The host is asked by the service that serves the read, and only
        // for the offerer of a sending half that is still offered.
        carried: None,
    }
}

/// One live order that an exchange carries, as the host's own services list
/// it ([`crate::WorkGraphService::orders_of_the_withdrawn_exchange`] for one
/// exchange, [`crate::WorkGraphService::orders_carried_by_exchanges`] for
/// every exchange): what the host needs to sever it, and nothing of its
/// content.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkOrderCarriedHalf {
    /// The order.
    pub order_id: crate::order::WorkOrderId,
    /// The exchange that carries it: the one the order's party on the
    /// other side was pinned to, as the stored order names it.
    pub exchange: crate::order::WorkExchangeId,
    /// The generation of the exchange's declaration that the order's party
    /// on the other side was pinned under.
    pub generation: u64,
    /// The order's stored state: offered or accepted.
    pub state: crate::order::WorkOrderState,
}

/// Which of the offerer's own words an observer of an exchange is shown.
///
/// It is the disclosure rule of the exchange's declaration as the host
/// states it at binding: the rule its carrier applies when it writes the
/// receiving half of an order, so an observer reads of a sending half what
/// a party reads of the receiving half. Nothing is disclosed unless a flag
/// says so ([`WorkOrderDisclosure::none`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkOrderDisclosure {
    /// The proposed item's title. Withheld, the title reads as
    /// [`undisclosed_work_title`].
    pub title: bool,
    /// The proposed item's description.
    pub description: bool,
    /// The offer's terms, whole: its stated time, the holder's lease and
    /// its note.
    pub terms: bool,
}

impl WorkOrderDisclosure {
    /// Nothing of the offerer's words.
    pub const fn none() -> Self {
        Self {
            title: false,
            description: false,
            terms: false,
        }
    }

    /// The same rule, with the title shown.
    #[must_use]
    pub const fn with_title(mut self) -> Self {
        self.title = true;
        self
    }

    /// The same rule, with the description shown.
    #[must_use]
    pub const fn with_description(mut self) -> Self {
        self.description = true;
        self
    }

    /// The same rule, with the terms shown.
    #[must_use]
    pub const fn with_terms(mut self) -> Self {
        self.terms = true;
        self
    }
}

/// The host's mark of an observer of work orders: one exchange, at one
/// generation of its declaration, with the disclosure rule of that
/// declaration.
///
/// **Host-bound, never caller-supplied.** Like [`WorkActor`](crate::WorkActor)
/// it has no `Deserialize` and no `Serialize`: no request, tool argument or
/// stored context can produce one. Core cannot tell who may watch an
/// exchange. The host says so, on the service it binds for one caller
/// ([`WorkGraphService::observing_orders`](crate::WorkGraphService::observing_orders)),
/// from an entitlement it verified for that caller and that exchange and
/// from its own CURRENT declaration. What entitles a caller is the host's
/// rule to state and to check: it may be that the host's own access checks
/// allow this caller to view both mobs of the exchange. The mark is never
/// bound from a request, from a name or a claim the caller supplies, or
/// from a disclosure rule alone. A host that cannot verify the entitlement
/// binds no mark.
///
/// The mark is a value of the bound service: it lives as long as that
/// service value does. A host that keeps a bound service (for a stream, in
/// a cached session) keeps a mark whose generation or entitlement may have
/// ended, so a host binds it anew for each request.
///
/// The mark reaches the halves THIS graph sent under the exchange and no
/// other: an order whose acceptor is on the other side. Such a half holds
/// this side's own offer and, beyond it, only what the other side itself
/// brought back through the exchange, so its reduced read tells no more
/// than the other side is told, whatever a host's carrier brings across. A
/// half this graph RECEIVED is not reached: it answers an observer as an
/// order that does not exist. The same order is read as the sending half
/// in the graph that offered it, so an observer bound only in the
/// accepting graph reads nothing of what that graph received.
///
/// The mark widens two reads and nothing else: the read of one order by its
/// id and the page that names the exchange. Of the halves this graph sent
/// it reaches only those whose acceptor is on the other side of `exchange`
/// and was pinned under `generation`: after the exchange is declared again, a mark of the new
/// generation reaches no order of the old one, and a mark of the old one no
/// order of the new.
#[derive(Clone)]
#[non_exhaustive]
pub struct WorkOrderObservation {
    /// The exchange whose orders are observed.
    pub exchange: WorkExchangeId,
    /// The generation of the exchange's declaration the mark was bound
    /// under.
    pub generation: u64,
    /// What the observer is shown of the offerer's own words.
    pub disclosure: WorkOrderDisclosure,
    /// The reference a party of THIS graph reads under where the host
    /// names it by nothing ([`Self::with_party_names`]): a stand-in that
    /// says "a party of this side" and nothing of who. An observer never
    /// reads a party of this graph by its own key or seat.
    pub this_side: crate::order::WorkCounterpartPartyRef,
    /// How the host names a party of this graph to the other side.
    party_names: Option<PartyNames>,
}

/// The host's naming of a party of this graph to the other side of an
/// exchange: the reference its carrier writes for that party into the other
/// side's half, or `None` for a party it tells the other side nothing of.
type PartyNames = std::sync::Arc<
    dyn Fn(&crate::types::WorkOwnerKey) -> Option<crate::order::WorkCounterpartPartyRef>
        + Send
        + Sync,
>;

impl std::fmt::Debug for WorkOrderObservation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkOrderObservation")
            .field("exchange", &self.exchange)
            .field("generation", &self.generation)
            .field("disclosure", &self.disclosure)
            .field("this_side", &self.this_side)
            .field("names_parties", &self.party_names.is_some())
            .finish()
    }
}

impl WorkOrderObservation {
    /// An observation of `exchange` at `generation` under `disclosure`, in
    /// which every party of this graph reads as `this_side` until the host
    /// says how it names each ([`Self::with_party_names`]).
    pub const fn new(
        exchange: WorkExchangeId,
        generation: u64,
        disclosure: WorkOrderDisclosure,
        this_side: crate::order::WorkCounterpartPartyRef,
    ) -> Self {
        Self {
            exchange,
            generation,
            disclosure,
            this_side,
            party_names: None,
        }
    }

    /// The same observation, in which a party of this graph reads under
    /// the reference the host names THAT party by to the other side: what
    /// its carrier writes for the party into the other side's half. It is
    /// all the other side is told of who acts here, so it is all an
    /// observer reads. `names` answers `None` for a party the host tells
    /// the other side nothing of, which then reads as
    /// [`Self::this_side`].
    #[must_use]
    pub fn with_party_names(
        mut self,
        names: impl Fn(&crate::types::WorkOwnerKey) -> Option<crate::order::WorkCounterpartPartyRef>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.party_names = Some(std::sync::Arc::new(names));
        self
    }

    /// The reference a party of this graph reads under.
    fn reference_for(
        &self,
        key: &crate::types::WorkOwnerKey,
    ) -> crate::order::WorkCounterpartPartyRef {
        self.party_names
            .as_ref()
            .and_then(|names| names(key))
            .unwrap_or_else(|| self.this_side.clone())
    }

    /// Whether this mark reaches `order`: a half this graph SENT, whose
    /// acceptor is on the other side of the mark's exchange, the id
    /// compared whole, pinned under the mark's generation. A half this
    /// graph received (its offerer is on the other side) is not reached.
    pub(crate) fn carries(&self, order: &WorkOrder) -> bool {
        matches!(
            order.acceptor.designation(),
            WorkOrderDesignation::Counterpart { exchange, .. } if exchange == self.exchange
        ) && order.acceptor.exchange_generation() == Some(self.generation)
    }
}

/// The title a proposed item reads under where the exchange's disclosure
/// rule withholds the offerer's own: it names the exchange and nothing of
/// the work. A host's carrier writes the same title into the receiving half
/// it makes under that rule, so the two halves read alike.
pub fn undisclosed_work_title(exchange: &WorkExchangeId) -> String {
    format!("Work offered under {exchange}")
}

/// The read of `order` for an observer the host marked with `observation`,
/// at `now`.
///
/// An observer of an exchange reads NO MORE than the other side of that
/// exchange is told. The service makes this read only of a half this graph
/// sent ([`WorkOrderObservation`]), which holds nothing of this graph but
/// its own offer; what follows is the read's own floor and holds for any
/// record, a received half included: an item of this graph, an evidence
/// id, a successor, an operator's key and a fence reference are withheld
/// here although no order the service reaches for an observer holds them.
/// So the read holds:
///
/// - the order's id, scope, protocol, kind, version, state and times, and
///   its reference to the other side's order: as a party reads them;
/// - each PARTY as the exchange names it: the other side as the order
///   pinned it, and a party of this graph under the reference the host
///   names it by to the other side
///   ([`WorkOrderObservation::with_party_names`]; a party it names by
///   nothing under [`WorkOrderObservation::this_side`]), never by its own
///   key or seat;
/// - of the SUBJECT, a proposed item: its title and its description only
///   where the mark's disclosure shows them (a withheld title reads as
///   [`undisclosed_work_title`]). An item of this graph is not named, by id
///   or by revision: an accepted half reads as proposed work under the
///   title that names the exchange;
/// - the TERMS whole, or none of them;
/// - of a CLOSURE its outcome: no evidence id of this graph and no
///   successor order; and its result text only where the party on the
///   other side of the exchange closed the order (the text of a party of
///   this graph is its own, as its reason is);
/// - never the parent, the replaced or the replacing order;
/// - of each DECISION its step, input, version, causes and time; its actor
///   as the exchange names it (an actor of this graph reads as a party of
///   this graph does, an operator included); its authority without a host's
///   fence reference; never the input's key or digest, never an item
///   revision; and the stated reason only where the party on the other
///   side of the exchange made the decision (a reason of a party of this
///   graph is its own), but for the typed cause of a request to take an
///   offer back, which is told as the other side is told it: without
///   the note, and not at all where it says nothing;
/// - a STANDING derived from what is shown and nothing else: the offer's
///   stated time counts only where the terms are shown, so a withheld time
///   is not told by reading twice, and this graph's subject item is not
///   read at all, so a hold that ended with no step of the order is not
///   told either.
///
/// As in [`read_for`], the record is taken apart field by field with no
/// rest pattern: a field added to the record does not build until it is
/// placed here, shown or withheld on purpose.
pub(crate) fn read_for_observer(
    observation: &WorkOrderObservation,
    order: WorkOrder,
    now: DateTime<Utc>,
) -> WorkOrderRead {
    let disclosure = observation.disclosure;
    // The standing is derived from what is shown: withheld terms count for
    // nothing, and this graph's subject item is not read.
    let mut order = order;
    order.terms.files = None;
    if !disclosure.terms {
        order.terms = WorkOrderTerms::default();
    }
    let standing = standing_at(&order, None, now);
    // A party of this graph, as the exchange names it to the other side.
    let as_named = |party: WorkOrderParty| match party.owner_key() {
        Some(key) => WorkOrderParty::counterpart(
            observation.exchange.clone(),
            observation.generation,
            observation.reference_for(key),
        ),
        None => party,
    };
    let WorkOrder {
        id,
        realm_id,
        namespace,
        protocol,
        version,
        kind,
        offerer,
        acceptor,
        subject,
        parent: _,
        terms,
        state,
        closure,
        supersedes: _,
        superseded_by: _,
        counterpart_order,
        decisions,
        created_at,
        updated_at,
        terminal_at,
    } = order;
    let subject = match subject {
        WorkOrderSubject::Proposed(ProposedWorkItem { title, description }) => {
            let shown = ProposedWorkItem::new(if disclosure.title {
                title
            } else {
                undisclosed_work_title(&observation.exchange)
            });
            WorkOrderSubject::Proposed(match description.filter(|_| disclosure.description) {
                Some(description) => shown.with_description(description),
                None => shown,
            })
        }
        WorkOrderSubject::Item {
            item_id: _,
            item_revision: _,
        } => WorkOrderSubject::Proposed(ProposedWorkItem::new(undisclosed_work_title(
            &observation.exchange,
        ))),
    };
    // A closure's result text follows the rule of a stated reason: it is
    // shown where the party on the other side of the exchange closed the
    // order (it crossed the exchange already), and withheld where a party
    // of this graph closed it (that text is its own).
    let closed_by_the_other_side = decisions.iter().any(|decision| {
        decision.step == WorkOrderStep::Closure
            && decision
                .actor
                .as_ref()
                .is_some_and(|record| !record.party.is_local())
    });
    let closure = closure.map(|closure| {
        let WorkOrderClosure {
            file_result: _,
            outcome,
            evidence: _,
            successor: _,
            result,
        } = closure;
        WorkOrderClosure {
            file_result: None,
            outcome,
            evidence: Vec::new(),
            successor: None,
            result: result.filter(|_| closed_by_the_other_side),
        }
    });
    let decisions = decisions
        .into_iter()
        .map(|decision| {
            let WorkOrderDecision {
                step,
                input,
                actor,
                authority,
                identity: _,
                order_version,
                item_revision_before: _,
                item_revision_after: _,
                reason,
                lapse_cause,
                sever_cause,
                at,
            } = decision;
            let crossed_the_exchange = actor
                .as_ref()
                .is_some_and(|record| !record.party.is_local());
            let actor = actor.map(|record| {
                if record.party.is_local() {
                    WorkActorRecord {
                        party: as_named(record.party),
                        source: crate::order::WorkActorSource::Counterpart,
                    }
                } else {
                    record
                }
            });
            let authority = match authority {
                WorkAuthorityBasis::HostFence { reference: _ } => WorkAuthorityBasis::HostFence {
                    reference: String::new(),
                },
                grant @ WorkAuthorityBasis::NamespaceGrant { .. } => grant,
            };
            WorkOrderReadDecision {
                step,
                input,
                actor,
                authority,
                identity: None,
                order_version,
                item_revision_before: None,
                item_revision_after: None,
                // A request to take an offer back is told to an observer
                // as it is told to the other side: its typed cause, where
                // it states one, and never its note.
                reason: if step == WorkOrderStep::TakeBack {
                    request_reason_as_told(reason)
                } else {
                    reason.filter(|_| crossed_the_exchange)
                },
                lapse_cause,
                sever_cause,
                at,
            }
        })
        .collect();
    WorkOrderRead {
        files_unavailable: false,
        id,
        realm_id,
        namespace,
        protocol,
        version,
        kind,
        offerer: as_named(offerer),
        acceptor: as_named(acceptor),
        subject,
        parent: None,
        terms,
        state,
        closure,
        supersedes: None,
        superseded_by: None,
        counterpart_order,
        decisions,
        created_at,
        updated_at,
        terminal_at,
        standing,
        // An observer is not the offerer: it is told nothing of it.
        carried: None,
    }
}
