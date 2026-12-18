//! The shell of the work order lifecycle machine.
//!
//! Which input is legal on an order, by whom, at which version and on which
//! facts, and what a move does to the subject item and to the attention
//! bound to it, is decided by the generated `WorkOrderLifecycleMachine`
//! (`crate::machines::work_order_lifecycle`) and nowhere else. This module
//! is the mechanical shell between the order service and that kernel. It
//! rebuilds the machine's state from a stored order, reads the record facts
//! the kernel takes (how the bound actor relates to the order's two
//! parties, the kind of a party, what the order offers, an instant in whole
//! milliseconds), applies ONE input to a kernel rebuilt for that input, and
//! turns the kernel's typed answer into the service's vocabulary.
//!
//! It decides nothing. A comparison made here produces a raw fact (this
//! actor IS the order's offerer; the host answered exactly the pinned
//! seat), never an admission or a refusal: those are the kernel's.
//!
//! The kernel is clock-free, store-free and host-free. The order service
//! reads in stages (the order, then the subject item, the host last), and
//! where the kernel needs a fact of a later stage it answers
//! [`LifecycleAnswer::FactsRequired`], naming exactly what to read next;
//! the service reads that and asks again. The kernel so owns the order of
//! asking as well as the decision.

use chrono::{DateTime, Utc};

use crate::WorkGraphError;
use crate::machines::work_order_lifecycle as kernel;
use crate::order::{
    WorkOrder, WorkOrderCloseOutcome, WorkOrderDesignation, WorkOrderError, WorkOrderEventKind,
    WorkOrderId, WorkOrderLapseCause, WorkOrderParty, WorkOrderRefusal, WorkOrderSeverCause,
    WorkOrderStanding, WorkOrderState, WorkOrderStep, WorkOrderSubject,
};
use crate::types::{WorkItem, WorkOwnerKey, WorkStatus};

pub(crate) use kernel::{
    WorkOrderAcceptorAnswer as AcceptorAnswer, WorkOrderActorRelation as ActorRelation,
    WorkOrderApplyAnswer as ApplyAnswer, WorkOrderCloseKind as CloseKind,
    WorkOrderFactsNeeded as FactsNeeded, WorkOrderItemPreconditions as ItemPreconditions,
    WorkOrderLifecycleInput as LifecycleInput, WorkOrderLifecycleInvalid as LifecycleInvalid,
    WorkOrderLifecycleMachineState as LifecycleState,
    WorkOrderLifecycleRefusal as LifecycleRefusal, WorkOrderOfferedSubject as OfferedSubject,
    WorkOrderPartyKind as PartyKind, WorkOrderSeatEndAnswer as SeatEndAnswer,
    WorkOrderStandingAnswer as StandingAnswer, WorkOrderSubjectClaim as SubjectClaim,
    WorkOrderSubjectItem as SubjectItem,
};

/// A move of an order: the state it leaves the order in and the step it
/// takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WorkOrderTransition {
    pub(crate) to: WorkOrderState,
    pub(crate) step: WorkOrderStep,
}

/// One act a move carries for the subject item of this graph, with the item
/// revision the kernel names for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SubjectAct {
    /// Create the item the offer proposed.
    Create,
    /// Claim the item for the acceptor.
    Claim { expected_revision: u64 },
    /// Release the item's claim.
    Release { expected_revision: u64 },
    /// Close the item with this status.
    Close {
        status: WorkStatus,
        expected_revision: u64,
    },
}

/// What a move does to the subject item and to the attention bound to it,
/// as the kernel names it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct SubjectActs {
    /// The item's acts, in the order they are applied.
    pub(crate) item: Vec<SubjectAct>,
    /// Whether every running attention binding of the item is stopped: by
    /// the order's own effect (a sever at a seat end, an accepted
    /// transfer), or by the item's terminal close.
    pub(crate) stop_attention: bool,
}

