//! Canonical lifecycle authority for ONE work order.
//!
//! A work order is one party of a WorkGraph offering work to another: it is
//! offered, then accepted, declined, withdrawn, replaced or left to run out,
//! and an accepted order is closed, handed over, lapses or is severed. This
//! machine owns which of those happens, by whom, at which version, and on
//! which facts: the order's phase, its version, the offer's stated time and
//! the kind of each party (an owner of this graph with or without a seat, or
//! the counterpart of an exchange).
//!
//! # Scope discipline
//!
//! Record-scoped: one machine state per order, rebuilt from the stored order.
//! Clock-free and host-free: every input carries the clock reading and the
//! host's answers as raw facts, and the guards decide. The machine does NOT
//! own:
//!
//! - **Storage.** Whether a key is a replay or a conflict, the live slot of
//!   an item, a race lost inside a commit, the lookup of the order, and what
//!   a step writes beside the order.
//! - **The request's shape.** The protocol number, a completed closure
//!   without evidence. (That a transfer keeps its item in this graph is the
//!   machine's at the accept, where it knows what the order offers; the
//!   offer's own shape check stays the service's.)
//! - **The subject item's own rules, and other orders.** Whether an item can
//!   change hands from its offerer, whether a parent is held, whether named
//!   evidence is current, and the item machine's claim and close rules. The
//!   order service decides those on the item, at the point the machine names
//!   (see the staging discipline).
//! - **Identity.** It holds no party and no item. The shell compares the
//!   bound actor with the order's two parties and reports the relation, and
//!   reports what the order offers as its subject.
//!
//! # What a move does to the subject
//!
//! The machine does not write the subject item or the attention bound to
//! it, but it OWNS which of them a move of the order carries, and names each
//! as an effect: an accepted assignment creates the item and claims it for
//! the acceptor; an accepted transfer releases the item, claims it for the
//! acceptor and stops the attention bound to it; a holder's closure closes
//! the item with the outcome it states (the item's own close stops its
//! attention); a sever at a seat end releases the item and stops its
//! attention. A lapse, an expiry, a decline, a withdrawal, a replacement
//! and a hand-over carry none: a lapse stops nothing, the claim is already
//! gone and the item may be another's. Where the holder is the other side
//! of an exchange the item is in its graph and nothing of this graph is
//! touched. The composition `work_order_item_bundle` routes each effect to
//! the item's or the attention's own machine, and the order commit realizes
//! them in one transaction.
//!
//! # The host's sever
//!
//! A sever is the host's act on one half of an order and records no
//! decision of a party. A party asks for one where its holder's seat ended
//! (`Sever`: the offerer, or an operator the host marked; for a sending
//! half, the acceptor on the other side of the exchange, which reports
//! that its own holder's seat ended and is believed as its decline or its
//! closure is: that sever names no act on an item; and, for a receiving
//! half, the offerer on the other side of the exchange, where the host of
//! this graph knows the holder's seat to have ended: that sever ends the
//! order alone and names no act either (`SeverSeatEndedAcross`), since the
//! release of an item is an act of the graph that holds it). The host itself
//! makes one for its withdrawal of the exchange that carries the order
//! (`SeverByHost`): a sending half whose exchange is gone would otherwise
//! stand offered or accepted for ever. That input names no version and
//! binds no party; the machine admits it only with the host's origin
//! bound, no party bound and the cause `ExchangeWithdrawn`, only for an
//! order the exchange carries, and severs an offered half at the second
//! version and an accepted half at the third. A half that has ended, a
//! severed one included, is refused (`order_state_mismatch`): the repeat
//! of the same sever never reaches the machine, because the service
//! answers it from the key its first commit recorded. The input reads no
//! clock, so an offered half whose stated time has run out and was not
//! observed is severed like any offered half. Every sever names its cause
//! beside the move (`SeverObserved`), as a lapse does. The host's sever
//! ends the order with its reason and names no act on a subject item, on
//! either half: the receiving item, its claim and its attention are
//! untouched. A live local claim goes on under the normal local claim,
//! expiry and attention rules, and an authorized local actor may act on
//! the item separately. It promises neither perpetual ownership nor a
//! delivery to the other side.
//!
//! # Staging discipline
//!
//! The order service reads in stages on purpose: the order first, the
//! subject item next, the host last, so that a caller that is no party
//! causes no question and an answer is as fresh as it can be when the
//! commit holds it. A fact of a later stage may therefore be absent
//! (`NotRead`, `NotAsked`). Where the machine needs it, it answers
//! `FactsRequired` naming exactly what to read next and moves nothing; the
//! shell reads that, and asks again with it. The machine thereby owns the
//! order of asking as well as the decision. That includes the service's
//! own checks on the subject item, which the machine does not decide: it
//! asks for them by name (`ItemPreconditions`) where they run, which is
//! where the service ran them before the machine was asked:
//!
//! - at an OFFER: the offerer's own standing with the host first, then the
//!   item's preconditions, then everything about the acceptor. A caller
//!   with no standing of its own learns nothing about the item: a member
//!   whose seat was replaced, offering an item that also fails, is
//!   answered `authority_not_live`;
//! - at an ACCEPT and a CLOSURE: the item's preconditions first (behind
//!   the party, the version, the state, at an accept the offer's time and
//!   the item's custody, at a closure the holder's hold on the subject as
//!   read, where a lapse answers), then the caller's own standing with the
//!   host, then the other party's.
//!
//! So the item's own refusal answers before every answer about the OTHER
//! party at all three inputs, and before the caller's own standing at an
//! accept and a closure only. The shell runs the checks there, answers the
//! item's own refusal itself where one fails, and tells the machine only
//! that they hold.
//!
//! One pick is the shell's, because it is a pick of an input and not of an
//! answer: at a successor's accepted transfer the accepted order already
//! on the item is given `HandOver` first, stating only whether the
//! successor was offered by that order's holder; where the machine answers
//! that it was not, the shell gives `Lapse` with the subject as the commit
//! leaves it. The machine refuses the wrong pick, so the shell cannot end
//! that order by the input it prefers.
//!
//! # Totality discipline
//!
//! Every (phase, input) pair has an explicit arm. A refusal arm stays in the
//! phase it matched and changes nothing, with two exceptions the service's
//! rules name: an accept, decline or withdrawal that meets an offer whose
//! time ran out records the expiry AND refuses, and a closure by a holder
//! that holds the subject no longer records the lapse AND refuses. There is
//! no catch-all arm.

use meerkat_machine_dsl::machine;

use super::OptionValueExt;

/// How the bound actor of an input relates to the order's two parties. The
/// shell compares parties whole, a pinned seat or generation included, and
/// reports the result; it decides nothing with it.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkOrderActorRelation {
    /// The service is bound to no actor.
    #[default]
    Unbound,
    /// The bound actor is the order's offerer.
    Offerer,
    /// The bound actor is the order's intended acceptor.
    Acceptor,
    /// The bound actor is neither party of the order.
    Neither,
}

/// What kind of party stands on one side of an order, or acts on it.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkOrderPartyKind {
    /// An owner of this graph that is no mob member: it has no seat, and
    /// stands on no answer of the host.
    #[default]
    Principal,
    /// A mob member of this graph, pinned to a seat.
    Member,
    /// The counterpart of an exchange, pinned to a declaration's generation.
    Counterpart,
}

/// What the host answers now about a party's seat or declaration, against
/// what the party is pinned to.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkOrderStandingAnswer {
    /// The host was not asked.
    #[default]
    NotAsked,
    /// The host seats no such member, or no such declaration stands.
    NoAnswer,
    /// The host answers exactly the seat or generation the party is pinned
    /// to.
    Pinned,
    /// The host answers another seat or generation.
    Other,
}

/// What the host answers about who stands behind a new offer's acceptor:
/// the seat of a mob member, or the declaration of an exchange.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkOrderAcceptorAnswer {
    /// The host was not asked.
    #[default]
    NotAsked,
    /// No seat stands for the member, or no declaration for the exchange.
    Absent,
    /// A seat or a declaration stands: the offer is pinned to it.
    Present,
}

/// What the host answers about a new offer's acceptor under its declaration,
/// in this load of the acceptor's mob.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkOrderApplyAnswer {
    /// The host was not asked.
    #[default]
    NotAsked,
    /// No declaration of the host names the acceptor.
    NotDeclared,
    /// A declaration names the acceptor and no apply of this load stands.
    NotApplied,
    /// An apply of this load pinned exactly the seat the host answered.
    AppliedToAnsweredSeat,
    /// An apply of this load pinned another seat.
    AppliedToAnotherSeat,
}

/// What the host answers about whether the seat an accepted order pinned
/// for its holder has ended.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkOrderSeatEndAnswer {
    /// The host was not asked.
    #[default]
    NotAsked,
    /// The seat stands.
    Stands,
    /// The host knows the seat to have ended.
    Ended,
    /// The host cannot tell. Nothing is ended on this answer.
    CannotTell,
}

/// The subject item of an accepted order, as the shell read it.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkOrderSubjectItem {
    /// Not read, or there is nothing to read.
    #[default]
    NotRead,
    /// The item reached a terminal status.
    Ended,
    /// The item is in progress.
    InProgress,
    /// The item is neither terminal nor in progress.
    NotInProgress,
}

/// Whose claim the subject item carries, as the shell read it.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkOrderSubjectClaim {
    /// The item carries no claim.
    #[default]
    NoClaim,
    /// The claim is the order's holder's.
    Holder,
    /// The claim is another owner's.
    Another,
}

/// The keyed step a move of the order takes.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkOrderStepKind {
    /// The offer that creates the order.
    #[default]
    Offer,
    /// The one decision that ends the offered state.
    Decision,
    /// The closure of an accepted order.
    Closure,
    /// The offerer's request to take an offer back from the other side of
    /// an exchange. It ends nothing: the order stays offered.
    TakeBack,
}

/// Why an accepted order lapsed.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkOrderLapseKind {
    /// The holder's claim on the subject is gone, another's, or past its
    /// lease.
    #[default]
    HolderClaimEnded,
    /// The subject item reached a terminal status outside the order.
    ItemEndedOutsideOrder,
}

/// How a read classifies an order against the present.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkOrderStandingKind {
    /// The stored phase is the present one.
    #[default]
    Current,
    /// Still offered, but the offer's stated time has run out.
    OfferExpiredUnobserved,
    /// Still accepted, but the holder holds the subject no longer.
    HolderLapsedUnobserved,
    /// Still accepted, but the subject item ended outside the order.
    ItemEndedUnobserved,
}

/// Why an input was refused. Each member is one existing wire code of the
/// order service, by name; the machine adds none.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkOrderLifecycleRefusal {
    /// `actor_required`
    #[default]
    ActorRequired,
    /// `not_intended_acceptor`
    NotIntendedAcceptor,
    /// `not_offerer`
    NotOfferer,
    /// `stale_order_version`
    StaleOrderVersion,
    /// `order_state_mismatch`
    OrderStateMismatch,
    /// `offer_expired`
    OfferExpired,
    /// `authority_not_live`
    AuthorityNotLive,
    /// `authority_fence_unsupported`
    AuthorityFenceUnsupported,
    /// `counterpart_decides`
    CounterpartDecides,
    /// `order_not_found`
    OrderNotFound,
    /// `custody_stays_local`
    CustodyStaysLocal,
}

/// Why an input is no input of an order's lifecycle at all: what the order
/// service answers as invalid input or an invalid transition, not as a
/// refusal code.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkOrderLifecycleInvalid {
    /// An order has two different parties: the offerer offered to itself.
    #[default]
    OffererIsAcceptor,
    /// The offer's stated time had already run out when it was made.
    OfferTimeAlreadyOut,
    /// An offer creates an order; it is no input of an existing one.
    OrderAlreadyOffered,
    /// An expiry was reported for an offer whose time has not run out, or
    /// that states none.
    OfferStillStands,
    /// A lapse was reported for a holder that still holds the subject.
    HolderStillHolds,
    /// A hand-over was reported for a successor order that the holder did
    /// not offer.
    SuccessorNotOfferedByHolder,
    /// An order has a party of this graph: the other side of an exchange
    /// offered to the other side of an exchange.
    NoPartyOfThisGraph,
    /// A host's sever is asked by the host, bound to no party, for its
    /// withdrawal of an exchange: this one was asked without the host's
    /// origin, with a party bound, or for another cause.
    NotTheHostsWithdrawal,
}

/// What an order offers as its subject, as the stored order says: the
/// machine holds no item, and the shell reports the subject's shape.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkOrderOfferedSubject {
    /// An item the offer proposes: accepting creates it in the acceptor's
    /// graph and gives the acceptor its claim (an assignment).
    #[default]
    Proposed,
    /// An existing item the offerer holds: accepting moves it to the
    /// acceptor (a transfer).
    Existing,
}

/// The outcome a holder's closure states for the subject item.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkOrderCloseKind {
    /// The work is done.
    #[default]
    Completed,
    /// The work failed.
    Failed,
    /// The work was cancelled.
    Cancelled,
}

/// Whether the order service's own checks of what an input does to the
/// subject item hold: the item's own preconditions, which the machine does
/// not decide (see the scope discipline), asked for at the point where they
/// run. The shell runs them when the machine asks, answers the item's own
/// refusal itself where one fails and asks the machine no further: the
/// machine never sees a failed precondition as a value.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkOrderItemPreconditions {
    /// The shell has not run them.
    #[default]
    NotAsked,
    /// They hold.
    Hold,
}

/// What the shell must read next before the machine can decide.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkOrderFactsNeeded {
    /// The offerer's own standing with the host, at its offer.
    #[default]
    OffererStanding,
    /// The host's two answers about a new offer's acceptor (for a mob
    /// member its seat and its apply, both; for an exchange its
    /// declaration).
    AcceptorAnswers,
    /// The acceptor's own standing with the host, at its accept or its
    /// closure.
    AcceptorStanding,
    /// A counterpart offerer's standing with the host, at the accept of its
    /// order.
    OffererStandingAtAccept,
    /// The subject item: its status, its claim and the claim's lease.
    SubjectHold,
    /// Whether the seat the order pinned for its holder has ended.
    HolderSeatEnd,
    /// The standing of the party that asks for an order to be severed.
    AskerStanding,
    /// The order service's own checks of the subject item: for an offer the
    /// offerer's own checks (the item it transfers, its offered slot, the
    /// parent it holds, the order it replaces), for an accept and a closure
    /// what the move does to the item through the item's own machine.
    ItemPreconditions,
}

/// Why an order was severed. A sever is the host's act on one half of an
/// order and records no decision of a party; the machine names the cause
/// of each sever it admits, and no caller states one.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkOrderSeverCauseKind {
    /// The host withdrew the exchange that carried the order between two
    /// mobs.
    #[default]
    ExchangeWithdrawn,
    /// The seat of the order's holder ended before the order was closed.
    PartySeatEnded,
    /// The other side answered, verifiably, that it has closed the exchange
    /// for the protocol this half was offered under. No input of the
    /// machine admits it yet.
    ExchangeProtocolClosed,
}