/// The kernel's answer to one input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LifecycleAnswer {
    /// The order moves. `refused` is set where the same input is also
    /// refused: it met an offer whose time ran out, or it is the closure of
    /// a holder that holds the subject no longer. The commit then records
    /// the move as an act of no party, and the input is answered with the
    /// refusal. `sever_cause` is set where the move is a sever: the cause
    /// the commit records is this one, and no other.
    Moved {
        transition: WorkOrderTransition,
        lapse_cause: Option<WorkOrderLapseCause>,
        sever_cause: Option<WorkOrderSeverCause>,
        refused: Option<LifecycleRefusal>,
        subject: SubjectActs,
    },
    /// Refused; nothing moves.
    Refused(LifecycleRefusal),
    /// No input of an order's lifecycle.
    Invalid(LifecycleInvalid),
    /// Nothing is decided yet: read this, and ask again.
    FactsRequired(FactsNeeded),
    /// How a read classifies the order now.
    Standing(WorkOrderStanding),
}

/// The lifecycle machine's word for the cause a sever's source gives: what
/// the host's sever states as its input.
pub(crate) const fn sever_cause_kind(
    cause: WorkOrderSeverCause,
) -> kernel::WorkOrderSeverCauseKind {
    match cause {
        WorkOrderSeverCause::ExchangeWithdrawn => {
            kernel::WorkOrderSeverCauseKind::ExchangeWithdrawn
        }
        WorkOrderSeverCause::PartySeatEnded => kernel::WorkOrderSeverCauseKind::PartySeatEnded,
        WorkOrderSeverCause::ExchangeProtocolClosed => {
            kernel::WorkOrderSeverCauseKind::ExchangeProtocolClosed
        }
    }
}

/// The ledger entry kind a state is entered with.
const fn event_kind_entering(state: WorkOrderState) -> WorkOrderEventKind {
    match state {
        WorkOrderState::Offered => WorkOrderEventKind::Offered,
        WorkOrderState::Accepted => WorkOrderEventKind::Accepted,
        WorkOrderState::Declined => WorkOrderEventKind::Declined,
        WorkOrderState::Withdrawn => WorkOrderEventKind::Withdrawn,
        WorkOrderState::Superseded => WorkOrderEventKind::Superseded,
        WorkOrderState::Expired => WorkOrderEventKind::Expired,
        WorkOrderState::Closed => WorkOrderEventKind::Closed,
        WorkOrderState::Lapsed => WorkOrderEventKind::Lapsed,
        WorkOrderState::Severed => WorkOrderEventKind::Severed,
    }
}

/// The ledger entry kind of the step `order` took last: the state that step
/// entered, or the request where the step was a request to take an offer
/// back, which enters no state.
pub(crate) fn event_kind_of_last_step(order: &WorkOrder) -> WorkOrderEventKind {
    match order.decisions.last().map(|decision| decision.step) {
        Some(WorkOrderStep::TakeBack) => WorkOrderEventKind::TakeBackRequested,
        _ => event_kind_entering(order.state),
    }
}

/// An instant as the kernel reads it: whole milliseconds since the epoch.
/// Stored instants are whole milliseconds, and an instant finer than that
/// (a claim's lease) is cut here, once, so that the kernel and every
/// comparison of the service read the same value. An instant before the
/// epoch reads as the epoch.
pub(crate) fn whole_ms(at: DateTime<Utc>) -> u64 {
    u64::try_from(at.timestamp_millis()).unwrap_or(0)
}

/// The kind of a party of an order: a mob member pinned to a seat, another
/// owner of this graph, or the other side of an exchange.
pub(crate) fn kind_of_party(party: &WorkOrderParty) -> PartyKind {
    match (party.is_local(), party.seat()) {
        (false, _) => PartyKind::Counterpart,
        (true, Some(_)) => PartyKind::Member,
        (true, None) => PartyKind::Principal,
    }
}

/// The kind of the party a request designates as a new offer's acceptor.
pub(crate) fn kind_of_designation(designation: &WorkOrderDesignation) -> PartyKind {
    match designation {
        WorkOrderDesignation::Local { key } if key.as_mob_agent().is_some() => PartyKind::Member,
        WorkOrderDesignation::Local { .. } => PartyKind::Principal,
        WorkOrderDesignation::Counterpart { .. } => PartyKind::Counterpart,
    }
}

/// How `actor` relates to the two parties of `order`. Parties are compared
/// whole, a pinned seat or generation included.
pub(crate) fn relation_of(order: &WorkOrder, actor: &WorkOrderParty) -> ActorRelation {
    if actor == &order.offerer {
        ActorRelation::Offerer
    } else if actor == &order.acceptor {
        ActorRelation::Acceptor
    } else {
        ActorRelation::Neither
    }
}

/// What a stored order offers as its subject, with the item revision it
/// pinned for an existing one (a proposed item has none, and the machine
/// reads none for it).
pub(crate) const fn offered_subject_of(order: &WorkOrder) -> (OfferedSubject, u64) {
    match &order.subject {
        WorkOrderSubject::Proposed(_) => (OfferedSubject::Proposed, 0),
        WorkOrderSubject::Item { item_revision, .. } => (OfferedSubject::Existing, *item_revision),
    }
}

/// The outcome a closure states, as the machine reads it. A hand-over is
/// no outcome a holder states: it is recorded by the acceptance of a
/// successor order, and the request's own shape refuses it.
pub(crate) fn close_kind(outcome: WorkOrderCloseOutcome) -> Result<CloseKind, WorkOrderError> {
    match outcome {
        WorkOrderCloseOutcome::Completed => Ok(CloseKind::Completed),
        WorkOrderCloseOutcome::Failed => Ok(CloseKind::Failed),
        WorkOrderCloseOutcome::Cancelled => Ok(CloseKind::Cancelled),
        WorkOrderCloseOutcome::HandedOver => Err(WorkGraphError::InvalidInput(
            "a hand-over is recorded by the acceptance of a successor order and cannot be requested"
                .to_string(),
        )
        .into()),
    }
}

/// The subject item of an accepted order as the kernel reads it: its
/// status, whose claim it carries relative to `holder`, the claim's lease
/// in whole milliseconds, and its revision.
pub(crate) fn subject_facts(
    item: &WorkItem,
    holder: &WorkOwnerKey,
    subject: &WorkOrderSubject,
    terminal: bool,
) -> (SubjectItem, SubjectClaim, Option<u64>, u64) {
    let status = if terminal {
        SubjectItem::Ended
    } else if item.status == WorkStatus::InProgress {
        SubjectItem::InProgress
    } else {
        SubjectItem::NotInProgress
    };
    match &item.claim {
        None => (status, SubjectClaim::NoClaim, None, item.revision),
        Some(claim) => (
            status,
            // Acceptance pins the claim transition, not just the principal.
            // Edits advance the item revision but never this witness. Old
            // claims predate it and keep the original owner comparison.
            if &claim.owner.key == holder
                && claim.claim_revision.is_none_or(|revision| {
                    matches!(subject, WorkOrderSubject::Item { item_id, item_revision }
                        if item_id == &item.id && *item_revision == revision)
                })
            {
                SubjectClaim::Holder
            } else {
                SubjectClaim::Another
            },
            claim.lease_expires_at.map(whole_ms),
            item.revision,
        ),
    }
}

/// How `order` stands at `now`, as the machine classifies it for a read:
/// the stored state is the present one unless the offer's stated time has
/// run out, the subject item ended outside the order, or the holder holds
/// it no longer. `subject` is the subject item as stored now, with
/// whether it reached a terminal status; `None` where nothing was read (an
/// order that is not accepted, a holder on the other side of an exchange).
///
/// A read records nothing and refuses nothing. An order the machine cannot
/// classify is not read as its stored state says: it reads
/// [`WorkOrderStanding::NotClassified`], a value of its own, and never
/// `current`. A fact nobody could establish stays unclassified.
pub(crate) fn classify_standing(
    order: &WorkOrder,
    subject: Option<(&WorkItem, bool)>,
    now: DateTime<Utc>,
) -> WorkOrderStanding {
    let (subject_item, subject_claim, claim_lease_expires_at_utc_ms) =
        match (order.acceptor.owner_key(), subject) {
            (Some(holder), Some((item, ended))) => {
                let (status, claim, lease, _) = subject_facts(item, holder, &order.subject, ended);
                (status, claim, lease)
            }
            _ => (SubjectItem::NotRead, SubjectClaim::NoClaim, None),
        };
    let read = LifecycleInput::ClassifyStanding {
        now_utc_ms: whole_ms(now),
        subject_item,
        subject_claim,
        claim_lease_expires_at_utc_ms,
    };
    match apply(&state_of(order), read) {
        Ok(LifecycleAnswer::Standing(standing)) => standing,
        _ => WorkOrderStanding::NotClassified,
    }
}