machine! {
    machine WorkOrderLifecycleMachine {
        version: 1,
        rust: "self" / "catalog::dsl::work_order_lifecycle",

        state {
            lifecycle_phase: WorkOrderLifecyclePhase,
            // The record's version: 0 while Absent, 1 at the offer, one more
            // at every move. An input of a party states the version it read.
            version: u64,
            // The offer's stated time, when it states one. Never moves.
            offer_expires_at_utc_ms: Option<u64>,
            // The kind of each party, pinned by the offer. Never moves.
            offerer_kind: Enum<WorkOrderPartyKind>,
            acceptor_kind: Enum<WorkOrderPartyKind>,
            // Whether the offerer has asked to take the offer back from the
            // other side of an exchange. Set once, by that request, and
            // never cleared: an order that holds a request is one version
            // further on than one that does not.
            take_back_requested: bool,
        }

        init(Absent) {
            version = 0,
            offer_expires_at_utc_ms = None,
            offerer_kind = WorkOrderPartyKind::Principal,
            acceptor_kind = WorkOrderPartyKind::Principal,
            take_back_requested = false,
        }

        terminal [Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]

        phase WorkOrderLifecyclePhase {
            // No order stands under this id.
            Absent,
            // Offered; the intended acceptor has not decided.
            Offered,
            // Accepted; the acceptor holds the subject until closure.
            Accepted,
            // The intended acceptor declined. Terminal.
            Declined,
            // The offerer withdrew before a decision. Terminal.
            Withdrawn,
            // The offerer replaced it with a newer order. Terminal.
            Superseded,
            // The offer ran out before a decision. Terminal.
            Expired,
            // Closed by the holder, or handed on. Terminal.
            Closed,
            // The holder's hold on the subject ended without closure.
            // Terminal.
            Lapsed,
            // Severed by the host: the holder's seat ended before the order
            // was closed, or the host withdrew the exchange that carried
            // the order (from offered or from accepted). Terminal.
            Severed,
        }

        input WorkOrderLifecycleInput {
            // The bound actor offers. `acceptor_is_offerer` compares the
            // offerer with the acceptor as the request designates it.
            Offer {
                offerer_bound: bool,
                offerer_kind: Enum<WorkOrderPartyKind>,
                acceptor_is_offerer: bool,
                now_utc_ms: u64,
                offer_expires_at_utc_ms: Option<u64>,
                host_answers_installed: bool,
                store_holds_steps: bool,
                offerer_standing: Enum<WorkOrderStandingAnswer>,
                acceptor_kind: Enum<WorkOrderPartyKind>,
                acceptor_answer: Enum<WorkOrderAcceptorAnswer>,
                acceptor_apply: Enum<WorkOrderApplyAnswer>,
                // Whether the offerer's own checks hold (see
                // `WorkOrderItemPreconditions`).
                item_preconditions: Enum<WorkOrderItemPreconditions>
            },
            // The intended acceptor accepts. `offered_subject` is what the
            // stored order offers: a proposed item or an existing one, and
            // `subject_revision` the item revision the order pinned for an
            // existing one (it means nothing for a proposed item).
            Accept {
                actor: Enum<WorkOrderActorRelation>,
                expected_version: u64,
                now_utc_ms: u64,
                host_answers_installed: bool,
                store_holds_steps: bool,
                acceptor_standing: Enum<WorkOrderStandingAnswer>,
                offerer_standing: Enum<WorkOrderStandingAnswer>,
                offered_subject: Enum<WorkOrderOfferedSubject>,
                subject_revision: u64,
                item_preconditions: Enum<WorkOrderItemPreconditions>
            },
            // The intended acceptor declines.
            Decline {
                actor: Enum<WorkOrderActorRelation>,
                expected_version: u64,
                now_utc_ms: u64
            },
            // The offerer withdraws before a decision.
            Withdraw {
                actor: Enum<WorkOrderActorRelation>,
                expected_version: u64,
                now_utc_ms: u64
            },
            // The offerer replaces a still-offered order with a newer one.
            // It names the order it replaces, not a version.
            Supersede { actor: Enum<WorkOrderActorRelation> },
            // The holder closes, stating the outcome. `subject_revision` is
            // the item's revision as read with the subject.
            Close {
                actor: Enum<WorkOrderActorRelation>,
                expected_version: u64,
                now_utc_ms: u64,
                subject_item: Enum<WorkOrderSubjectItem>,
                subject_claim: Enum<WorkOrderSubjectClaim>,
                claim_lease_expires_at_utc_ms: Option<u64>,
                host_answers_installed: bool,
                store_holds_steps: bool,
                holder_standing: Enum<WorkOrderStandingAnswer>,
                outcome: Enum<WorkOrderCloseKind>,
                subject_revision: u64,
                item_preconditions: Enum<WorkOrderItemPreconditions>
            },
            // A successor order on the same item was accepted. No party's
            // act. `successor_offered_by_holder` compares the successor's
            // offerer with this order's holder.
            HandOver { successor_offered_by_holder: bool },
            // A commit reports that the offer ran out. No party's act.
            Expire { now_utc_ms: u64 },
            // A commit reports that the holder holds the subject no longer.
            // No party's act.
            Lapse {
                now_utc_ms: u64,
                subject_item: Enum<WorkOrderSubjectItem>,
                subject_claim: Enum<WorkOrderSubjectClaim>,
                claim_lease_expires_at_utc_ms: Option<u64>
            },
            // The offerer, or an operator of the host, ends an accepted order
            // whose holder is gone. `operator_mark` is the host's mark on
            // the binding and `actor_kind` the kind of the bound actor; the
            // machine decides whether the mark counts (only for a principal
            // that is no party of the order).
            Sever {
                actor: Enum<WorkOrderActorRelation>,
                actor_kind: Enum<WorkOrderPartyKind>,
                operator_mark: bool,
                expected_version: u64,
                now_utc_ms: u64,
                subject_item: Enum<WorkOrderSubjectItem>,
                subject_claim: Enum<WorkOrderSubjectClaim>,
                claim_lease_expires_at_utc_ms: Option<u64>,
                host_answers_installed: bool,
                store_holds_steps: bool,
                holder_seat_end: Enum<WorkOrderSeatEndAnswer>,
                asker_standing: Enum<WorkOrderStandingAnswer>,
                // The item's revision as read with the subject.
                subject_revision: u64
            },
            // A read asks how the order stands now. It moves nothing.
            ClassifyStanding {
                now_utc_ms: u64,
                subject_item: Enum<WorkOrderSubjectItem>,
                subject_claim: Enum<WorkOrderSubjectClaim>,
                claim_lease_expires_at_utc_ms: Option<u64>
            },
            // The host's own sever of one half of an order, for its
            // withdrawal of the exchange that carries the order (this
            // host's, or the other host's carried through that exchange).
            // No party makes it and it names no version: a host act is not
            // made against a version a party read. The shell states raw
            // facts: whether the service was reached with the host's origin
            // bound, how the bound actor relates to the order (the host's
            // sever binds none), whether the stored order is a half carried
            // by the exchange the origin names (exchange ids compared
            // whole), and the cause the sever's source gives.
            SeverByHost {
                host_origin_bound: bool,
                actor: Enum<WorkOrderActorRelation>,
                of_the_exchange: bool,
                cause: Enum<WorkOrderSeverCauseKind>
            },
        }

        effect WorkOrderLifecycleEffect {
            // The order moved: the phase it is in now, the step the move
            // took and the version it stands at.
            OrderMoved {
                to: WorkOrderLifecyclePhase,
                step: Enum<WorkOrderStepKind>,
                version: u64
            },
            // The move is a lapse, for this cause.
            LapseObserved { cause: Enum<WorkOrderLapseKind> },
            // The input is refused with this code.
            InputRefused { reason: Enum<WorkOrderLifecycleRefusal> },
            // The input is no input of an order's lifecycle.
            InputInvalid { reason: Enum<WorkOrderLifecycleInvalid> },
            // Nothing is decided yet: read this, and ask again.
            FactsRequired { facts: Enum<WorkOrderFactsNeeded> },
            // How the order stands now.
            StandingClassified { standing: Enum<WorkOrderStandingKind> },
            // What the move does to the subject item of this graph. The
            // order's commit applies each through the item's own machine,
            // at the item revision the effect names: the item applies an
            // input only at the revision it states, and two acts of one
            // commit follow each other by one revision.
            // Create the item the offer proposed (a new item starts at
            // revision 1).
            CreateSubjectItem,
            // Claim the item for the acceptor, at this instant, under the
            // order's holder lease.
            ClaimSubjectItem { expected_revision: u64, at_utc_ms: u64 },
            // Release the item's claim: the offerer's at an accepted
            // transfer, the gone holder's at a sever.
            ReleaseSubjectItem { expected_revision: u64 },
            // Close the item with the outcome the holder's closure states.
            CloseSubjectItemCompleted { expected_revision: u64, at_utc_ms: u64 },
            CloseSubjectItemFailed { expected_revision: u64, at_utc_ms: u64 },
            CloseSubjectItemCancelled { expected_revision: u64, at_utc_ms: u64 },
            // Stop every attention binding of the item that still runs: its
            // attention goes with the holder that gave the item up.
            StopSubjectAttention { at_utc_ms: u64 },
            // The move is a sever, for this cause.
            SeverObserved { cause: Enum<WorkOrderSeverCauseKind> },
        }

        // An offer has run out at its stated instant, not before it.
        helper offer_ran_out(expires_at_utc_ms: Option<u64>, now_utc_ms: u64) -> bool {
            expires_at_utc_ms != None && expires_at_utc_ms.get("value") <= now_utc_ms
        }

        // The negation of `offer_ran_out`, written out: an offer that states
        // no time stands, and one that states a time stands before it.
        helper offer_stands(expires_at_utc_ms: Option<u64>, now_utc_ms: u64) -> bool {
            expires_at_utc_ms == None || now_utc_ms < expires_at_utc_ms.get("value")
        }

        // The holder holds the subject: the item is in progress under the
        // holder's claim, whose lease, if it has one, has not run out.
        helper holder_holds(
            subject_item: WorkOrderSubjectItem,
            subject_claim: WorkOrderSubjectClaim,
            claim_lease_expires_at_utc_ms: Option<u64>,
            now_utc_ms: u64
        ) -> bool {
            subject_item == WorkOrderSubjectItem::InProgress
                && subject_claim == WorkOrderSubjectClaim::Holder
                && (
                    claim_lease_expires_at_utc_ms == None
                    || now_utc_ms < claim_lease_expires_at_utc_ms.get("value")
                )
        }

        // The negation of `holder_holds`, written out: the item is not in
        // progress, or its claim is not the holder's, or the claim's lease
        // has run out (at its instant, not before it).
        helper holder_lost_hold(
            subject_item: WorkOrderSubjectItem,
            subject_claim: WorkOrderSubjectClaim,
            claim_lease_expires_at_utc_ms: Option<u64>,
            now_utc_ms: u64
        ) -> bool {
            subject_item != WorkOrderSubjectItem::InProgress
                || subject_claim != WorkOrderSubjectClaim::Holder
                || (
                    claim_lease_expires_at_utc_ms != None
                    && claim_lease_expires_at_utc_ms.get("value") <= now_utc_ms
                )
        }

        // A transfer keeps its item in this graph: an order that offers an
        // existing item has no party on the other side of an exchange.
        helper transfer_across_an_exchange(
            offered_subject: WorkOrderOfferedSubject,
            offerer_kind: WorkOrderPartyKind,
            acceptor_kind: WorkOrderPartyKind
        ) -> bool {
            offered_subject == WorkOrderOfferedSubject::Existing
                && (
                    offerer_kind == WorkOrderPartyKind::Counterpart
                    || acceptor_kind == WorkOrderPartyKind::Counterpart
                )
        }

        // The negation of `transfer_across_an_exchange`, written out.
        helper custody_stays_here(
            offered_subject: WorkOrderOfferedSubject,
            offerer_kind: WorkOrderPartyKind,
            acceptor_kind: WorkOrderPartyKind
        ) -> bool {
            offered_subject != WorkOrderOfferedSubject::Existing
                || (
                    offerer_kind != WorkOrderPartyKind::Counterpart
                    && acceptor_kind != WorkOrderPartyKind::Counterpart
                )
        }

        // The host's mark counts only on a bound principal of the host that
        // is NO party of the order: it makes nobody into the offerer's
        // stand-in, and it does not move a party to the other side.
        helper is_operator(
            actor: WorkOrderActorRelation,
            operator_mark: bool,
            actor_kind: WorkOrderPartyKind
        ) -> bool {
            actor == WorkOrderActorRelation::Neither
                && operator_mark
                && actor_kind == WorkOrderPartyKind::Principal
        }

        // The negation of `is_operator`, written out.
        helper is_no_operator(
            actor: WorkOrderActorRelation,
            operator_mark: bool,
            actor_kind: WorkOrderPartyKind
        ) -> bool {
            actor != WorkOrderActorRelation::Neither
                || operator_mark == false
                || actor_kind != WorkOrderPartyKind::Principal
        }

        // No order: no version, no stated time.
        invariant absent_holds_nothing {
            self.lifecycle_phase != Phase::Absent
                || (self.version == 0 && self.offer_expires_at_utc_ms == None)
        }

        // The offer is the first version; a request to take it back is one
        // keyed step of its own and takes the second, and the order stays
        // offered.
        invariant offered_is_the_first_version {
            self.lifecycle_phase != Phase::Offered
                || (self.take_back_requested == false && self.version == 1)
                || (self.take_back_requested && self.version == 2)
        }

        // One decision ends the offered state, and takes the next version:
        // the second, or the third where a request to take the offer back
        // was made first.
        invariant decided_is_the_second_version {
            (
                self.lifecycle_phase != Phase::Accepted
                && self.lifecycle_phase != Phase::Declined
                && self.lifecycle_phase != Phase::Withdrawn
                && self.lifecycle_phase != Phase::Superseded
                && self.lifecycle_phase != Phase::Expired
            )
            || (self.take_back_requested == false && self.version == 2)
            || (self.take_back_requested && self.version == 3)
        }

        // One closure ends the accepted state, and takes the third version.
        // (A sever ends an accepted order so too, and the host's sever can
        // also end an offered one: see the invariants on a severed order.)
        invariant ended_after_acceptance_is_the_third_version {
            (
                self.lifecycle_phase != Phase::Closed
                && self.lifecycle_phase != Phase::Lapsed
            )
            || (self.take_back_requested == false && self.version == 3)
            || (self.take_back_requested && self.version == 4)
        }

        // Only an offer that states a time runs out.
        invariant expired_offer_stated_a_time {
            self.lifecycle_phase != Phase::Expired || self.offer_expires_at_utc_ms != None
        }

        // An offer to the other side of an exchange is decided there: it is
        // never withdrawn, replaced or expired on this side. It is
        // withdrawn only where the offerer asked to take it back and the
        // other side honoured that by its own input.
        invariant counterpart_offer_ends_only_by_its_decision {
            (
                self.lifecycle_phase != Phase::Withdrawn
                && self.lifecycle_phase != Phase::Superseded
                && self.lifecycle_phase != Phase::Expired
            )
            || self.acceptor_kind != WorkOrderPartyKind::Counterpart
            || (self.lifecycle_phase == Phase::Withdrawn && self.take_back_requested)
        }

        // A take-back is asked only of the other side of an exchange, and
        // only of an order that stands.
        invariant take_back_is_asked_of_the_other_side {
            self.take_back_requested == false
                || (
                    self.lifecycle_phase != Phase::Absent
                    && self.acceptor_kind == WorkOrderPartyKind::Counterpart
                )
        }

        // Only a holder of this graph lapses here.
        invariant lapsed_holder_is_of_this_graph {
            self.lifecycle_phase != Phase::Lapsed
                || self.acceptor_kind != WorkOrderPartyKind::Counterpart
        }

        // A sever is of a holder whose seat ended (a member), or the host's
        // of a half of a pair (a party on the other side of an exchange).
        invariant severed_holder_had_a_seat_or_the_order_is_a_half {
            self.lifecycle_phase != Phase::Severed
                || self.acceptor_kind == WorkOrderPartyKind::Member
                || self.offerer_kind == WorkOrderPartyKind::Counterpart
                || self.acceptor_kind == WorkOrderPartyKind::Counterpart
        }

        // A sever ends an accepted order at the third version, or an
        // offered one at the second.
        invariant severed_is_the_second_or_third_version {
            self.lifecycle_phase != Phase::Severed
                || (self.take_back_requested == false && self.version == 2)
                || (self.take_back_requested == false && self.version == 3)
                || (self.take_back_requested && self.version == 3)
                || (self.take_back_requested && self.version == 4)
        }

        // Only the host's sever ends an offered order, and only a half of
        // a pair.
        invariant severed_before_acceptance_is_a_half_of_a_pair {
            self.lifecycle_phase != Phase::Severed
                || (self.take_back_requested == false && self.version != 2)
                || (self.take_back_requested && self.version != 3)
                || self.offerer_kind == WorkOrderPartyKind::Counterpart
                || self.acceptor_kind == WorkOrderPartyKind::Counterpart
        }

        // An order has a party of this graph: never the other side of an
        // exchange on both sides.
        invariant an_order_has_a_party_of_this_graph {
            self.lifecycle_phase == Phase::Absent
                || self.offerer_kind != WorkOrderPartyKind::Counterpart
                || self.acceptor_kind != WorkOrderPartyKind::Counterpart
        }

        // The move and its cause: the service persists them in one commit.
        disposition OrderMoved => local seam OwnerRealizationOnly,
        disposition LapseObserved => local seam OwnerRealizationOnly,
        // Verdicts: the service mirrors them as its typed answer.
        disposition InputRefused => local seam SurfaceResultAlignment,
        disposition InputInvalid => local seam SurfaceResultAlignment,
        disposition FactsRequired => local seam SurfaceResultAlignment,
        disposition StandingClassified => local seam SurfaceResultAlignment,
        // What a move does to the subject item and its attention: routed
        // to their own machines (composition work_order_item_bundle) and
        // realized by the order's one commit.
        disposition CreateSubjectItem => routed [WorkGraphLifecycleMachine] seam NoOwnerRealization,
        disposition ClaimSubjectItem => routed [WorkGraphLifecycleMachine] seam NoOwnerRealization,
        disposition ReleaseSubjectItem => routed [WorkGraphLifecycleMachine] seam NoOwnerRealization,
        disposition CloseSubjectItemCompleted => routed [WorkGraphLifecycleMachine] seam NoOwnerRealization,
        disposition CloseSubjectItemFailed => routed [WorkGraphLifecycleMachine] seam NoOwnerRealization,
        disposition CloseSubjectItemCancelled => routed [WorkGraphLifecycleMachine] seam NoOwnerRealization,
        disposition StopSubjectAttention => routed [WorkAttentionLifecycleMachine] seam NoOwnerRealization,
        // A sever's cause is persisted with the move.
        disposition SeverObserved => local seam OwnerRealizationOnly,

        // ------------------------------------------------------------------
        // Offer
        // The checks run in the service's order: the bound actor, the
        // offer's own time, that one of the two parties is of this graph,
        // the offerer's standing, the two parties, then the acceptor. The
        // offerer's checks answer before anything is asked about the
        // acceptor.
        // ------------------------------------------------------------------

        transition OfferUnbound {
            on input Offer { offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "unbound" { offerer_bound == false }
            update {}
            to Absent
            emit InputRefused { reason: WorkOrderLifecycleRefusal::ActorRequired }
        }

        transition OfferTimeAlreadyOut {
            on input Offer { offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { offerer_bound }
            guard "stated_time_ran_out" { offer_ran_out(offer_expires_at_utc_ms, now_utc_ms) }
            update {}
            to Absent
            emit InputInvalid { reason: WorkOrderLifecycleInvalid::OfferTimeAlreadyOut }
        }

        // (An offer between two parties on the other side of exchanges is
        // no input, decided here in the order of checks: the arm
        // `OfferNoPartyOfThisGraph` is declared with the later arms at the
        // end of the machine.)

        // An offerer that stands on a host answer (a mob member's seat, a
        // counterpart's declaration) needs a host that answers and a store
        // that can hold the answer across the commit.
        transition OfferOffererNoHost {
            on input Offer { offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { offerer_bound }
            guard "stated_time_stands" { offer_stands(offer_expires_at_utc_ms, now_utc_ms) }
            guard "a_party_of_this_graph" {
                offerer_kind != WorkOrderPartyKind::Counterpart
                    || acceptor_kind != WorkOrderPartyKind::Counterpart
            }
            guard "offerer_stands_on_the_host" { offerer_kind != WorkOrderPartyKind::Principal }
            guard "no_host_answers" { host_answers_installed == false }
            update {}
            to Absent
            emit InputRefused { reason: WorkOrderLifecycleRefusal::AuthorityNotLive }
        }

        transition OfferOffererFenceUnsupported {
            on input Offer { offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { offerer_bound }
            guard "stated_time_stands" { offer_stands(offer_expires_at_utc_ms, now_utc_ms) }
            guard "a_party_of_this_graph" {
                offerer_kind != WorkOrderPartyKind::Counterpart
                    || acceptor_kind != WorkOrderPartyKind::Counterpart
            }
            guard "offerer_stands_on_the_host" { offerer_kind != WorkOrderPartyKind::Principal }
            guard "host_answers" { host_answers_installed }
            guard "store_holds_nothing" { store_holds_steps == false }
            update {}
            to Absent
            emit InputRefused { reason: WorkOrderLifecycleRefusal::AuthorityFenceUnsupported }
        }

        transition OfferNeedsOffererStanding {
            on input Offer { offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { offerer_bound }
            guard "stated_time_stands" { offer_stands(offer_expires_at_utc_ms, now_utc_ms) }
            guard "a_party_of_this_graph" {
                offerer_kind != WorkOrderPartyKind::Counterpart
                    || acceptor_kind != WorkOrderPartyKind::Counterpart
            }
            guard "offerer_stands_on_the_host" { offerer_kind != WorkOrderPartyKind::Principal }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "standing_not_asked" { offerer_standing == WorkOrderStandingAnswer::NotAsked }
            update {}
            to Absent
            emit FactsRequired { facts: WorkOrderFactsNeeded::OffererStanding }
        }

        transition OfferOffererNotLive {
            on input Offer { offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { offerer_bound }
            guard "stated_time_stands" { offer_stands(offer_expires_at_utc_ms, now_utc_ms) }
            guard "a_party_of_this_graph" {
                offerer_kind != WorkOrderPartyKind::Counterpart
                    || acceptor_kind != WorkOrderPartyKind::Counterpart
            }
            guard "offerer_stands_on_the_host" { offerer_kind != WorkOrderPartyKind::Principal }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "standing_asked" { offerer_standing != WorkOrderStandingAnswer::NotAsked }
            guard "standing_changed" { offerer_standing != WorkOrderStandingAnswer::Pinned }
            update {}
            to Absent
            emit InputRefused { reason: WorkOrderLifecycleRefusal::AuthorityNotLive }
        }

        transition OfferToItself {
            on input Offer { offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { offerer_bound }
            guard "stated_time_stands" { offer_stands(offer_expires_at_utc_ms, now_utc_ms) }
            guard "a_party_of_this_graph" {
                offerer_kind != WorkOrderPartyKind::Counterpart
                    || acceptor_kind != WorkOrderPartyKind::Counterpart
            }
            guard "offerer_can_be_held" {
                offerer_kind == WorkOrderPartyKind::Principal || host_answers_installed
            }
            guard "offerer_hold_runs" {
                offerer_kind == WorkOrderPartyKind::Principal || store_holds_steps
            }
            guard "offerer_stands" {
                offerer_kind == WorkOrderPartyKind::Principal
                    || offerer_standing == WorkOrderStandingAnswer::Pinned
            }
            guard "one_party" { acceptor_is_offerer }
            update {}
            to Absent
            emit InputInvalid { reason: WorkOrderLifecycleInvalid::OffererIsAcceptor }
        }

        // The offerer's own checks stand before the acceptor is looked at:
        // everything about the offerer is decided, nothing about the
        // acceptor is (its kind included: a missing host or a store that
        // cannot hold, for an acceptor that stands on the host, answer
        // after them). The shell runs the offerer's own checks of the
        // subject item, its offered slot, the parent and the replaced
        // order now, and answers their refusal itself.
        transition OfferNeedsItemPreconditions {
            on input Offer { offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { offerer_bound }
            guard "stated_time_stands" { offer_stands(offer_expires_at_utc_ms, now_utc_ms) }
            guard "a_party_of_this_graph" {
                offerer_kind != WorkOrderPartyKind::Counterpart
                    || acceptor_kind != WorkOrderPartyKind::Counterpart
            }
            guard "offerer_can_be_held" {
                offerer_kind == WorkOrderPartyKind::Principal || host_answers_installed
            }
            guard "offerer_hold_runs" {
                offerer_kind == WorkOrderPartyKind::Principal || store_holds_steps
            }
            guard "offerer_stands" {
                offerer_kind == WorkOrderPartyKind::Principal
                    || offerer_standing == WorkOrderStandingAnswer::Pinned
            }
            guard "two_parties" { acceptor_is_offerer == false }
            guard "own_checks_not_asked" {
                item_preconditions == WorkOrderItemPreconditions::NotAsked
            }
            update {}
            to Absent
            emit FactsRequired { facts: WorkOrderFactsNeeded::ItemPreconditions }
        }

        // An owner that is no mob member is pinned as it is named: no answer
        // of a host is read for it, and nothing is held.
        transition OfferToPrincipal {
            on input Offer { offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { offerer_bound }
            guard "stated_time_stands" { offer_stands(offer_expires_at_utc_ms, now_utc_ms) }
            guard "offerer_can_be_held" {
                offerer_kind == WorkOrderPartyKind::Principal || host_answers_installed
            }
            guard "offerer_hold_runs" {
                offerer_kind == WorkOrderPartyKind::Principal || store_holds_steps
            }
            guard "offerer_stands" {
                offerer_kind == WorkOrderPartyKind::Principal
                    || offerer_standing == WorkOrderStandingAnswer::Pinned
            }
            guard "two_parties" { acceptor_is_offerer == false }
            guard "acceptor_is_no_member" { acceptor_kind == WorkOrderPartyKind::Principal }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {
                self.version = 1;
                self.offer_expires_at_utc_ms = offer_expires_at_utc_ms;
                self.offerer_kind = offerer_kind;
                self.acceptor_kind = acceptor_kind;
            }
            to Offered
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Offered,
                step: WorkOrderStepKind::Offer,
                version: self.version
            }
        }

        // Without host answers nothing stands behind a mob member or an
        // exchange.
        transition OfferAcceptorNoHost {
            on input Offer { offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { offerer_bound }
            guard "stated_time_stands" { offer_stands(offer_expires_at_utc_ms, now_utc_ms) }
            guard "offerer_is_no_member" { offerer_kind == WorkOrderPartyKind::Principal }
            guard "two_parties" { acceptor_is_offerer == false }
            guard "acceptor_stands_on_the_host" { acceptor_kind != WorkOrderPartyKind::Principal }
            guard "no_host_answers" { host_answers_installed == false }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {}
            to Absent
            emit InputRefused { reason: WorkOrderLifecycleRefusal::AuthorityNotLive }
        }

        // A store that cannot run a hold refuses before the host is asked
        // anything about the acceptor.
        transition OfferAcceptorFenceUnsupported {
            on input Offer { offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { offerer_bound }
            guard "stated_time_stands" { offer_stands(offer_expires_at_utc_ms, now_utc_ms) }
            guard "offerer_is_no_member" { offerer_kind == WorkOrderPartyKind::Principal }
            guard "two_parties" { acceptor_is_offerer == false }
            guard "acceptor_stands_on_the_host" { acceptor_kind != WorkOrderPartyKind::Principal }
            guard "host_answers" { host_answers_installed }
            guard "store_holds_nothing" { store_holds_steps == false }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {}
            to Absent
            emit InputRefused { reason: WorkOrderLifecycleRefusal::AuthorityFenceUnsupported }
        }

        // Both answers about a mob member are asked together, neither in
        // place of the other; an exchange has one.
        transition OfferNeedsMemberAnswers {
            on input Offer { offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { offerer_bound }
            guard "stated_time_stands" { offer_stands(offer_expires_at_utc_ms, now_utc_ms) }
            guard "offerer_stands" {
                offerer_kind == WorkOrderPartyKind::Principal
                    || offerer_standing == WorkOrderStandingAnswer::Pinned
            }
            guard "two_parties" { acceptor_is_offerer == false }
            guard "acceptor_is_a_member" { acceptor_kind == WorkOrderPartyKind::Member }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "an_answer_not_asked" {
                acceptor_answer == WorkOrderAcceptorAnswer::NotAsked
                    || acceptor_apply == WorkOrderApplyAnswer::NotAsked
            }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {}
            to Absent
            emit FactsRequired { facts: WorkOrderFactsNeeded::AcceptorAnswers }
        }

        transition OfferNeedsExchangeAnswer {
            on input Offer { offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { offerer_bound }
            guard "stated_time_stands" { offer_stands(offer_expires_at_utc_ms, now_utc_ms) }
            guard "offerer_stands" {
                offerer_kind == WorkOrderPartyKind::Principal
                    || offerer_standing == WorkOrderStandingAnswer::Pinned
            }
            guard "two_parties" { acceptor_is_offerer == false }
            guard "acceptor_is_a_counterpart" { acceptor_kind == WorkOrderPartyKind::Counterpart }
            guard "offerer_is_of_this_graph" { offerer_kind != WorkOrderPartyKind::Counterpart }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "answer_not_asked" { acceptor_answer == WorkOrderAcceptorAnswer::NotAsked }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {}
            to Absent
            emit FactsRequired { facts: WorkOrderFactsNeeded::AcceptorAnswers }
        }

        // Whatever is wrong on a member's side is the one refusal: no seat,
        // no apply of this load, an apply to another seat, or a member no
        // declaration names offered to by the other side of an exchange.
        transition OfferMemberNotSeated {
            on input Offer { offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { offerer_bound }
            guard "stated_time_stands" { offer_stands(offer_expires_at_utc_ms, now_utc_ms) }
            guard "offerer_stands" {
                offerer_kind == WorkOrderPartyKind::Principal
                    || offerer_standing == WorkOrderStandingAnswer::Pinned
            }
            guard "two_parties" { acceptor_is_offerer == false }
            guard "acceptor_is_a_member" { acceptor_kind == WorkOrderPartyKind::Member }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "no_seat_stands" { acceptor_answer == WorkOrderAcceptorAnswer::Absent }
            guard "apply_asked" { acceptor_apply != WorkOrderApplyAnswer::NotAsked }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {}
            to Absent
            emit InputRefused { reason: WorkOrderLifecycleRefusal::AuthorityNotLive }
        }

        transition OfferMemberNotApplied {
            on input Offer { offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { offerer_bound }
            guard "stated_time_stands" { offer_stands(offer_expires_at_utc_ms, now_utc_ms) }
            guard "offerer_stands" {
                offerer_kind == WorkOrderPartyKind::Principal
                    || offerer_standing == WorkOrderStandingAnswer::Pinned
            }
            guard "two_parties" { acceptor_is_offerer == false }
            guard "acceptor_is_a_member" { acceptor_kind == WorkOrderPartyKind::Member }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "a_seat_stands" { acceptor_answer == WorkOrderAcceptorAnswer::Present }
            guard "no_apply_of_this_load" { acceptor_apply == WorkOrderApplyAnswer::NotApplied }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {}
            to Absent
            emit InputRefused { reason: WorkOrderLifecycleRefusal::AuthorityNotLive }
        }

        transition OfferMemberAppliedElsewhere {
            on input Offer { offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { offerer_bound }
            guard "stated_time_stands" { offer_stands(offer_expires_at_utc_ms, now_utc_ms) }
            guard "offerer_stands" {
                offerer_kind == WorkOrderPartyKind::Principal
                    || offerer_standing == WorkOrderStandingAnswer::Pinned
            }
            guard "two_parties" { acceptor_is_offerer == false }
            guard "acceptor_is_a_member" { acceptor_kind == WorkOrderPartyKind::Member }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "a_seat_stands" { acceptor_answer == WorkOrderAcceptorAnswer::Present }
            guard "applied_to_another_seat" {
                acceptor_apply == WorkOrderApplyAnswer::AppliedToAnotherSeat
            }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {}
            to Absent
            emit InputRefused { reason: WorkOrderLifecycleRefusal::AuthorityNotLive }
        }

        transition OfferMemberUndeclaredFromExchange {
            on input Offer { offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { offerer_bound }
            guard "stated_time_stands" { offer_stands(offer_expires_at_utc_ms, now_utc_ms) }
            guard "offerer_is_a_counterpart" { offerer_kind == WorkOrderPartyKind::Counterpart }
            guard "offerer_stands" { offerer_standing == WorkOrderStandingAnswer::Pinned }
            guard "two_parties" { acceptor_is_offerer == false }
            guard "acceptor_is_a_member" { acceptor_kind == WorkOrderPartyKind::Member }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "a_seat_stands" { acceptor_answer == WorkOrderAcceptorAnswer::Present }
            guard "no_declaration_names_it" {
                acceptor_apply == WorkOrderApplyAnswer::NotDeclared
            }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {}
            to Absent
            emit InputRefused { reason: WorkOrderLifecycleRefusal::AuthorityNotLive }
        }

        // A member a declaration names needs the operator's apply on exactly
        // the seat the host answered, in this load.
        transition OfferToAppliedMember {
            on input Offer { offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { offerer_bound }
            guard "stated_time_stands" { offer_stands(offer_expires_at_utc_ms, now_utc_ms) }
            guard "offerer_stands" {
                offerer_kind == WorkOrderPartyKind::Principal
                    || offerer_standing == WorkOrderStandingAnswer::Pinned
            }
            guard "two_parties" { acceptor_is_offerer == false }
            guard "acceptor_is_a_member" { acceptor_kind == WorkOrderPartyKind::Member }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "a_seat_stands" { acceptor_answer == WorkOrderAcceptorAnswer::Present }
            guard "applied_to_that_seat" {
                acceptor_apply == WorkOrderApplyAnswer::AppliedToAnsweredSeat
            }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {
                self.version = 1;
                self.offer_expires_at_utc_ms = offer_expires_at_utc_ms;
                self.offerer_kind = offerer_kind;
                self.acceptor_kind = acceptor_kind;
            }
            to Offered
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Offered,
                step: WorkOrderStepKind::Offer,
                version: self.version
            }
        }

        // A member no declaration names is admitted for an offerer of this
        // graph, and for no offer of an exchange.
        transition OfferToUndeclaredMember {
            on input Offer { offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { offerer_bound }
            guard "stated_time_stands" { offer_stands(offer_expires_at_utc_ms, now_utc_ms) }
            guard "offerer_is_of_this_graph" { offerer_kind != WorkOrderPartyKind::Counterpart }
            guard "offerer_stands" {
                offerer_kind == WorkOrderPartyKind::Principal
                    || offerer_standing == WorkOrderStandingAnswer::Pinned
            }
            guard "two_parties" { acceptor_is_offerer == false }
            guard "acceptor_is_a_member" { acceptor_kind == WorkOrderPartyKind::Member }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "a_seat_stands" { acceptor_answer == WorkOrderAcceptorAnswer::Present }
            guard "no_declaration_names_it" {
                acceptor_apply == WorkOrderApplyAnswer::NotDeclared
            }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {
                self.version = 1;
                self.offer_expires_at_utc_ms = offer_expires_at_utc_ms;
                self.offerer_kind = offerer_kind;
                self.acceptor_kind = acceptor_kind;
            }
            to Offered
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Offered,
                step: WorkOrderStepKind::Offer,
                version: self.version
            }
        }

        transition OfferExchangeNotDeclared {
            on input Offer { offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { offerer_bound }
            guard "stated_time_stands" { offer_stands(offer_expires_at_utc_ms, now_utc_ms) }
            guard "offerer_stands" {
                offerer_kind == WorkOrderPartyKind::Principal
                    || offerer_standing == WorkOrderStandingAnswer::Pinned
            }
            guard "two_parties" { acceptor_is_offerer == false }
            guard "acceptor_is_a_counterpart" { acceptor_kind == WorkOrderPartyKind::Counterpart }
            guard "offerer_is_of_this_graph" { offerer_kind != WorkOrderPartyKind::Counterpart }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "no_declaration_stands" { acceptor_answer == WorkOrderAcceptorAnswer::Absent }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {}
            to Absent
            emit InputRefused { reason: WorkOrderLifecycleRefusal::AuthorityNotLive }
        }

        transition OfferToCounterpart {
            on input Offer { offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { offerer_bound }
            guard "stated_time_stands" { offer_stands(offer_expires_at_utc_ms, now_utc_ms) }
            guard "offerer_stands" {
                offerer_kind == WorkOrderPartyKind::Principal
                    || offerer_standing == WorkOrderStandingAnswer::Pinned
            }
            guard "two_parties" { acceptor_is_offerer == false }
            guard "acceptor_is_a_counterpart" { acceptor_kind == WorkOrderPartyKind::Counterpart }
            guard "offerer_is_of_this_graph" { offerer_kind != WorkOrderPartyKind::Counterpart }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "a_declaration_stands" { acceptor_answer == WorkOrderAcceptorAnswer::Present }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {
                self.version = 1;
                self.offer_expires_at_utc_ms = offer_expires_at_utc_ms;
                self.offerer_kind = offerer_kind;
                self.acceptor_kind = acceptor_kind;
            }
            to Offered
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Offered,
                step: WorkOrderStepKind::Offer,
                version: self.version
            }
        }

        // An offer creates an order: it is no input of an existing one.
        transition OfferOnExistingOrder {
            per_phase [Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Offer { offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions }
            update {}
            to Offered
            emit InputInvalid { reason: WorkOrderLifecycleInvalid::OrderAlreadyOffered }
        }

        // ------------------------------------------------------------------
        // Accept
        // The intended acceptor decides an offer. The checks run in the
        // service's order: the party, the version, the state, the offer's
        // time, then what the accept stands on with the host: the
        // acceptor's own standing, and for the receiving half of an exchange
        // the offerer's declaration. The apply is not asked again.
        // ------------------------------------------------------------------

        transition AcceptUnbound {
            per_phase [Absent, Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Accept { actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions }
            guard "unbound" { actor == WorkOrderActorRelation::Unbound }
            update {}
            to Absent
            emit InputRefused { reason: WorkOrderLifecycleRefusal::ActorRequired }
        }

        transition AcceptNoOrder {
            on input Accept { actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { actor != WorkOrderActorRelation::Unbound }
            update {}
            to Absent
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderNotFound }
        }

        // An actor that is no party of the order learns nothing of it.
        transition AcceptNoParty {
            per_phase [Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Accept { actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions }
            guard "no_party" { actor == WorkOrderActorRelation::Neither }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderNotFound }
        }

        transition AcceptNotAcceptor {
            per_phase [Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Accept { actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions }
            guard "offerer" { actor == WorkOrderActorRelation::Offerer }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::NotIntendedAcceptor }
        }

        transition AcceptStale {
            per_phase [Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Accept { actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "another_version" { expected_version != self.version }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::StaleOrderVersion }
        }

        transition AcceptWrongState {
            per_phase [Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Accept { actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            update {}
            to Accepted
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderStateMismatch }
        }

        // The accept meets an offer that ran out: the expiry is recorded, as
        // an act of no party, and the accept is refused. An offer to the
        // other side of an exchange is decided there, which owns its expiry.
        transition AcceptOfferExpired {
            on input Accept { actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "decided_here" { self.acceptor_kind != WorkOrderPartyKind::Counterpart }
            guard "offer_ran_out" { offer_ran_out(self.offer_expires_at_utc_ms, now_utc_ms) }
            update {
                self.version += 1;
            }
            to Expired
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Expired,
                step: WorkOrderStepKind::Decision,
                version: self.version
            }
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OfferExpired }
        }

        // A transfer keeps its item in this graph: it is not accepted
        // with a party on the other side of an exchange. The refusal reads
        // the order alone, after the offer's time and before any answer of
        // the host. (No such order is stored through the service: an
        // offer's shape refuses a transfer to a counterpart, and the item's
        // own rule an offerer that holds nothing here.)
        transition AcceptTransferAcrossExchange {
            on input Accept { actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "offer_stands" {
                self.acceptor_kind == WorkOrderPartyKind::Counterpart
                    || offer_stands(self.offer_expires_at_utc_ms, now_utc_ms)
            }
            guard "across_an_exchange" {
                transfer_across_an_exchange(offered_subject, self.offerer_kind, self.acceptor_kind)
            }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::CustodyStaysLocal }
        }

        // The item's own preconditions of the accept stand before the host
        // is looked at: the party, the version, the state, the offer's time
        // and the item's custody are decided, no standing is. The shell
        // works out what the accept does to the item now (for an acceptor
        // on the other side of an exchange nothing of this graph, and they
        // hold with no read), and answers the item's own refusal itself.
        transition AcceptNeedsItemPreconditions {
            on input Accept { actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "version_read" { expected_version == self.version }
            guard "offer_stands" {
                self.acceptor_kind == WorkOrderPartyKind::Counterpart
                    || offer_stands(self.offer_expires_at_utc_ms, now_utc_ms)
            }
            guard "custody_stays_here" {
                custody_stays_here(offered_subject, self.offerer_kind, self.acceptor_kind)
            }
            guard "own_checks_not_asked" {
                item_preconditions == WorkOrderItemPreconditions::NotAsked
            }
            update {}
            to Offered
            emit FactsRequired { facts: WorkOrderFactsNeeded::ItemPreconditions }
        }

        transition AcceptNoHost {
            on input Accept { actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "offer_stands" {
                self.acceptor_kind == WorkOrderPartyKind::Counterpart
                    || offer_stands(self.offer_expires_at_utc_ms, now_utc_ms)
            }
            guard "custody_stays_here" {
                custody_stays_here(offered_subject, self.offerer_kind, self.acceptor_kind)
            }
            guard "stands_on_the_host" {
                self.acceptor_kind != WorkOrderPartyKind::Principal
                    || self.offerer_kind == WorkOrderPartyKind::Counterpart
            }
            guard "no_host_answers" { host_answers_installed == false }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::AuthorityNotLive }
        }

        transition AcceptFenceUnsupported {
            on input Accept { actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "offer_stands" {
                self.acceptor_kind == WorkOrderPartyKind::Counterpart
                    || offer_stands(self.offer_expires_at_utc_ms, now_utc_ms)
            }
            guard "custody_stays_here" {
                custody_stays_here(offered_subject, self.offerer_kind, self.acceptor_kind)
            }
            guard "stands_on_the_host" {
                self.acceptor_kind != WorkOrderPartyKind::Principal
                    || self.offerer_kind == WorkOrderPartyKind::Counterpart
            }
            guard "host_answers" { host_answers_installed }
            guard "store_holds_nothing" { store_holds_steps == false }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::AuthorityFenceUnsupported }
        }

        transition AcceptNeedsAcceptorStanding {
            on input Accept { actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "offer_stands" {
                self.acceptor_kind == WorkOrderPartyKind::Counterpart
                    || offer_stands(self.offer_expires_at_utc_ms, now_utc_ms)
            }
            guard "custody_stays_here" {
                custody_stays_here(offered_subject, self.offerer_kind, self.acceptor_kind)
            }
            guard "acceptor_stands_on_the_host" {
                self.acceptor_kind != WorkOrderPartyKind::Principal
            }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "standing_not_asked" { acceptor_standing == WorkOrderStandingAnswer::NotAsked }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {}
            to Offered
            emit FactsRequired { facts: WorkOrderFactsNeeded::AcceptorStanding }
        }

        transition AcceptAcceptorNotLive {
            on input Accept { actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "offer_stands" {
                self.acceptor_kind == WorkOrderPartyKind::Counterpart
                    || offer_stands(self.offer_expires_at_utc_ms, now_utc_ms)
            }
            guard "custody_stays_here" {
                custody_stays_here(offered_subject, self.offerer_kind, self.acceptor_kind)
            }
            guard "acceptor_stands_on_the_host" {
                self.acceptor_kind != WorkOrderPartyKind::Principal
            }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "standing_asked" { acceptor_standing != WorkOrderStandingAnswer::NotAsked }
            guard "standing_changed" { acceptor_standing != WorkOrderStandingAnswer::Pinned }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::AuthorityNotLive }
        }

        transition AcceptNeedsOffererStanding {
            on input Accept { actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "offer_stands" {
                self.acceptor_kind == WorkOrderPartyKind::Counterpart
                    || offer_stands(self.offer_expires_at_utc_ms, now_utc_ms)
            }
            guard "custody_stays_here" {
                custody_stays_here(offered_subject, self.offerer_kind, self.acceptor_kind)
            }
            guard "acceptor_stands" {
                self.acceptor_kind == WorkOrderPartyKind::Principal
                    || acceptor_standing == WorkOrderStandingAnswer::Pinned
            }
            guard "offered_through_an_exchange" {
                self.offerer_kind == WorkOrderPartyKind::Counterpart
            }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "standing_not_asked" { offerer_standing == WorkOrderStandingAnswer::NotAsked }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {}
            to Offered
            emit FactsRequired { facts: WorkOrderFactsNeeded::OffererStandingAtAccept }
        }

        transition AcceptOffererNotLive {
            on input Accept { actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "offer_stands" {
                self.acceptor_kind == WorkOrderPartyKind::Counterpart
                    || offer_stands(self.offer_expires_at_utc_ms, now_utc_ms)
            }
            guard "custody_stays_here" {
                custody_stays_here(offered_subject, self.offerer_kind, self.acceptor_kind)
            }
            guard "acceptor_stands" {
                self.acceptor_kind == WorkOrderPartyKind::Principal
                    || acceptor_standing == WorkOrderStandingAnswer::Pinned
            }
            guard "offered_through_an_exchange" {
                self.offerer_kind == WorkOrderPartyKind::Counterpart
            }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "standing_asked" { offerer_standing != WorkOrderStandingAnswer::NotAsked }
            guard "standing_changed" { offerer_standing != WorkOrderStandingAnswer::Pinned }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::AuthorityNotLive }
        }

        // Every answer the accept stands on is the one the order pinned.
        // The other side of an exchange accepts an assignment: its item is
        // in its own graph, and nothing of this graph is created or moved.
        transition AcceptMirrored {
            on input Accept { actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "held_on_the_other_side" { self.acceptor_kind == WorkOrderPartyKind::Counterpart }
            guard "subject_is_proposed" { offered_subject == WorkOrderOfferedSubject::Proposed }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "acceptor_stands" { acceptor_standing == WorkOrderStandingAnswer::Pinned }
            guard "offerer_stands" {
                self.offerer_kind != WorkOrderPartyKind::Counterpart
                    || offerer_standing == WorkOrderStandingAnswer::Pinned
            }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {
                self.version += 1;
            }
            to Accepted
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Accepted,
                step: WorkOrderStepKind::Decision,
                version: self.version
            }
        }

        // An accepted assignment: the proposed item is created in this graph
        // and claimed for the acceptor.
        transition AcceptAssignHeld {
            on input Accept { actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "offer_stands" { offer_stands(self.offer_expires_at_utc_ms, now_utc_ms) }
            guard "held_in_this_graph" { self.acceptor_kind != WorkOrderPartyKind::Counterpart }
            guard "stands_on_the_host" {
                self.acceptor_kind != WorkOrderPartyKind::Principal
                    || self.offerer_kind == WorkOrderPartyKind::Counterpart
            }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "acceptor_stands" {
                self.acceptor_kind == WorkOrderPartyKind::Principal
                    || acceptor_standing == WorkOrderStandingAnswer::Pinned
            }
            guard "offerer_stands" {
                self.offerer_kind != WorkOrderPartyKind::Counterpart
                    || offerer_standing == WorkOrderStandingAnswer::Pinned
            }
            guard "subject_is_proposed" { offered_subject == WorkOrderOfferedSubject::Proposed }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {
                self.version += 1;
            }
            to Accepted
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Accepted,
                step: WorkOrderStepKind::Decision,
                version: self.version
            }
            emit CreateSubjectItem
            emit ClaimSubjectItem { expected_revision: 1, at_utc_ms: now_utc_ms }
        }

        // An accepted transfer: the item leaves the offerer for the acceptor
        // (the item's release, then its claim), and its attention goes with
        // its former holder.
        transition AcceptTransferHeld {
            on input Accept { actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "offer_stands" { offer_stands(self.offer_expires_at_utc_ms, now_utc_ms) }
            guard "held_in_this_graph" { self.acceptor_kind != WorkOrderPartyKind::Counterpart }
            guard "offered_in_this_graph" { self.offerer_kind != WorkOrderPartyKind::Counterpart }
            guard "stands_on_the_host" {
                self.acceptor_kind != WorkOrderPartyKind::Principal
                    || self.offerer_kind == WorkOrderPartyKind::Counterpart
            }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "acceptor_stands" {
                self.acceptor_kind == WorkOrderPartyKind::Principal
                    || acceptor_standing == WorkOrderStandingAnswer::Pinned
            }
            guard "offerer_stands" {
                self.offerer_kind != WorkOrderPartyKind::Counterpart
                    || offerer_standing == WorkOrderStandingAnswer::Pinned
            }
            guard "subject_exists" { offered_subject == WorkOrderOfferedSubject::Existing }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {
                self.version += 1;
            }
            to Accepted
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Accepted,
                step: WorkOrderStepKind::Decision,
                version: self.version
            }
            emit ReleaseSubjectItem { expected_revision: subject_revision }
            emit ClaimSubjectItem {
                expected_revision: subject_revision + 1,
                at_utc_ms: now_utc_ms
            }
            emit StopSubjectAttention { at_utc_ms: now_utc_ms }
        }

        // An acceptor that is no mob member, offered to by an owner of this
        // graph, stands on no answer.
        transition AcceptAssignUnheld {
            on input Accept { actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "offer_stands" { offer_stands(self.offer_expires_at_utc_ms, now_utc_ms) }
            guard "acceptor_is_no_member" { self.acceptor_kind == WorkOrderPartyKind::Principal }
            guard "offered_in_this_graph" { self.offerer_kind != WorkOrderPartyKind::Counterpart }
            guard "subject_is_proposed" { offered_subject == WorkOrderOfferedSubject::Proposed }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {
                self.version += 1;
            }
            to Accepted
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Accepted,
                step: WorkOrderStepKind::Decision,
                version: self.version
            }
            emit CreateSubjectItem
            emit ClaimSubjectItem { expected_revision: 1, at_utc_ms: now_utc_ms }
        }

        transition AcceptTransferUnheld {
            on input Accept { actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "offer_stands" { offer_stands(self.offer_expires_at_utc_ms, now_utc_ms) }
            guard "acceptor_is_no_member" { self.acceptor_kind == WorkOrderPartyKind::Principal }
            guard "offered_in_this_graph" { self.offerer_kind != WorkOrderPartyKind::Counterpart }
            guard "subject_exists" { offered_subject == WorkOrderOfferedSubject::Existing }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {
                self.version += 1;
            }
            to Accepted
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Accepted,
                step: WorkOrderStepKind::Decision,
                version: self.version
            }
            emit ReleaseSubjectItem { expected_revision: subject_revision }
            emit ClaimSubjectItem {
                expected_revision: subject_revision + 1,
                at_utc_ms: now_utc_ms
            }
            emit StopSubjectAttention { at_utc_ms: now_utc_ms }
        }

        // ------------------------------------------------------------------
        // Decline
        // A decline only releases: it stands on no answer of the host.
        // ------------------------------------------------------------------

        transition DeclineUnbound {
            per_phase [Absent, Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Decline { actor, expected_version, now_utc_ms }
            guard "unbound" { actor == WorkOrderActorRelation::Unbound }
            update {}
            to Absent
            emit InputRefused { reason: WorkOrderLifecycleRefusal::ActorRequired }
        }

        transition DeclineNoOrder {
            on input Decline { actor, expected_version, now_utc_ms }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { actor != WorkOrderActorRelation::Unbound }
            update {}
            to Absent
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderNotFound }
        }

        transition DeclineNoParty {
            per_phase [Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Decline { actor, expected_version, now_utc_ms }
            guard "no_party" { actor == WorkOrderActorRelation::Neither }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderNotFound }
        }

        transition DeclineNotAcceptor {
            per_phase [Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Decline { actor, expected_version, now_utc_ms }
            guard "offerer" { actor == WorkOrderActorRelation::Offerer }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::NotIntendedAcceptor }
        }

        transition DeclineStale {
            per_phase [Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Decline { actor, expected_version, now_utc_ms }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "another_version" { expected_version != self.version }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::StaleOrderVersion }
        }

        transition DeclineWrongState {
            per_phase [Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Decline { actor, expected_version, now_utc_ms }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            update {}
            to Accepted
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderStateMismatch }
        }

        transition DeclineOfferExpired {
            on input Decline { actor, expected_version, now_utc_ms }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "decided_here" { self.acceptor_kind != WorkOrderPartyKind::Counterpart }
            guard "offer_ran_out" { offer_ran_out(self.offer_expires_at_utc_ms, now_utc_ms) }
            update {
                self.version += 1;
            }
            to Expired
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Expired,
                step: WorkOrderStepKind::Decision,
                version: self.version
            }
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OfferExpired }
        }

        transition Decline {
            on input Decline { actor, expected_version, now_utc_ms }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "offer_stands" {
                self.acceptor_kind == WorkOrderPartyKind::Counterpart
                    || offer_stands(self.offer_expires_at_utc_ms, now_utc_ms)
            }
            update {
                self.version += 1;
            }
            to Declined
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Declined,
                step: WorkOrderStepKind::Decision,
                version: self.version
            }
        }

        // ------------------------------------------------------------------
        // Withdraw
        // The offerer takes an undecided offer back. An offer to the other
        // side of an exchange is decided there.
        // ------------------------------------------------------------------

        transition WithdrawUnbound {
            per_phase [Absent, Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Withdraw { actor, expected_version, now_utc_ms }
            guard "unbound" { actor == WorkOrderActorRelation::Unbound }
            update {}
            to Absent
            emit InputRefused { reason: WorkOrderLifecycleRefusal::ActorRequired }
        }

        transition WithdrawNoOrder {
            on input Withdraw { actor, expected_version, now_utc_ms }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { actor != WorkOrderActorRelation::Unbound }
            update {}
            to Absent
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderNotFound }
        }

        transition WithdrawNoParty {
            per_phase [Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Withdraw { actor, expected_version, now_utc_ms }
            guard "no_party" { actor == WorkOrderActorRelation::Neither }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderNotFound }
        }

        // An acceptor does not withdraw. The acceptor on the other side of
        // an exchange honours a request to take the offer back by its own
        // withdraw: the `WithdrawHonoured` arms at the end of the machine.
        transition WithdrawNotOfferer {
            per_phase [Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Withdraw { actor, expected_version, now_utc_ms }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "acceptor_of_this_graph_or_no_request" {
                self.acceptor_kind != WorkOrderPartyKind::Counterpart
                    || self.take_back_requested == false
            }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::NotOfferer }
        }

        transition WithdrawStale {
            per_phase [Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Withdraw { actor, expected_version, now_utc_ms }
            guard "offerer" { actor == WorkOrderActorRelation::Offerer }
            guard "another_version" { expected_version != self.version }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::StaleOrderVersion }
        }

        transition WithdrawWrongState {
            per_phase [Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Withdraw { actor, expected_version, now_utc_ms }
            guard "offerer" { actor == WorkOrderActorRelation::Offerer }
            guard "this_version" { expected_version == self.version }
            update {}
            to Accepted
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderStateMismatch }
        }

        transition WithdrawCounterpartDecides {
            on input Withdraw { actor, expected_version, now_utc_ms }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "offerer" { actor == WorkOrderActorRelation::Offerer }
            guard "this_version" { expected_version == self.version }
            guard "decided_on_the_other_side" {
                self.acceptor_kind == WorkOrderPartyKind::Counterpart
            }
            // The first withdraw of such an offer is a request to take it
            // back (`WithdrawRequestedAcross`, at the end of the machine);
            // once one stands, the other side decides.
            guard "a_request_stands" { self.take_back_requested }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::CounterpartDecides }
        }

        transition WithdrawOfferExpired {
            on input Withdraw { actor, expected_version, now_utc_ms }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "offerer" { actor == WorkOrderActorRelation::Offerer }
            guard "this_version" { expected_version == self.version }
            guard "decided_here" { self.acceptor_kind != WorkOrderPartyKind::Counterpart }
            guard "offer_ran_out" { offer_ran_out(self.offer_expires_at_utc_ms, now_utc_ms) }
            update {
                self.version += 1;
            }
            to Expired
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Expired,
                step: WorkOrderStepKind::Decision,
                version: self.version
            }
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OfferExpired }
        }

        transition Withdraw {
            on input Withdraw { actor, expected_version, now_utc_ms }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "offerer" { actor == WorkOrderActorRelation::Offerer }
            guard "this_version" { expected_version == self.version }
            guard "decided_here" { self.acceptor_kind != WorkOrderPartyKind::Counterpart }
            guard "offer_stands" { offer_stands(self.offer_expires_at_utc_ms, now_utc_ms) }
            update {
                self.version += 1;
            }
            to Withdrawn
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Withdrawn,
                step: WorkOrderStepKind::Decision,
                version: self.version
            }
        }

        // ------------------------------------------------------------------
        // Supersede
        // The offerer replaces a still-offered order. A replacement names
        // the order it replaces, not a version, and observes no expiry.
        // ------------------------------------------------------------------

        transition SupersedeUnbound {
            per_phase [Absent, Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Supersede { actor }
            guard "unbound" { actor == WorkOrderActorRelation::Unbound }
            update {}
            to Absent
            emit InputRefused { reason: WorkOrderLifecycleRefusal::ActorRequired }
        }

        transition SupersedeNoOrder {
            on input Supersede { actor }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { actor != WorkOrderActorRelation::Unbound }
            update {}
            to Absent
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderNotFound }
        }

        transition SupersedeNoParty {
            per_phase [Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Supersede { actor }
            guard "no_party" { actor == WorkOrderActorRelation::Neither }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderNotFound }
        }

        transition SupersedeNotOfferer {
            per_phase [Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Supersede { actor }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::NotOfferer }
        }

        transition SupersedeWrongState {
            per_phase [Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Supersede { actor }
            guard "offerer" { actor == WorkOrderActorRelation::Offerer }
            update {}
            to Accepted
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderStateMismatch }
        }

        transition SupersedeCounterpartDecides {
            on input Supersede { actor }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "offerer" { actor == WorkOrderActorRelation::Offerer }
            guard "decided_on_the_other_side" {
                self.acceptor_kind == WorkOrderPartyKind::Counterpart
            }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::CounterpartDecides }
        }

        transition Supersede {
            on input Supersede { actor }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "offerer" { actor == WorkOrderActorRelation::Offerer }
            guard "decided_here" { self.acceptor_kind != WorkOrderPartyKind::Counterpart }
            update {
                self.version += 1;
            }
            to Superseded
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Superseded,
                step: WorkOrderStepKind::Decision,
                version: self.version
            }
        }

        // ------------------------------------------------------------------
        // Close
        // The holder closes what it accepted. A holder of this graph must
        // still hold the subject: one that holds it no longer cannot close,
        // and its closure records the lapse and is refused. The closure then
        // stands on the holder's own standing with the host. A counterpart's
        // mirrored closure reads no item of this graph.
        // ------------------------------------------------------------------

        transition CloseUnbound {
            per_phase [Absent, Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Close { actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions }
            guard "unbound" { actor == WorkOrderActorRelation::Unbound }
            update {}
            to Absent
            emit InputRefused { reason: WorkOrderLifecycleRefusal::ActorRequired }
        }

        transition CloseNoOrder {
            on input Close { actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { actor != WorkOrderActorRelation::Unbound }
            update {}
            to Absent
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderNotFound }
        }

        transition CloseNoParty {
            per_phase [Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Close { actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions }
            guard "no_party" { actor == WorkOrderActorRelation::Neither }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderNotFound }
        }

        transition CloseNotAcceptor {
            per_phase [Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Close { actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions }
            guard "offerer" { actor == WorkOrderActorRelation::Offerer }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::NotIntendedAcceptor }
        }

        transition CloseStale {
            per_phase [Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Close { actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "another_version" { expected_version != self.version }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::StaleOrderVersion }
        }

        transition CloseWrongState {
            per_phase [Offered, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Close { actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderStateMismatch }
        }

        // The mirrored closure of the other side of an exchange: its item
        // and its evidence are in its own graph. It needs the counterpart's
        // declaration at the generation the order pinned.
        transition CloseMirroredNoHost {
            on input Close { actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "held_on_the_other_side" { self.acceptor_kind == WorkOrderPartyKind::Counterpart }
            guard "no_host_answers" { host_answers_installed == false }
            update {}
            to Accepted
            emit InputRefused { reason: WorkOrderLifecycleRefusal::AuthorityNotLive }
        }

        transition CloseMirroredFenceUnsupported {
            on input Close { actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "held_on_the_other_side" { self.acceptor_kind == WorkOrderPartyKind::Counterpart }
            guard "host_answers" { host_answers_installed }
            guard "store_holds_nothing" { store_holds_steps == false }
            update {}
            to Accepted
            emit InputRefused { reason: WorkOrderLifecycleRefusal::AuthorityFenceUnsupported }
        }

        transition CloseMirroredNeedsStanding {
            on input Close { actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "held_on_the_other_side" { self.acceptor_kind == WorkOrderPartyKind::Counterpart }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "standing_not_asked" { holder_standing == WorkOrderStandingAnswer::NotAsked }
            update {}
            to Accepted
            emit FactsRequired { facts: WorkOrderFactsNeeded::AcceptorStanding }
        }

        transition CloseMirroredNotLive {
            on input Close { actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "held_on_the_other_side" { self.acceptor_kind == WorkOrderPartyKind::Counterpart }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "standing_asked" { holder_standing != WorkOrderStandingAnswer::NotAsked }
            guard "standing_changed" { holder_standing != WorkOrderStandingAnswer::Pinned }
            update {}
            to Accepted
            emit InputRefused { reason: WorkOrderLifecycleRefusal::AuthorityNotLive }
        }

        transition CloseMirrored {
            on input Close { actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "held_on_the_other_side" { self.acceptor_kind == WorkOrderPartyKind::Counterpart }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "standing_holds" { holder_standing == WorkOrderStandingAnswer::Pinned }
            update {
                self.version += 1;
            }
            to Closed
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Closed,
                step: WorkOrderStepKind::Closure,
                version: self.version
            }
        }

        transition CloseNeedsSubject {
            on input Close { actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "held_in_this_graph" { self.acceptor_kind != WorkOrderPartyKind::Counterpart }
            guard "subject_not_read" { subject_item == WorkOrderSubjectItem::NotRead }
            update {}
            to Accepted
            emit FactsRequired { facts: WorkOrderFactsNeeded::SubjectHold }
        }

        // A holder that holds the subject no longer cannot close: the order
        // lapsed. The lapse is recorded, as an act of no party, and the
        // closure is refused naming the lapsed state.
        transition CloseLapsedItemEnded {
            on input Close { actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "held_in_this_graph" { self.acceptor_kind != WorkOrderPartyKind::Counterpart }
            guard "subject_ended" { subject_item == WorkOrderSubjectItem::Ended }
            update {
                self.version += 1;
            }
            to Lapsed
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Lapsed,
                step: WorkOrderStepKind::Closure,
                version: self.version
            }
            emit LapseObserved { cause: WorkOrderLapseKind::ItemEndedOutsideOrder }
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderStateMismatch }
        }

        transition CloseLapsedClaimEnded {
            on input Close { actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "held_in_this_graph" { self.acceptor_kind != WorkOrderPartyKind::Counterpart }
            guard "subject_read" { subject_item != WorkOrderSubjectItem::NotRead }
            guard "subject_not_ended" { subject_item != WorkOrderSubjectItem::Ended }
            guard "holder_holds_no_longer" {
                holder_lost_hold(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
            }
            update {
                self.version += 1;
            }
            to Lapsed
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Lapsed,
                step: WorkOrderStepKind::Closure,
                version: self.version
            }
            emit LapseObserved { cause: WorkOrderLapseKind::HolderClaimEnded }
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderStateMismatch }
        }

        // The item's own preconditions of a closure stand before the host
        // is looked at: the holder holds the subject (a lapse answered
        // before this), its standing is not asked yet. The shell checks the
        // closure's evidence and closes the item through the item's own
        // machine now, and answers the item's own refusal itself. A
        // closure mirrored from the other side of an exchange checks no
        // item of this graph and is not asked.
        transition CloseNeedsItemPreconditions {
            on input Close { actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "version_read" { expected_version == self.version }
            guard "holder_of_this_graph" { self.acceptor_kind != WorkOrderPartyKind::Counterpart }
            guard "in_progress" { subject_item == WorkOrderSubjectItem::InProgress }
            guard "holder_holds" {
                holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
            }
            guard "own_checks_not_asked" {
                item_preconditions == WorkOrderItemPreconditions::NotAsked
            }
            update {}
            to Accepted
            emit FactsRequired { facts: WorkOrderFactsNeeded::ItemPreconditions }
        }

        // A holder that is no mob member stands on no answer. The closure
        // closes the subject item with the outcome it states; the item's own
        // close stops the attention bound to it.
        transition CloseUnheldCompleted {
            on input Close { actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "holder_is_no_member" { self.acceptor_kind == WorkOrderPartyKind::Principal }
            guard "subject_in_progress" { subject_item == WorkOrderSubjectItem::InProgress }
            guard "holder_holds" {
                holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
            }
            guard "completed" { outcome == WorkOrderCloseKind::Completed }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {
                self.version += 1;
            }
            to Closed
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Closed,
                step: WorkOrderStepKind::Closure,
                version: self.version
            }
            emit CloseSubjectItemCompleted {
                expected_revision: subject_revision,
                at_utc_ms: now_utc_ms
            }
        }

        transition CloseUnheldFailed {
            on input Close { actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "holder_is_no_member" { self.acceptor_kind == WorkOrderPartyKind::Principal }
            guard "subject_in_progress" { subject_item == WorkOrderSubjectItem::InProgress }
            guard "holder_holds" {
                holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
            }
            guard "failed" { outcome == WorkOrderCloseKind::Failed }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {
                self.version += 1;
            }
            to Closed
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Closed,
                step: WorkOrderStepKind::Closure,
                version: self.version
            }
            emit CloseSubjectItemFailed {
                expected_revision: subject_revision,
                at_utc_ms: now_utc_ms
            }
        }

        transition CloseUnheldCancelled {
            on input Close { actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "holder_is_no_member" { self.acceptor_kind == WorkOrderPartyKind::Principal }
            guard "subject_in_progress" { subject_item == WorkOrderSubjectItem::InProgress }
            guard "holder_holds" {
                holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
            }
            guard "cancelled" { outcome == WorkOrderCloseKind::Cancelled }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {
                self.version += 1;
            }
            to Closed
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Closed,
                step: WorkOrderStepKind::Closure,
                version: self.version
            }
            emit CloseSubjectItemCancelled {
                expected_revision: subject_revision,
                at_utc_ms: now_utc_ms
            }
        }

        transition CloseNoHost {
            on input Close { actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "holder_is_a_member" { self.acceptor_kind == WorkOrderPartyKind::Member }
            guard "subject_in_progress" { subject_item == WorkOrderSubjectItem::InProgress }
            guard "holder_holds" {
                holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
            }
            guard "no_host_answers" { host_answers_installed == false }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {}
            to Accepted
            emit InputRefused { reason: WorkOrderLifecycleRefusal::AuthorityNotLive }
        }

        transition CloseFenceUnsupported {
            on input Close { actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "holder_is_a_member" { self.acceptor_kind == WorkOrderPartyKind::Member }
            guard "subject_in_progress" { subject_item == WorkOrderSubjectItem::InProgress }
            guard "holder_holds" {
                holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
            }
            guard "host_answers" { host_answers_installed }
            guard "store_holds_nothing" { store_holds_steps == false }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {}
            to Accepted
            emit InputRefused { reason: WorkOrderLifecycleRefusal::AuthorityFenceUnsupported }
        }

        transition CloseNeedsStanding {
            on input Close { actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "holder_is_a_member" { self.acceptor_kind == WorkOrderPartyKind::Member }
            guard "subject_in_progress" { subject_item == WorkOrderSubjectItem::InProgress }
            guard "holder_holds" {
                holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
            }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "standing_not_asked" { holder_standing == WorkOrderStandingAnswer::NotAsked }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {}
            to Accepted
            emit FactsRequired { facts: WorkOrderFactsNeeded::AcceptorStanding }
        }

        transition CloseNotLive {
            on input Close { actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "holder_is_a_member" { self.acceptor_kind == WorkOrderPartyKind::Member }
            guard "subject_in_progress" { subject_item == WorkOrderSubjectItem::InProgress }
            guard "holder_holds" {
                holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
            }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "standing_asked" { holder_standing != WorkOrderStandingAnswer::NotAsked }
            guard "standing_changed" { holder_standing != WorkOrderStandingAnswer::Pinned }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {}
            to Accepted
            emit InputRefused { reason: WorkOrderLifecycleRefusal::AuthorityNotLive }
        }

        transition CloseHeldCompleted {
            on input Close { actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "holder_is_a_member" { self.acceptor_kind == WorkOrderPartyKind::Member }
            guard "subject_in_progress" { subject_item == WorkOrderSubjectItem::InProgress }
            guard "holder_holds" {
                holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
            }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "standing_holds" { holder_standing == WorkOrderStandingAnswer::Pinned }
            guard "completed" { outcome == WorkOrderCloseKind::Completed }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {
                self.version += 1;
            }
            to Closed
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Closed,
                step: WorkOrderStepKind::Closure,
                version: self.version
            }
            emit CloseSubjectItemCompleted {
                expected_revision: subject_revision,
                at_utc_ms: now_utc_ms
            }
        }

        transition CloseHeldFailed {
            on input Close { actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "holder_is_a_member" { self.acceptor_kind == WorkOrderPartyKind::Member }
            guard "subject_in_progress" { subject_item == WorkOrderSubjectItem::InProgress }
            guard "holder_holds" {
                holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
            }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "standing_holds" { holder_standing == WorkOrderStandingAnswer::Pinned }
            guard "failed" { outcome == WorkOrderCloseKind::Failed }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {
                self.version += 1;
            }
            to Closed
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Closed,
                step: WorkOrderStepKind::Closure,
                version: self.version
            }
            emit CloseSubjectItemFailed {
                expected_revision: subject_revision,
                at_utc_ms: now_utc_ms
            }
        }

        transition CloseHeldCancelled {
            on input Close { actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "this_version" { expected_version == self.version }
            guard "holder_is_a_member" { self.acceptor_kind == WorkOrderPartyKind::Member }
            guard "subject_in_progress" { subject_item == WorkOrderSubjectItem::InProgress }
            guard "holder_holds" {
                holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
            }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "standing_holds" { holder_standing == WorkOrderStandingAnswer::Pinned }
            guard "cancelled" { outcome == WorkOrderCloseKind::Cancelled }
            guard "own_checks_hold" {
                item_preconditions != WorkOrderItemPreconditions::NotAsked
            }
            update {
                self.version += 1;
            }
            to Closed
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Closed,
                step: WorkOrderStepKind::Closure,
                version: self.version
            }
            emit CloseSubjectItemCancelled {
                expected_revision: subject_revision,
                at_utc_ms: now_utc_ms
            }
        }

        // ------------------------------------------------------------------
        // HandOver
        // A successor order on the same item was accepted while this order's
        // holder still held it: the holder offered the item on. No party
        // makes this input; the commit of the successor's accept does.
        // ------------------------------------------------------------------

        transition HandOverNoOrder {
            on input HandOver { successor_offered_by_holder }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            update {}
            to Absent
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderNotFound }
        }

        transition HandOverWrongState {
            per_phase [Offered, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input HandOver { successor_offered_by_holder }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderStateMismatch }
        }

        transition HandOverNotFromHolder {
            on input HandOver { successor_offered_by_holder }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "successor_offered_by_another" { successor_offered_by_holder == false }
            update {}
            to Accepted
            emit InputInvalid { reason: WorkOrderLifecycleInvalid::SuccessorNotOfferedByHolder }
        }

        transition HandOver {
            on input HandOver { successor_offered_by_holder }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "successor_offered_by_the_holder" { successor_offered_by_holder }
            update {
                self.version += 1;
            }
            to Closed
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Closed,
                step: WorkOrderStepKind::Closure,
                version: self.version
            }
        }

        // ------------------------------------------------------------------
        // Expire
        // A commit reports that the offer ran out. It is admitted only where
        // the stated time has run out at the clock reading it carries.
        // ------------------------------------------------------------------

        transition ExpireNoOrder {
            on input Expire { now_utc_ms }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            update {}
            to Absent
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderNotFound }
        }

        transition ExpireWrongState {
            per_phase [Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Expire { now_utc_ms }
            update {}
            to Accepted
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderStateMismatch }
        }

        transition ExpireCounterpartDecides {
            on input Expire { now_utc_ms }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "decided_on_the_other_side" {
                self.acceptor_kind == WorkOrderPartyKind::Counterpart
            }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::CounterpartDecides }
        }

        transition ExpireNotDue {
            on input Expire { now_utc_ms }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "decided_here" { self.acceptor_kind != WorkOrderPartyKind::Counterpart }
            guard "offer_stands" { offer_stands(self.offer_expires_at_utc_ms, now_utc_ms) }
            update {}
            to Offered
            emit InputInvalid { reason: WorkOrderLifecycleInvalid::OfferStillStands }
        }

        transition ExpireDue {
            on input Expire { now_utc_ms }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "decided_here" { self.acceptor_kind != WorkOrderPartyKind::Counterpart }
            guard "offer_ran_out" { offer_ran_out(self.offer_expires_at_utc_ms, now_utc_ms) }
            update {
                self.version += 1;
            }
            to Expired
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Expired,
                step: WorkOrderStepKind::Decision,
                version: self.version
            }
        }

        // ------------------------------------------------------------------
        // Lapse
        // A commit reports that the holder holds the subject no longer. It
        // is admitted only on the subject as read. The claim of a holder on
        // the other side of an exchange is no fact of this graph.
        // ------------------------------------------------------------------

        transition LapseNoOrder {
            on input Lapse { now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            update {}
            to Absent
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderNotFound }
        }

        transition LapseWrongState {
            per_phase [Offered, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Lapse { now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderStateMismatch }
        }

        transition LapseCounterpartDecides {
            on input Lapse { now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "held_on_the_other_side" { self.acceptor_kind == WorkOrderPartyKind::Counterpart }
            update {}
            to Accepted
            emit InputRefused { reason: WorkOrderLifecycleRefusal::CounterpartDecides }
        }

        transition LapseNeedsSubject {
            on input Lapse { now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "held_in_this_graph" { self.acceptor_kind != WorkOrderPartyKind::Counterpart }
            guard "subject_not_read" { subject_item == WorkOrderSubjectItem::NotRead }
            update {}
            to Accepted
            emit FactsRequired { facts: WorkOrderFactsNeeded::SubjectHold }
        }

        transition LapseItemEnded {
            on input Lapse { now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "held_in_this_graph" { self.acceptor_kind != WorkOrderPartyKind::Counterpart }
            guard "subject_ended" { subject_item == WorkOrderSubjectItem::Ended }
            update {
                self.version += 1;
            }
            to Lapsed
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Lapsed,
                step: WorkOrderStepKind::Closure,
                version: self.version
            }
            emit LapseObserved { cause: WorkOrderLapseKind::ItemEndedOutsideOrder }
        }

        transition LapseClaimEnded {
            on input Lapse { now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "held_in_this_graph" { self.acceptor_kind != WorkOrderPartyKind::Counterpart }
            guard "subject_read" { subject_item != WorkOrderSubjectItem::NotRead }
            guard "subject_not_ended" { subject_item != WorkOrderSubjectItem::Ended }
            guard "holder_holds_no_longer" {
                holder_lost_hold(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
            }
            update {
                self.version += 1;
            }
            to Lapsed
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Lapsed,
                step: WorkOrderStepKind::Closure,
                version: self.version
            }
            emit LapseObserved { cause: WorkOrderLapseKind::HolderClaimEnded }
        }

        transition LapseHolderStillHolds {
            on input Lapse { now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "held_in_this_graph" { self.acceptor_kind != WorkOrderPartyKind::Counterpart }
            guard "subject_in_progress" { subject_item == WorkOrderSubjectItem::InProgress }
            guard "holder_holds" {
                holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
            }
            update {}
            to Accepted
            emit InputInvalid { reason: WorkOrderLifecycleInvalid::HolderStillHolds }
        }

        // ------------------------------------------------------------------
        // Sever
        // The offerer, or an operator of the host, ends an accepted order
        // whose holder is gone. The host's mark counts only on a bound
        // principal of the host that is no party of the order: the acceptor,
        // marked or not, is told that it is not the offerer, and an unmarked
        // actor is a party or nobody.
        // The subject decides first: a holder that holds it no longer is a
        // lapse. A holder that still has the item's claim is ended only
        // where the host KNOWS that the seat the order pinned has ended;
        // against a seat that stands, and against a holder with no seat, it
        // is refused, and on a host that cannot tell nothing is ended.
        // ------------------------------------------------------------------

        transition SeverUnbound {
            per_phase [Absent, Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "unbound" { actor == WorkOrderActorRelation::Unbound }
            update {}
            to Absent
            emit InputRefused { reason: WorkOrderLifecycleRefusal::ActorRequired }
        }

        transition SeverNoOrder {
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { actor != WorkOrderActorRelation::Unbound }
            update {}
            to Absent
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderNotFound }
        }

        transition SeverNoParty {
            per_phase [Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "no_party" { actor == WorkOrderActorRelation::Neither }
            guard "no_operator" { is_no_operator(actor, operator_mark, actor_kind) }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderNotFound }
        }

        // An acceptor of this graph cannot sever its own order (it closes
        // it). The acceptor on the other side of an exchange can report
        // that its holder's seat ended: the `SeverMirrored` arms at the
        // end of the machine.
        transition SeverNotOfferer {
            per_phase [Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "acceptor_of_this_graph" { self.acceptor_kind != WorkOrderPartyKind::Counterpart }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::NotOfferer }
        }

        transition SeverStale {
            per_phase [Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "bound" { actor != WorkOrderActorRelation::Unbound }
            guard "offerer_or_operator" {
                actor == WorkOrderActorRelation::Offerer || is_operator(actor, operator_mark, actor_kind)
            }
            guard "another_version" { expected_version != self.version }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::StaleOrderVersion }
        }

        transition SeverWrongState {
            per_phase [Offered, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "bound" { actor != WorkOrderActorRelation::Unbound }
            guard "offerer_or_operator" {
                actor == WorkOrderActorRelation::Offerer || is_operator(actor, operator_mark, actor_kind)
            }
            guard "this_version" { expected_version == self.version }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderStateMismatch }
        }

        transition SeverCounterpartDecides {
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "bound" { actor != WorkOrderActorRelation::Unbound }
            guard "offerer_or_operator" {
                actor == WorkOrderActorRelation::Offerer || is_operator(actor, operator_mark, actor_kind)
            }
            guard "this_version" { expected_version == self.version }
            guard "held_on_the_other_side" { self.acceptor_kind == WorkOrderPartyKind::Counterpart }
            update {}
            to Accepted
            emit InputRefused { reason: WorkOrderLifecycleRefusal::CounterpartDecides }
        }

        transition SeverNeedsSubject {
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "bound" { actor != WorkOrderActorRelation::Unbound }
            guard "offerer_or_operator" {
                actor == WorkOrderActorRelation::Offerer || is_operator(actor, operator_mark, actor_kind)
            }
            guard "this_version" { expected_version == self.version }
            guard "held_in_this_graph" { self.acceptor_kind != WorkOrderPartyKind::Counterpart }
            guard "subject_not_read" { subject_item == WorkOrderSubjectItem::NotRead }
            update {}
            to Accepted
            emit FactsRequired { facts: WorkOrderFactsNeeded::SubjectHold }
        }

        // The holder holds the subject no longer: a lapse, admitted, and no
        // answer of the host is needed.
        transition SeverLapsedItemEnded {
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "bound" { actor != WorkOrderActorRelation::Unbound }
            guard "offerer_or_operator" {
                actor == WorkOrderActorRelation::Offerer || is_operator(actor, operator_mark, actor_kind)
            }
            guard "this_version" { expected_version == self.version }
            guard "held_in_this_graph" { self.acceptor_kind != WorkOrderPartyKind::Counterpart }
            guard "subject_ended" { subject_item == WorkOrderSubjectItem::Ended }
            update {
                self.version += 1;
            }
            to Lapsed
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Lapsed,
                step: WorkOrderStepKind::Closure,
                version: self.version
            }
            emit LapseObserved { cause: WorkOrderLapseKind::ItemEndedOutsideOrder }
        }

        transition SeverLapsedClaimEnded {
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "bound" { actor != WorkOrderActorRelation::Unbound }
            guard "offerer_or_operator" {
                actor == WorkOrderActorRelation::Offerer || is_operator(actor, operator_mark, actor_kind)
            }
            guard "this_version" { expected_version == self.version }
            guard "held_in_this_graph" { self.acceptor_kind != WorkOrderPartyKind::Counterpart }
            guard "subject_read" { subject_item != WorkOrderSubjectItem::NotRead }
            guard "subject_not_ended" { subject_item != WorkOrderSubjectItem::Ended }
            guard "holder_holds_no_longer" {
                holder_lost_hold(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
            }
            update {
                self.version += 1;
            }
            to Lapsed
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Lapsed,
                step: WorkOrderStepKind::Closure,
                version: self.version
            }
            emit LapseObserved { cause: WorkOrderLapseKind::HolderClaimEnded }
        }

        // A holder that is no mob member has no seat to end: a live holder.
        transition SeverLiveHolderWithoutSeat {
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "bound" { actor != WorkOrderActorRelation::Unbound }
            guard "offerer_or_operator" {
                actor == WorkOrderActorRelation::Offerer || is_operator(actor, operator_mark, actor_kind)
            }
            guard "this_version" { expected_version == self.version }
            guard "holder_is_no_member" { self.acceptor_kind == WorkOrderPartyKind::Principal }
            guard "subject_in_progress" { subject_item == WorkOrderSubjectItem::InProgress }
            guard "holder_holds" {
                holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
            }
            update {}
            to Accepted
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderStateMismatch }
        }

        transition SeverNoHost {
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "bound" { actor != WorkOrderActorRelation::Unbound }
            guard "offerer_or_operator" {
                actor == WorkOrderActorRelation::Offerer || is_operator(actor, operator_mark, actor_kind)
            }
            guard "this_version" { expected_version == self.version }
            guard "holder_is_a_member" { self.acceptor_kind == WorkOrderPartyKind::Member }
            guard "subject_in_progress" { subject_item == WorkOrderSubjectItem::InProgress }
            guard "holder_holds" {
                holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
            }
            guard "no_host_answers" { host_answers_installed == false }
            update {}
            to Accepted
            emit InputRefused { reason: WorkOrderLifecycleRefusal::AuthorityNotLive }
        }

        transition SeverFenceUnsupported {
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "bound" { actor != WorkOrderActorRelation::Unbound }
            guard "offerer_or_operator" {
                actor == WorkOrderActorRelation::Offerer || is_operator(actor, operator_mark, actor_kind)
            }
            guard "this_version" { expected_version == self.version }
            guard "holder_is_a_member" { self.acceptor_kind == WorkOrderPartyKind::Member }
            guard "subject_in_progress" { subject_item == WorkOrderSubjectItem::InProgress }
            guard "holder_holds" {
                holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
            }
            guard "host_answers" { host_answers_installed }
            guard "store_holds_nothing" { store_holds_steps == false }
            update {}
            to Accepted
            emit InputRefused { reason: WorkOrderLifecycleRefusal::AuthorityFenceUnsupported }
        }

        transition SeverNeedsSeatEnd {
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "bound" { actor != WorkOrderActorRelation::Unbound }
            guard "offerer_or_operator" {
                actor == WorkOrderActorRelation::Offerer || is_operator(actor, operator_mark, actor_kind)
            }
            guard "this_version" { expected_version == self.version }
            guard "holder_is_a_member" { self.acceptor_kind == WorkOrderPartyKind::Member }
            guard "subject_in_progress" { subject_item == WorkOrderSubjectItem::InProgress }
            guard "holder_holds" {
                holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
            }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "seat_end_not_asked" { holder_seat_end == WorkOrderSeatEndAnswer::NotAsked }
            update {}
            to Accepted
            emit FactsRequired { facts: WorkOrderFactsNeeded::HolderSeatEnd }
        }

        // A holder whose seat stands is a live holder.
        transition SeverSeatStands {
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "bound" { actor != WorkOrderActorRelation::Unbound }
            guard "offerer_or_operator" {
                actor == WorkOrderActorRelation::Offerer || is_operator(actor, operator_mark, actor_kind)
            }
            guard "this_version" { expected_version == self.version }
            guard "holder_is_a_member" { self.acceptor_kind == WorkOrderPartyKind::Member }
            guard "subject_in_progress" { subject_item == WorkOrderSubjectItem::InProgress }
            guard "holder_holds" {
                holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
            }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "seat_stands" { holder_seat_end == WorkOrderSeatEndAnswer::Stands }
            update {}
            to Accepted
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderStateMismatch }
        }

        // The host cannot tell: nothing is ended on a missing answer.
        transition SeverCannotTell {
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "bound" { actor != WorkOrderActorRelation::Unbound }
            guard "offerer_or_operator" {
                actor == WorkOrderActorRelation::Offerer || is_operator(actor, operator_mark, actor_kind)
            }
            guard "this_version" { expected_version == self.version }
            guard "holder_is_a_member" { self.acceptor_kind == WorkOrderPartyKind::Member }
            guard "subject_in_progress" { subject_item == WorkOrderSubjectItem::InProgress }
            guard "holder_holds" {
                holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
            }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "host_cannot_tell" { holder_seat_end == WorkOrderSeatEndAnswer::CannotTell }
            update {}
            to Accepted
            emit InputRefused { reason: WorkOrderLifecycleRefusal::AuthorityNotLive }
        }

        // The asker releases another party's claim: where it stands on a
        // host answer itself, that answer is asked too.
        transition SeverNeedsAskerStanding {
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "bound" { actor != WorkOrderActorRelation::Unbound }
            guard "offerer_or_operator" {
                actor == WorkOrderActorRelation::Offerer || is_operator(actor, operator_mark, actor_kind)
            }
            guard "this_version" { expected_version == self.version }
            guard "holder_is_a_member" { self.acceptor_kind == WorkOrderPartyKind::Member }
            guard "subject_in_progress" { subject_item == WorkOrderSubjectItem::InProgress }
            guard "holder_holds" {
                holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
            }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "seat_ended" { holder_seat_end == WorkOrderSeatEndAnswer::Ended }
            guard "asker_stands_on_the_host" { actor_kind != WorkOrderPartyKind::Principal }
            guard "standing_not_asked" { asker_standing == WorkOrderStandingAnswer::NotAsked }
            update {}
            to Accepted
            emit FactsRequired { facts: WorkOrderFactsNeeded::AskerStanding }
        }

        transition SeverAskerNotLive {
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "bound" { actor != WorkOrderActorRelation::Unbound }
            guard "offerer_or_operator" {
                actor == WorkOrderActorRelation::Offerer || is_operator(actor, operator_mark, actor_kind)
            }
            guard "this_version" { expected_version == self.version }
            guard "holder_is_a_member" { self.acceptor_kind == WorkOrderPartyKind::Member }
            guard "subject_in_progress" { subject_item == WorkOrderSubjectItem::InProgress }
            guard "holder_holds" {
                holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
            }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "seat_ended" { holder_seat_end == WorkOrderSeatEndAnswer::Ended }
            guard "asker_stands_on_the_host" { actor_kind != WorkOrderPartyKind::Principal }
            guard "standing_asked" { asker_standing != WorkOrderStandingAnswer::NotAsked }
            guard "standing_changed" { asker_standing != WorkOrderStandingAnswer::Pinned }
            update {}
            to Accepted
            emit InputRefused { reason: WorkOrderLifecycleRefusal::AuthorityNotLive }
        }

        // The host knows the seat the order pinned to have ended. Asked in
        // the holder's own graph (its local offerer, or an operator of the
        // host): the claim is released with the order. The other side of
        // an exchange asking as the order's offerer ends the order alone:
        // `SeverSeatEndedAcross`, among the later arms.
        transition SeverSeatEnded {
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "bound" { actor != WorkOrderActorRelation::Unbound }
            guard "offerer_or_operator" {
                actor == WorkOrderActorRelation::Offerer || is_operator(actor, operator_mark, actor_kind)
            }
            guard "asked_in_the_holders_graph" {
                actor != WorkOrderActorRelation::Offerer
                    || self.offerer_kind != WorkOrderPartyKind::Counterpart
            }
            guard "this_version" { expected_version == self.version }
            guard "holder_is_a_member" { self.acceptor_kind == WorkOrderPartyKind::Member }
            guard "subject_in_progress" { subject_item == WorkOrderSubjectItem::InProgress }
            guard "holder_holds" {
                holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
            }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "seat_ended" { holder_seat_end == WorkOrderSeatEndAnswer::Ended }
            guard "asker_stands" {
                actor_kind == WorkOrderPartyKind::Principal
                    || asker_standing == WorkOrderStandingAnswer::Pinned
            }
            update {
                self.version += 1;
            }
            to Severed
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Severed,
                step: WorkOrderStepKind::Closure,
                version: self.version
            }
            // The gone holder's claim is released, and its attention must
            // not go on driving a target on an item nobody holds.
            emit ReleaseSubjectItem { expected_revision: subject_revision }
            emit StopSubjectAttention { at_utc_ms: now_utc_ms }
            emit SeverObserved { cause: WorkOrderSeverCauseKind::PartySeatEnded }
        }

        // ------------------------------------------------------------------
        // ClassifyStanding
        // How a read classifies the order against the present. It moves
        // nothing: each standing is recorded by the input that finds it. A
        // holder whose seat has ended while it still has the item's claim is
        // not told here: that is the host's answer, asked only by an input.
        // ------------------------------------------------------------------

        transition ClassifyStandingNoOrder {
            on input ClassifyStanding { now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            update {}
            to Absent
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderNotFound }
        }

        transition ClassifyStandingOfferRanOut {
            on input ClassifyStanding { now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "offer_ran_out" { offer_ran_out(self.offer_expires_at_utc_ms, now_utc_ms) }
            update {}
            to Offered
            emit StandingClassified { standing: WorkOrderStandingKind::OfferExpiredUnobserved }
        }

        transition ClassifyStandingOffered {
            on input ClassifyStanding { now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "offer_stands" { offer_stands(self.offer_expires_at_utc_ms, now_utc_ms) }
            update {}
            to Offered
            emit StandingClassified { standing: WorkOrderStandingKind::Current }
        }

        transition ClassifyStandingHeldElsewhere {
            on input ClassifyStanding { now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "held_on_the_other_side" { self.acceptor_kind == WorkOrderPartyKind::Counterpart }
            update {}
            to Accepted
            emit StandingClassified { standing: WorkOrderStandingKind::Current }
        }

        transition ClassifyStandingNothingRead {
            on input ClassifyStanding { now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "held_in_this_graph" { self.acceptor_kind != WorkOrderPartyKind::Counterpart }
            guard "subject_not_read" { subject_item == WorkOrderSubjectItem::NotRead }
            update {}
            to Accepted
            emit StandingClassified { standing: WorkOrderStandingKind::Current }
        }

        transition ClassifyStandingItemEnded {
            on input ClassifyStanding { now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "held_in_this_graph" { self.acceptor_kind != WorkOrderPartyKind::Counterpart }
            guard "subject_ended" { subject_item == WorkOrderSubjectItem::Ended }
            update {}
            to Accepted
            emit StandingClassified { standing: WorkOrderStandingKind::ItemEndedUnobserved }
        }

        transition ClassifyStandingHolderLapsed {
            on input ClassifyStanding { now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "held_in_this_graph" { self.acceptor_kind != WorkOrderPartyKind::Counterpart }
            guard "subject_read" { subject_item != WorkOrderSubjectItem::NotRead }
            guard "subject_not_ended" { subject_item != WorkOrderSubjectItem::Ended }
            guard "holder_holds_no_longer" {
                holder_lost_hold(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
            }
            update {}
            to Accepted
            emit StandingClassified { standing: WorkOrderStandingKind::HolderLapsedUnobserved }
        }

        transition ClassifyStandingHeld {
            on input ClassifyStanding { now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "held_in_this_graph" { self.acceptor_kind != WorkOrderPartyKind::Counterpart }
            guard "subject_in_progress" { subject_item == WorkOrderSubjectItem::InProgress }
            guard "holder_holds" {
                holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
            }
            update {}
            to Accepted
            emit StandingClassified { standing: WorkOrderStandingKind::Current }
        }

        transition ClassifyStandingEnded {
            per_phase [Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input ClassifyStanding { now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms }
            update {}
            to Declined
            emit StandingClassified { standing: WorkOrderStandingKind::Current }
        }

        // ------------------------------------------------------------------
        // SeverByHost
        // The host's own sever of one half of an order, for its withdrawal
        // of the exchange that carries the order. First who asks and for
        // what (a host's sever is asked with the host's origin bound, with
        // no party bound, for the withdrawal of an exchange: anything else
        // is no input); then which order (none, or one that is no half of
        // that exchange, answers as an order that does not exist); then its
        // phase. An offered half and an accepted half are severed, each
        // with its cause; an order that has ended, a severed one included,
        // is refused (the repeat of the same sever never reaches the
        // machine: the service answers it from the key its first commit
        // recorded). Both halves are covered, the sending one (its acceptor
        // on the other side) and the receiving one (its offerer on the
        // other side). This input ends the order with its reason and
        // names no act on a subject item, on either half: the receiving
        // item, its claim and its attention are untouched, a live local
        // claim goes on under the normal local claim, expiry and attention
        // rules, and an authorized local actor may act separately (no
        // promise of perpetual ownership or of a delivery to the other
        // side). The input reads no clock: an offered half whose stated
        // time has run out and was not observed is severed like any
        // offered half.
        // ------------------------------------------------------------------

        transition HostSeverWithoutTheHostsOrigin {
            per_phase [Absent, Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input SeverByHost { host_origin_bound, actor, of_the_exchange, cause }
            guard "no_host_origin" { host_origin_bound == false }
            update {}
            to Absent
            emit InputInvalid { reason: WorkOrderLifecycleInvalid::NotTheHostsWithdrawal }
        }

        transition HostSeverWithAPartyBound {
            per_phase [Absent, Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input SeverByHost { host_origin_bound, actor, of_the_exchange, cause }
            guard "host_origin" { host_origin_bound }
            guard "a_party_bound" { actor != WorkOrderActorRelation::Unbound }
            update {}
            to Absent
            emit InputInvalid { reason: WorkOrderLifecycleInvalid::NotTheHostsWithdrawal }
        }

        transition HostSeverForAnotherCause {
            per_phase [Absent, Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input SeverByHost { host_origin_bound, actor, of_the_exchange, cause }
            guard "host_origin" { host_origin_bound }
            guard "no_party_bound" { actor == WorkOrderActorRelation::Unbound }
            guard "another_cause" { cause != WorkOrderSeverCauseKind::ExchangeWithdrawn }
            update {}
            to Absent
            emit InputInvalid { reason: WorkOrderLifecycleInvalid::NotTheHostsWithdrawal }
        }

        transition HostSeverNoOrder {
            on input SeverByHost { host_origin_bound, actor, of_the_exchange, cause }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "host_origin" { host_origin_bound }
            guard "no_party_bound" { actor == WorkOrderActorRelation::Unbound }
            guard "exchange_withdrawn" { cause == WorkOrderSeverCauseKind::ExchangeWithdrawn }
            update {}
            to Absent
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderNotFound }
        }

        // An order the withdrawn exchange does not carry answers exactly
        // as one that does not exist: the host's withdrawal of one exchange
        // reaches no order of another, and none of this graph alone.
        transition HostSeverOfAnotherExchange {
            per_phase [Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input SeverByHost { host_origin_bound, actor, of_the_exchange, cause }
            guard "host_origin" { host_origin_bound }
            guard "no_party_bound" { actor == WorkOrderActorRelation::Unbound }
            guard "exchange_withdrawn" { cause == WorkOrderSeverCauseKind::ExchangeWithdrawn }
            guard "not_of_the_exchange" { of_the_exchange == false }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderNotFound }
        }

        transition HostSeverOfNoHalf {
            per_phase [Offered, Accepted, Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input SeverByHost { host_origin_bound, actor, of_the_exchange, cause }
            guard "host_origin" { host_origin_bound }
            guard "no_party_bound" { actor == WorkOrderActorRelation::Unbound }
            guard "exchange_withdrawn" { cause == WorkOrderSeverCauseKind::ExchangeWithdrawn }
            guard "of_the_exchange" { of_the_exchange }
            guard "no_party_on_the_other_side" {
                self.offerer_kind != WorkOrderPartyKind::Counterpart
                    && self.acceptor_kind != WorkOrderPartyKind::Counterpart
            }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderNotFound }
        }

        // An offered half is severed by the one decision that ends the
        // offered state.
        transition HostSeverOffered {
            on input SeverByHost { host_origin_bound, actor, of_the_exchange, cause }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "host_origin" { host_origin_bound }
            guard "no_party_bound" { actor == WorkOrderActorRelation::Unbound }
            guard "exchange_withdrawn" { cause == WorkOrderSeverCauseKind::ExchangeWithdrawn }
            guard "of_the_exchange" { of_the_exchange }
            guard "a_half_of_a_pair" {
                self.offerer_kind == WorkOrderPartyKind::Counterpart
                    || self.acceptor_kind == WorkOrderPartyKind::Counterpart
            }
            update {
                self.version += 1;
            }
            to Severed
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Severed,
                step: WorkOrderStepKind::Decision,
                version: self.version
            }
            emit SeverObserved { cause: WorkOrderSeverCauseKind::ExchangeWithdrawn }
        }

        // An accepted half is severed by the closure that ends the accepted
        // state.
        transition HostSeverAccepted {
            on input SeverByHost { host_origin_bound, actor, of_the_exchange, cause }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "host_origin" { host_origin_bound }
            guard "no_party_bound" { actor == WorkOrderActorRelation::Unbound }
            guard "exchange_withdrawn" { cause == WorkOrderSeverCauseKind::ExchangeWithdrawn }
            guard "of_the_exchange" { of_the_exchange }
            guard "a_half_of_a_pair" {
                self.offerer_kind == WorkOrderPartyKind::Counterpart
                    || self.acceptor_kind == WorkOrderPartyKind::Counterpart
            }
            update {
                self.version += 1;
            }
            to Severed
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Severed,
                step: WorkOrderStepKind::Closure,
                version: self.version
            }
            emit SeverObserved { cause: WorkOrderSeverCauseKind::ExchangeWithdrawn }
        }

        // A half that has ended is no order to sever: the refusal names
        // the state it ended in, a severed one included.
        transition HostSeverEnded {
            per_phase [Declined, Withdrawn, Superseded, Expired, Closed, Lapsed, Severed]
            on input SeverByHost { host_origin_bound, actor, of_the_exchange, cause }
            guard "host_origin" { host_origin_bound }
            guard "no_party_bound" { actor == WorkOrderActorRelation::Unbound }
            guard "exchange_withdrawn" { cause == WorkOrderSeverCauseKind::ExchangeWithdrawn }
            guard "of_the_exchange" { of_the_exchange }
            guard "a_half_of_a_pair" {
                self.offerer_kind == WorkOrderPartyKind::Counterpart
                    || self.acceptor_kind == WorkOrderPartyKind::Counterpart
            }
            update {}
            to Declined
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderStateMismatch }
        }

        // ------------------------------------------------------------------
        // Later arms. A new arm is declared here, after every arm the
        // integration branch already holds, whatever input it belongs to:
        // the kernel's transition ids follow this order, and an id that is
        // out moves no more.
        // ------------------------------------------------------------------

        // An order held by this graph has a party of this graph. An offer by
        // the other side of an exchange to the other side of an exchange
        // (its own or another) is no order: it is no input, like an offer
        // to oneself. It is a rule about the request's own two parties, so
        // it is decided before the offerer's standing is asked: the host is
        // asked nothing and nothing is read.
        transition OfferNoPartyOfThisGraph {
            on input Offer { offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { offerer_bound }
            guard "stated_time_stands" { offer_stands(offer_expires_at_utc_ms, now_utc_ms) }
            guard "offerer_is_a_counterpart" { offerer_kind == WorkOrderPartyKind::Counterpart }
            guard "acceptor_is_a_counterpart" { acceptor_kind == WorkOrderPartyKind::Counterpart }
            update {}
            to Absent
            emit InputInvalid { reason: WorkOrderLifecycleInvalid::NoPartyOfThisGraph }
        }

        // ------------------------------------------------------------------
        // Sever, by the acceptor on the other side of an exchange
        // The typed way back for a SENDING half whose holder is gone. The
        // other side, as the acceptor of the half, reports that its
        // holder's seat ended, under its own key through the exchange. This
        // graph cannot check a seat in another graph; it believes the
        // report for the reason it believes that party's decline or
        // closure: ending its own half is within what the acceptor could
        // always do, so no authority widens. The half ends severed, for
        // the cause `PartySeatEnded`, and the move names no act on any
        // item of this graph (a sending half has none to read). It stands
        // on the acceptor's own standing with the host, as its other
        // inputs do. A party of this graph cannot make it: an acceptor of
        // this graph is answered `not_offerer`, and the offerer's or an
        // operator's sever of such an order stays `counterpart_decides`.
        // The repeat of the same report is answered by the service from
        // the key the first commit recorded; the machine refuses a half
        // that is not accepted.
        // ------------------------------------------------------------------

        transition SeverMirroredStale {
            per_phase [Offered, Accepted, Declined, Closed, Severed]
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "held_on_the_other_side" { self.acceptor_kind == WorkOrderPartyKind::Counterpart }
            guard "another_version" { expected_version != self.version }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::StaleOrderVersion }
        }

        // An offered half is declined by the other side, not severed; a
        // half that has ended is no order to sever.
        transition SeverMirroredWrongState {
            per_phase [Offered, Declined, Closed, Severed]
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "held_on_the_other_side" { self.acceptor_kind == WorkOrderPartyKind::Counterpart }
            guard "this_version" { expected_version == self.version }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderStateMismatch }
        }

        transition SeverMirroredNoHost {
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "held_on_the_other_side" { self.acceptor_kind == WorkOrderPartyKind::Counterpart }
            guard "this_version" { expected_version == self.version }
            guard "no_host_answers" { host_answers_installed == false }
            update {}
            to Accepted
            emit InputRefused { reason: WorkOrderLifecycleRefusal::AuthorityNotLive }
        }

        transition SeverMirroredFenceUnsupported {
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "held_on_the_other_side" { self.acceptor_kind == WorkOrderPartyKind::Counterpart }
            guard "this_version" { expected_version == self.version }
            guard "host_answers" { host_answers_installed }
            guard "store_holds_nothing" { store_holds_steps == false }
            update {}
            to Accepted
            emit InputRefused { reason: WorkOrderLifecycleRefusal::AuthorityFenceUnsupported }
        }

        transition SeverMirroredNeedsAskerStanding {
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "held_on_the_other_side" { self.acceptor_kind == WorkOrderPartyKind::Counterpart }
            guard "this_version" { expected_version == self.version }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "standing_not_asked" { asker_standing == WorkOrderStandingAnswer::NotAsked }
            update {}
            to Accepted
            emit FactsRequired { facts: WorkOrderFactsNeeded::AskerStanding }
        }

        transition SeverMirroredAskerNotLive {
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "held_on_the_other_side" { self.acceptor_kind == WorkOrderPartyKind::Counterpart }
            guard "this_version" { expected_version == self.version }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "standing_asked" { asker_standing != WorkOrderStandingAnswer::NotAsked }
            guard "standing_changed" { asker_standing != WorkOrderStandingAnswer::Pinned }
            update {}
            to Accepted
            emit InputRefused { reason: WorkOrderLifecycleRefusal::AuthorityNotLive }
        }

        // The half ends severed for its holder's ended seat, as the other
        // side reports it. No subject act.
        transition SeverMirrored {
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "held_on_the_other_side" { self.acceptor_kind == WorkOrderPartyKind::Counterpart }
            guard "this_version" { expected_version == self.version }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "asker_stands" { asker_standing == WorkOrderStandingAnswer::Pinned }
            update {
                self.version += 1;
            }
            to Severed
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Severed,
                step: WorkOrderStepKind::Closure,
                version: self.version
            }
            emit SeverObserved { cause: WorkOrderSeverCauseKind::PartySeatEnded }
        }

        // The other side of an exchange, as the offerer of a receiving
        // half, asks to end it for its holder's ended seat, and the host
        // of THIS graph knows that seat to have ended: the order alone
        // ends. No subject act: the item, its claim and its attention stay
        // as they are, under this graph's own lease and retirement rules.
        // An exchange never releases an item of the mob that holds it.
        transition SeverSeatEndedAcross {
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "accepted" { self.lifecycle_phase == Phase::Accepted }
            guard "offerer" { actor == WorkOrderActorRelation::Offerer }
            guard "offered_from_the_other_side" {
                self.offerer_kind == WorkOrderPartyKind::Counterpart
            }
            guard "this_version" { expected_version == self.version }
            guard "holder_is_a_member" { self.acceptor_kind == WorkOrderPartyKind::Member }
            guard "subject_in_progress" { subject_item == WorkOrderSubjectItem::InProgress }
            guard "holder_holds" {
                holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
            }
            guard "host_answers" { host_answers_installed }
            guard "store_holds" { store_holds_steps }
            guard "seat_ended" { holder_seat_end == WorkOrderSeatEndAnswer::Ended }
            // The same guard as `SeverSeatEnded`: the two arms together are
            // that arm's domain before this one was split from it.
            guard "asker_stands" {
                actor_kind == WorkOrderPartyKind::Principal
                    || asker_standing == WorkOrderStandingAnswer::Pinned
            }
            update {
                self.version += 1;
            }
            to Severed
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Severed,
                step: WorkOrderStepKind::Closure,
                version: self.version
            }
            emit SeverObserved { cause: WorkOrderSeverCauseKind::PartySeatEnded }
        }

        // ------------------------------------------------------------------
        // Take-back across an exchange
        // An offer to the other side of an exchange is decided there, so
        // its offerer cannot withdraw it. It can ASK: the first withdraw of
        // a still-offered sending half is a keyed step of its own that ends
        // nothing. The order stays offered, one version further on, and
        // holds the request. The other side honours it by its own withdraw,
        // which ends the half as withdrawn; where it accepts, declines or
        // the host severs first, that is admitted as ever and nothing comes
        // of the request. Neither arm reads the clock: on a sending half
        // the offer's stated time is observed on the other side
        // (`ExpireCounterpartDecides`), so a request made, or honoured,
        // after that time is recorded as what it is, not as an expiry.
        // Where the other side's own half ran out before the request
        // reached it, that side's host mirrors the expiry as it mirrors
        // any: the acceptor's decline, with the reason `offer_expired`. It
        // is admitted on a half that holds a request as any decline is, one
        // version on; this machine sees no difference.
        // ------------------------------------------------------------------

        transition WithdrawRequestedAcross {
            on input Withdraw { actor, expected_version, now_utc_ms }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "offerer" { actor == WorkOrderActorRelation::Offerer }
            guard "this_version" { expected_version == self.version }
            guard "decided_on_the_other_side" {
                self.acceptor_kind == WorkOrderPartyKind::Counterpart
            }
            guard "no_request_yet" { self.take_back_requested == false }
            update {
                self.version += 1;
                self.take_back_requested = true;
            }
            to Offered
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Offered,
                step: WorkOrderStepKind::TakeBack,
                version: self.version
            }
        }

        // The two refusals name the phases a half that holds a request can
        // be in: an offer to the other side is never replaced, never expires
        // on this side and never lapses here.
        transition WithdrawHonouredStale {
            per_phase [Offered, Accepted, Declined, Withdrawn, Closed, Severed]
            on input Withdraw { actor, expected_version, now_utc_ms }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "acceptor_on_the_other_side" {
                self.acceptor_kind == WorkOrderPartyKind::Counterpart
            }
            guard "a_request_stands" { self.take_back_requested }
            guard "another_version" { expected_version != self.version }
            update {}
            to Offered
            emit InputRefused { reason: WorkOrderLifecycleRefusal::StaleOrderVersion }
        }

        transition WithdrawHonouredWrongState {
            per_phase [Accepted, Declined, Withdrawn, Closed, Severed]
            on input Withdraw { actor, expected_version, now_utc_ms }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "acceptor_on_the_other_side" {
                self.acceptor_kind == WorkOrderPartyKind::Counterpart
            }
            guard "a_request_stands" { self.take_back_requested }
            guard "this_version" { expected_version == self.version }
            update {}
            to Accepted
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderStateMismatch }
        }

        transition WithdrawHonoured {
            on input Withdraw { actor, expected_version, now_utc_ms }
            guard "offered" { self.lifecycle_phase == Phase::Offered }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "acceptor_on_the_other_side" {
                self.acceptor_kind == WorkOrderPartyKind::Counterpart
            }
            guard "a_request_stands" { self.take_back_requested }
            guard "this_version" { expected_version == self.version }
            update {
                self.version += 1;
            }
            to Withdrawn
            emit OrderMoved {
                to: WorkOrderLifecyclePhase::Withdrawn,
                step: WorkOrderStepKind::Decision,
                version: self.version
            }
        }

        // A half of the other side can now end withdrawn, a phase the arms
        // of the other side's own sever (`SeverMirrored`) never met: such a
        // half is an ended order to that sever too, answered by the version
        // first and then by its state, as every other ended half is.
        transition SeverMirroredStaleTakenBack {
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "withdrawn" { self.lifecycle_phase == Phase::Withdrawn }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "held_on_the_other_side" { self.acceptor_kind == WorkOrderPartyKind::Counterpart }
            guard "another_version" { expected_version != self.version }
            update {}
            to Withdrawn
            emit InputRefused { reason: WorkOrderLifecycleRefusal::StaleOrderVersion }
        }

        transition SeverMirroredWrongStateTakenBack {
            on input Sever { actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision }
            guard "withdrawn" { self.lifecycle_phase == Phase::Withdrawn }
            guard "acceptor" { actor == WorkOrderActorRelation::Acceptor }
            guard "held_on_the_other_side" { self.acceptor_kind == WorkOrderPartyKind::Counterpart }
            guard "this_version" { expected_version == self.version }
            update {}
            to Withdrawn
            emit InputRefused { reason: WorkOrderLifecycleRefusal::OrderStateMismatch }
        }
    }
}

impl WorkOrderLifecycleRefusal {
    /// Every refusal the machine gives, in declaration order.
    pub const ALL: [Self; 11] = [
        Self::ActorRequired,
        Self::NotIntendedAcceptor,
        Self::NotOfferer,
        Self::StaleOrderVersion,
        Self::OrderStateMismatch,
        Self::OfferExpired,
        Self::AuthorityNotLive,
        Self::AuthorityFenceUnsupported,
        Self::CounterpartDecides,
        Self::OrderNotFound,
        Self::CustodyStaysLocal,
    ];

    /// The order service's wire code this refusal is: one existing code per
    /// member, and no member without one.
    pub const fn code(self) -> &'static str {
        match self {
            Self::ActorRequired => "actor_required",
            Self::NotIntendedAcceptor => "not_intended_acceptor",
            Self::NotOfferer => "not_offerer",
            Self::StaleOrderVersion => "stale_order_version",
            Self::OrderStateMismatch => "order_state_mismatch",
            Self::OfferExpired => "offer_expired",
            Self::AuthorityNotLive => "authority_not_live",
            Self::AuthorityFenceUnsupported => "authority_fence_unsupported",
            Self::CounterpartDecides => "counterpart_decides",
            Self::OrderNotFound => "order_not_found",
            Self::CustodyStaysLocal => "custody_stays_local",
        }
    }
}

impl WorkOrderLifecyclePhase {
    /// Every phase, in declaration order.
    pub const ALL: [Self; 10] = [
        Self::Absent,
        Self::Offered,
        Self::Accepted,
        Self::Declined,
        Self::Withdrawn,
        Self::Superseded,
        Self::Expired,
        Self::Closed,
        Self::Lapsed,
        Self::Severed,
    ];
}

impl WorkOrderActorRelation {
    /// Every value, in declaration order.
    pub const ALL: [Self; 4] = [Self::Unbound, Self::Offerer, Self::Acceptor, Self::Neither];
}

impl WorkOrderPartyKind {
    /// Every value, in declaration order.
    pub const ALL: [Self; 3] = [Self::Principal, Self::Member, Self::Counterpart];
}

impl WorkOrderStandingAnswer {
    /// Every value, in declaration order.
    pub const ALL: [Self; 4] = [Self::NotAsked, Self::NoAnswer, Self::Pinned, Self::Other];
}

impl WorkOrderAcceptorAnswer {
    /// Every value, in declaration order.
    pub const ALL: [Self; 3] = [Self::NotAsked, Self::Absent, Self::Present];
}

impl WorkOrderApplyAnswer {
    /// Every value, in declaration order.
    pub const ALL: [Self; 5] = [
        Self::NotAsked,
        Self::NotDeclared,
        Self::NotApplied,
        Self::AppliedToAnsweredSeat,
        Self::AppliedToAnotherSeat,
    ];
}

impl WorkOrderSeatEndAnswer {
    /// Every value, in declaration order.
    pub const ALL: [Self; 4] = [Self::NotAsked, Self::Stands, Self::Ended, Self::CannotTell];
}

impl WorkOrderSubjectItem {
    /// Every value, in declaration order.
    pub const ALL: [Self; 4] = [
        Self::NotRead,
        Self::Ended,
        Self::InProgress,
        Self::NotInProgress,
    ];
}

impl WorkOrderSubjectClaim {
    /// Every value, in declaration order.
    pub const ALL: [Self; 3] = [Self::NoClaim, Self::Holder, Self::Another];
}

impl WorkOrderOfferedSubject {
    /// Every value, in declaration order.
    pub const ALL: [Self; 2] = [Self::Proposed, Self::Existing];
}

impl WorkOrderCloseKind {
    /// Every value, in declaration order.
    pub const ALL: [Self; 3] = [Self::Completed, Self::Failed, Self::Cancelled];
}

impl WorkOrderItemPreconditions {
    /// Every value, in declaration order.
    pub const ALL: [Self; 2] = [Self::NotAsked, Self::Hold];
}

impl WorkOrderSeverCauseKind {
    /// Every value, in declaration order.
    pub const ALL: [Self; 3] = [
        Self::ExchangeWithdrawn,
        Self::PartySeatEnded,
        Self::ExchangeProtocolClosed,
    ];
}