/// The machine state of an order that does not exist.
pub(crate) fn absent_state() -> LifecycleState {
    LifecycleState {
        lifecycle_phase: kernel::WorkOrderLifecyclePhase::Absent,
        version: 0,
        offer_expires_at_utc_ms: None,
        offerer_kind: PartyKind::Principal,
        acceptor_kind: PartyKind::Principal,
        take_back_requested: false,
    }
}

/// The machine state of a stored order.
///
/// Whether the offerer asked to take the offer back is a typed fact of the
/// record: the decision entry of the order's take-back step, written by the
/// commit that admitted the request. It is never worked out from the
/// order's version, and an order without that entry holds no request.
pub(crate) fn state_of(order: &WorkOrder) -> LifecycleState {
    LifecycleState {
        lifecycle_phase: phase_of(order.state),
        version: order.version,
        offer_expires_at_utc_ms: order.terms.offer_expires_at.map(whole_ms),
        offerer_kind: kind_of_party(&order.offerer),
        acceptor_kind: kind_of_party(&order.acceptor),
        take_back_requested: order.take_back_requested(),
    }
}

const fn phase_of(state: WorkOrderState) -> kernel::WorkOrderLifecyclePhase {
    use kernel::WorkOrderLifecyclePhase as Phase;
    match state {
        WorkOrderState::Offered => Phase::Offered,
        WorkOrderState::Accepted => Phase::Accepted,
        WorkOrderState::Declined => Phase::Declined,
        WorkOrderState::Withdrawn => Phase::Withdrawn,
        WorkOrderState::Superseded => Phase::Superseded,
        WorkOrderState::Expired => Phase::Expired,
        WorkOrderState::Closed => Phase::Closed,
        WorkOrderState::Lapsed => Phase::Lapsed,
        WorkOrderState::Severed => Phase::Severed,
    }
}

fn state_entered(phase: kernel::WorkOrderLifecyclePhase) -> Result<WorkOrderState, WorkOrderError> {
    use kernel::WorkOrderLifecyclePhase as Phase;
    Ok(match phase {
        Phase::Absent => {
            return Err(WorkGraphError::Store(
                "the work order lifecycle moved an order to no order".to_string(),
            )
            .into());
        }
        Phase::Offered => WorkOrderState::Offered,
        Phase::Accepted => WorkOrderState::Accepted,
        Phase::Declined => WorkOrderState::Declined,
        Phase::Withdrawn => WorkOrderState::Withdrawn,
        Phase::Superseded => WorkOrderState::Superseded,
        Phase::Expired => WorkOrderState::Expired,
        Phase::Closed => WorkOrderState::Closed,
        Phase::Lapsed => WorkOrderState::Lapsed,
        Phase::Severed => WorkOrderState::Severed,
    })
}

/// Apply ONE input to the lifecycle machine rebuilt at `state`, and read
/// its answer. The machine is rebuilt for every input, so a move is in the
/// answer and nowhere else: the stored order moves only by the commit that
/// records it.
///
/// A stored order whose record is no state of the machine (it breaks one
/// of the machine's invariants: a version its state cannot have, say)
/// cannot be rebuilt, so the machine cannot be asked about it at all: the
/// answer is a store fault, to whoever names the order's id, a party of it
/// or not. That is a damaged record and not a refusal: no arm of the
/// machine is reached, so no "order not found" is answered for it either,
/// and nothing is decided beside the machine in its place.
pub(crate) fn apply(
    state: &LifecycleState,
    input: LifecycleInput,
) -> Result<LifecycleAnswer, WorkOrderError> {
    let mut authority = kernel::WorkOrderLifecycleMachineAuthority::recover_from_state(
        state.clone(),
    )
    .map_err(|error| {
        WorkGraphError::Store(format!(
            "a stored work order is no state of its lifecycle machine: {error:?}"
        ))
    })?;
    let transition = kernel::WorkOrderLifecycleMachineMutator::apply(&mut authority, input)
        .map_err(|error| {
            WorkGraphError::Store(format!(
                "the work order lifecycle machine has no arm for an input: {error:?}"
            ))
        })?;

    let mut moved = None;
    let mut lapse_cause = None;
    let mut sever_cause = None;
    let mut refused = None;
    let mut other = None;
    let mut subject = SubjectActs::default();
    for effect in transition.effects() {
        use kernel::WorkOrderLifecycleEffect as Effect;
        match effect {
            Effect::OrderMoved { to, step, .. } => {
                moved = Some(WorkOrderTransition {
                    to: state_entered(*to)?,
                    step: match step {
                        kernel::WorkOrderStepKind::Offer => WorkOrderStep::Offer,
                        kernel::WorkOrderStepKind::Decision => WorkOrderStep::Decision,
                        kernel::WorkOrderStepKind::Closure => WorkOrderStep::Closure,
                        kernel::WorkOrderStepKind::TakeBack => WorkOrderStep::TakeBack,
                    },
                });
            }
            Effect::LapseObserved { cause } => {
                lapse_cause = Some(match cause {
                    kernel::WorkOrderLapseKind::HolderClaimEnded => {
                        WorkOrderLapseCause::HolderClaimEnded
                    }
                    kernel::WorkOrderLapseKind::ItemEndedOutsideOrder => {
                        WorkOrderLapseCause::ItemEndedOutsideOrder
                    }
                });
            }
            Effect::InputRefused { reason } => refused = Some(*reason),
            Effect::SeverObserved { cause } => {
                sever_cause = Some(match cause {
                    kernel::WorkOrderSeverCauseKind::ExchangeWithdrawn => {
                        WorkOrderSeverCause::ExchangeWithdrawn
                    }
                    kernel::WorkOrderSeverCauseKind::PartySeatEnded => {
                        WorkOrderSeverCause::PartySeatEnded
                    }
                    kernel::WorkOrderSeverCauseKind::ExchangeProtocolClosed => {
                        WorkOrderSeverCause::ExchangeProtocolClosed
                    }
                });
            }
            Effect::InputInvalid { reason } => other = Some(LifecycleAnswer::Invalid(*reason)),
            Effect::FactsRequired { facts } => {
                other = Some(LifecycleAnswer::FactsRequired(*facts));
            }
            Effect::StandingClassified { standing } => {
                other = Some(LifecycleAnswer::Standing(match standing {
                    kernel::WorkOrderStandingKind::Current => WorkOrderStanding::Current,
                    kernel::WorkOrderStandingKind::OfferExpiredUnobserved => {
                        WorkOrderStanding::OfferExpiredUnobserved
                    }
                    kernel::WorkOrderStandingKind::HolderLapsedUnobserved => {
                        WorkOrderStanding::HolderLapsedUnobserved
                    }
                    kernel::WorkOrderStandingKind::ItemEndedUnobserved => {
                        WorkOrderStanding::ItemEndedUnobserved
                    }
                }));
            }
            Effect::CreateSubjectItem => subject.item.push(SubjectAct::Create),
            Effect::ClaimSubjectItem {
                expected_revision, ..
            } => subject.item.push(SubjectAct::Claim {
                expected_revision: *expected_revision,
            }),
            Effect::ReleaseSubjectItem { expected_revision } => {
                subject.item.push(SubjectAct::Release {
                    expected_revision: *expected_revision,
                });
            }
            // The item's own terminal close stops the attention bound to
            // it.
            Effect::CloseSubjectItemCompleted {
                expected_revision, ..
            } => {
                subject.item.push(SubjectAct::Close {
                    status: WorkStatus::Completed,
                    expected_revision: *expected_revision,
                });
                subject.stop_attention = true;
            }
            Effect::CloseSubjectItemFailed {
                expected_revision, ..
            } => {
                subject.item.push(SubjectAct::Close {
                    status: WorkStatus::Failed,
                    expected_revision: *expected_revision,
                });
                subject.stop_attention = true;
            }
            Effect::CloseSubjectItemCancelled {
                expected_revision, ..
            } => {
                subject.item.push(SubjectAct::Close {
                    status: WorkStatus::Cancelled,
                    expected_revision: *expected_revision,
                });
                subject.stop_attention = true;
            }
            Effect::StopSubjectAttention { .. } => subject.stop_attention = true,
        }
    }
    let acts_nothing = subject == SubjectActs::default() && sever_cause.is_none();
    match (moved, refused, other) {
        (Some(transition), refused, None) => Ok(LifecycleAnswer::Moved {
            transition,
            lapse_cause,
            sever_cause,
            refused,
            subject,
        }),
        // Only a move carries an act on the subject, or a sever's cause.
        (None, Some(refusal), None) if acts_nothing => Ok(LifecycleAnswer::Refused(refusal)),
        (None, None, Some(other)) if acts_nothing => Ok(other),
        shape => Err(WorkGraphError::Store(format!(
            "the work order lifecycle machine gave an answer of no known shape: {shape:?}"
        ))
        .into()),
    }
}

/// The service's typed refusal for a refusal of the kernel. `order` is the
/// stored order the input was made on, where there is one; `expected` is
/// the version the input stated.
pub(crate) fn refusal(
    refused: LifecycleRefusal,
    order_id: &WorkOrderId,
    order: Option<&WorkOrder>,
    expected: Option<u64>,
) -> WorkOrderError {
    let needs_order = |what: &str| -> WorkOrderError {
        WorkGraphError::Store(format!(
            "the work order lifecycle refused {order_id} as {what} and no order is stored"
        ))
        .into()
    };
    match refused {
        LifecycleRefusal::ActorRequired => WorkOrderRefusal::ActorRequired.into(),
        LifecycleRefusal::NotIntendedAcceptor => WorkOrderRefusal::NotIntendedAcceptor.into(),
        LifecycleRefusal::NotOfferer => WorkOrderRefusal::NotOfferer.into(),
        LifecycleRefusal::AuthorityNotLive => WorkOrderRefusal::AuthorityNotLive.into(),
        LifecycleRefusal::AuthorityFenceUnsupported => {
            WorkOrderRefusal::AuthorityFenceUnsupported.into()
        }
        LifecycleRefusal::CustodyStaysLocal => WorkOrderRefusal::CustodyStaysLocal.into(),
        LifecycleRefusal::OrderNotFound => WorkOrderRefusal::OrderNotFound {
            order_id: order_id.clone(),
        }
        .into(),
        LifecycleRefusal::CounterpartDecides => WorkOrderRefusal::CounterpartDecides {
            order_id: order_id.clone(),
        }
        .into(),
        LifecycleRefusal::StaleOrderVersion => match (order, expected) {
            (Some(order), Some(expected)) => WorkOrderRefusal::StaleOrderVersion {
                order_id: order_id.clone(),
                expected,
                current: order.version,
            }
            .into(),
            _ => needs_order("a stale version"),
        },
        LifecycleRefusal::OrderStateMismatch => match order {
            Some(order) => WorkOrderRefusal::OrderStateMismatch {
                order_id: order_id.clone(),
                state: order.state,
                version: order.version,
                holder: order.holder().cloned(),
            }
            .into(),
            None => needs_order("a state mismatch"),
        },
        LifecycleRefusal::OfferExpired => {
            match order.and_then(|order| order.terms.offer_expires_at) {
                Some(expired_at) => WorkOrderRefusal::OfferExpired {
                    order_id: order_id.clone(),
                    expired_at,
                }
                .into(),
                None => needs_order("an expired offer"),
            }
        }
    }
}

/// The service's typed refusal for the machine's refusal of an OFFER. No
/// order exists yet, so only the refusals that name none can be given.
pub(crate) fn offer_refusal(refused: LifecycleRefusal) -> WorkOrderError {
    match refused {
        LifecycleRefusal::ActorRequired => WorkOrderRefusal::ActorRequired.into(),
        LifecycleRefusal::AuthorityNotLive => WorkOrderRefusal::AuthorityNotLive.into(),
        LifecycleRefusal::AuthorityFenceUnsupported => {
            WorkOrderRefusal::AuthorityFenceUnsupported.into()
        }
        other => WorkGraphError::Store(format!(
            "the work order lifecycle refused an offer as {other:?}, which names an order"
        ))
        .into(),
    }
}

/// The machine's answer to an offer of a service that is bound to no
/// actor.
pub(crate) fn offer_by_nobody() -> WorkOrderError {
    let input = LifecycleInput::Offer {
        offerer_bound: false,
        offerer_kind: PartyKind::Principal,
        acceptor_is_offerer: false,
        now_utc_ms: 0,
        offer_expires_at_utc_ms: None,
        host_answers_installed: false,
        store_holds_steps: false,
        offerer_standing: StandingAnswer::NotAsked,
        acceptor_kind: PartyKind::Principal,
        acceptor_answer: AcceptorAnswer::NotAsked,
        acceptor_apply: ApplyAnswer::NotAsked,
        item_preconditions: ItemPreconditions::NotAsked,
    };
    match apply(&absent_state(), input) {
        Ok(LifecycleAnswer::Refused(refused)) => offer_refusal(refused),
        Ok(answer) => unexpected(&answer, "was bound to no actor"),
        Err(error) => error,
    }
}

/// The service's error for an input the kernel calls no input of an
/// order's lifecycle.
pub(crate) fn invalid(reason: LifecycleInvalid) -> WorkOrderError {
    match reason {
        LifecycleInvalid::OffererIsAcceptor => WorkGraphError::InvalidInput(
            "a work order has two different parties: the offerer cannot offer to itself"
                .to_string(),
        ),
        LifecycleInvalid::OfferTimeAlreadyOut => {
            WorkGraphError::InvalidInput("the offer's stated time has already run out".to_string())
        }
        LifecycleInvalid::OrderAlreadyOffered => WorkGraphError::InvalidTransition(
            "the work order input offer is not served on an existing order".to_string(),
        ),
        LifecycleInvalid::OfferStillStands => WorkGraphError::InvalidTransition(
            "an expiry is recorded only for an offer whose stated time has run out".to_string(),
        ),
        LifecycleInvalid::HolderStillHolds => WorkGraphError::InvalidTransition(
            "a lapse is recorded only for a holder that holds the subject item no longer"
                .to_string(),
        ),
        LifecycleInvalid::SuccessorNotOfferedByHolder => WorkGraphError::InvalidTransition(
            "a hand-over is recorded only for a successor order the holder offered".to_string(),
        ),
        LifecycleInvalid::NoPartyOfThisGraph => WorkGraphError::InvalidInput(
            "a work order has a party of this graph: the other side of an exchange cannot offer to the other side of an exchange".to_string(),
        ),
        LifecycleInvalid::NotTheHostsWithdrawal => WorkGraphError::InvalidTransition(
            "a host's sever is asked by the host, bound to no party, for the withdrawal of an exchange".to_string(),
        ),
    }
    .into()
}

/// An answer the service did not ask for at this point: a fault of the
/// shell, never an answer to a caller.
pub(crate) fn unexpected(answer: &LifecycleAnswer, at: &str) -> WorkOrderError {
    WorkGraphError::Store(format!(
        "the work order lifecycle answered {answer:?} where the order service {at}"
    ))
    .into()
}
