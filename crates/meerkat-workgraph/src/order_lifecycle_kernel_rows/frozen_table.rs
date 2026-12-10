//! The hand-written lifecycle table of a work order, FROZEN as it stood
//! when the order service stopped asking it.
//!
//! Until the service was switched onto the generated
//! `WorkOrderLifecycleMachine`, this table and its one pure function
//! ([`decide`]) were the place that answered which input is legal in which
//! state, and by whom. The machine answers that now, and no production
//! code reads this module. It is kept, test-only and unchanged, as the
//! REFERENCE of the differential rows: they ask this table and the
//! machine the same question over every combination and name each
//! difference with its reason (the acts no party makes, which the table
//! admitted on trust and the machine decides on the raw fact; a lapse of
//! an order held on the other side of an exchange). The table rows of
//! `order_service_tests` pin this reference itself.
//!
//! Do not change it to follow the machine: a change of the lifecycle is
//! made in the machine, and shows here as a named difference.

use chrono::{DateTime, Utc};

use crate::WorkGraphError;
use crate::order::{
    WorkOrder, WorkOrderError, WorkOrderInputKind, WorkOrderParty, WorkOrderRefusal, WorkOrderState,
};
use crate::order_lifecycle::WorkOrderTransition;

/// Who may make an input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkOrderBy {
    /// The order's offerer.
    Offerer,
    /// The order's intended acceptor.
    Acceptor,
    /// The order's offerer, or an operator of the host (a principal the
    /// host marked as one after it bound it) that is no party of the
    /// order: the two that may end an accepted order whose holder is gone.
    /// The mark adds nothing to a party: the order's acceptor, marked or
    /// not, is on the wrong side of such a row.
    OffererOrOperator,
    /// No party: a commit records it for what it observed, or for what
    /// another order's input did.
    NoParty,
}

/// One legal transition: `input`, made `by` that side, on an order in
/// `from`. The state it leaves and the step it takes follow from the input
/// ([`WorkOrderInputKind::resulting_state`], [`WorkOrderInputKind::step`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WorkOrderTransitionRow {
    pub(crate) input: WorkOrderInputKind,
    pub(crate) from: WorkOrderState,
    pub(crate) by: WorkOrderBy,
}

const fn row(
    input: WorkOrderInputKind,
    from: WorkOrderState,
    by: WorkOrderBy,
) -> WorkOrderTransitionRow {
    WorkOrderTransitionRow { input, from, by }
}

/// Every transition of an existing order that this build serves. An input
/// with no row is never admitted. (The offer creates an order and has no
/// row over one. The host's own sever of an exchange it withdraws is not
/// served yet.)
pub(crate) const WORK_ORDER_TRANSITIONS: &[WorkOrderTransitionRow] = &[
    // The intended acceptor decides an offer.
    row(
        WorkOrderInputKind::Accept,
        WorkOrderState::Offered,
        WorkOrderBy::Acceptor,
    ),
    row(
        WorkOrderInputKind::Decline,
        WorkOrderState::Offered,
        WorkOrderBy::Acceptor,
    ),
    // The offerer takes an undecided offer back, or replaces it.
    row(
        WorkOrderInputKind::Withdraw,
        WorkOrderState::Offered,
        WorkOrderBy::Offerer,
    ),
    row(
        WorkOrderInputKind::Supersede,
        WorkOrderState::Offered,
        WorkOrderBy::Offerer,
    ),
    // The holder closes what it accepted.
    row(
        WorkOrderInputKind::Close,
        WorkOrderState::Accepted,
        WorkOrderBy::Acceptor,
    ),
    // The offerer, or an operator of the host, ends an accepted order whose
    // holder is gone. Whether the holder is gone is not a fact of the
    // order: the caller establishes it (the host's answer, the item) after
    // this row admits who asks. Where the holder merely holds the item no
    // longer, the same asker's commit records the lapse row below.
    row(
        WorkOrderInputKind::Sever,
        WorkOrderState::Accepted,
        WorkOrderBy::OffererOrOperator,
    ),
    // What a commit records, by no party.
    row(
        WorkOrderInputKind::Expire,
        WorkOrderState::Offered,
        WorkOrderBy::NoParty,
    ),
    row(
        WorkOrderInputKind::HandOver,
        WorkOrderState::Accepted,
        WorkOrderBy::NoParty,
    ),
    row(
        WorkOrderInputKind::Lapse,
        WorkOrderState::Accepted,
        WorkOrderBy::NoParty,
    ),
];

/// One attempt at an input on an existing order.
#[derive(Debug, Clone, Copy)]
pub(crate) struct WorkOrderAttempt<'a> {
    /// The input.
    pub(crate) input: WorkOrderInputKind,
    /// The bound actor's party; `None` for an act of no party.
    pub(crate) actor: Option<&'a WorkOrderParty>,
    /// Whether the host marked the bound actor as an operator. Core
    /// cannot tell an operator from any other principal the host
    /// authenticated, so this is the host's mark and nothing derived. Read
    /// only by a row that admits one ([`WorkOrderBy::OffererOrOperator`]).
    pub(crate) operator: bool,
    /// The order version the caller read; `None` where the input states
    /// none (a replacement names the order it replaces, not a version, and
    /// an act of no party is not made against a version a party read).
    pub(crate) expected_version: Option<u64>,
    /// The store's time at the attempt.
    pub(crate) now: DateTime<Utc>,
}

/// What [`decide`] answers when it does not refuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkOrderVerdict {
    /// The input is legal now: commit it.
    Admitted(WorkOrderTransition),
    /// The input passed every check before the order's state and met an
    /// offer that has run out. The caller records the expiry as an act of
    /// no party (ask [`decide`] for `Expire`) and answers the input with
    /// [`WorkOrderRefusal::OfferExpired`]; the input's own key is not
    /// recorded.
    OfferExpired {
        /// When the offer ran out.
        expired_at: DateTime<Utc>,
    },
}

/// Decide one attempt on `order`: admit it, report an offer that has run
/// out, or refuse it.
///
/// The checks run in this order, and the first that fails answers:
///
/// 1. **The row.** An input with no row is an invalid transition.
/// 2. **The party.** For an input a party makes: an unbound attempt is
///    [`WorkOrderRefusal::ActorRequired`]; an actor that is neither party
///    of the order is answered exactly as for an order that does not exist
///    ([`WorkOrderRefusal::OrderNotFound`]); a party on the wrong side is
///    [`WorkOrderRefusal::NotIntendedAcceptor`] or
///    [`WorkOrderRefusal::NotOfferer`]. Parties are compared whole, pinned
///    seat or generation included. An act of no party must carry no actor.
///    One row admits an operator of the host that is no party of the
///    order ([`WorkOrderBy::OffererOrOperator`]); for every other row an
///    operator is no party like anyone else, and a principal the host did
///    not mark is a party or nobody for every row.
/// 3. **The version**, where the attempt states one:
///    [`WorkOrderRefusal::StaleOrderVersion`].
/// 4. **The state**: [`WorkOrderRefusal::OrderStateMismatch`], naming the
///    holder while the order is accepted.
/// 5. **The other side decides.** The offerer of an order whose acceptor
///    is the counterpart of an exchange cannot withdraw, replace, expire
///    or sever it on its own side:
///    [`WorkOrderRefusal::CounterpartDecides`].
/// 6. **The offer's time**, for an input of a party on an offer with a
///    local acceptor (an accept, a decline, a withdrawal): at or after
///    `terms.offer_expires_at` the verdict is
///    [`WorkOrderVerdict::OfferExpired`], whichever of the two parties
///    finds it. (An input that arrives through an exchange was decided on
///    the other side, which owns the expiry. A replacement observes none.)
///
/// So a caller that is no party learns nothing of the order, and only an
/// attempt that passed the party, the version and the state can observe an
/// expiry.
pub(crate) fn decide(
    order: &WorkOrder,
    attempt: &WorkOrderAttempt<'_>,
) -> Result<WorkOrderVerdict, WorkOrderError> {
    let Some(row) = WORK_ORDER_TRANSITIONS
        .iter()
        .find(|row| row.input == attempt.input)
    else {
        return Err(WorkGraphError::InvalidTransition(format!(
            "the work order input {} is not served on an existing order",
            attempt.input.as_str()
        ))
        .into());
    };

    match (row.by, attempt.actor) {
        (WorkOrderBy::NoParty, None) => {}
        (WorkOrderBy::NoParty, Some(_)) => {
            return Err(WorkGraphError::InvalidTransition(format!(
                "the work order input {} is recorded by a commit and is no party's to make",
                attempt.input.as_str()
            ))
            .into());
        }
        (WorkOrderBy::Offerer | WorkOrderBy::Acceptor | WorkOrderBy::OffererOrOperator, None) => {
            return Err(WorkOrderRefusal::ActorRequired.into());
        }
        (side, Some(actor)) => {
            let is_offerer = actor == &order.offerer;
            let is_acceptor = actor == &order.acceptor;
            // The mark counts for a principal that is NO party of the
            // order: it makes nobody into the offerer's stand-in, and it
            // does not move a party to the other side.
            let admitted_as_operator = side == WorkOrderBy::OffererOrOperator
                && attempt.operator
                && !is_offerer
                && !is_acceptor;
            if !is_offerer && !is_acceptor && !admitted_as_operator {
                return Err(WorkOrderRefusal::OrderNotFound {
                    order_id: order.id.clone(),
                }
                .into());
            }
            match side {
                WorkOrderBy::Acceptor if !is_acceptor => {
                    return Err(WorkOrderRefusal::NotIntendedAcceptor.into());
                }
                WorkOrderBy::Offerer if !is_offerer => {
                    return Err(WorkOrderRefusal::NotOfferer.into());
                }
                WorkOrderBy::OffererOrOperator if !is_offerer && !admitted_as_operator => {
                    return Err(WorkOrderRefusal::NotOfferer.into());
                }
                WorkOrderBy::Offerer
                | WorkOrderBy::Acceptor
                | WorkOrderBy::OffererOrOperator
                | WorkOrderBy::NoParty => {}
            }
        }
    }

    if let Some(expected) = attempt.expected_version
        && expected != order.version
    {
        return Err(WorkOrderRefusal::StaleOrderVersion {
            order_id: order.id.clone(),
            expected,
            current: order.version,
        }
        .into());
    }

    if order.state != row.from {
        return Err(WorkOrderRefusal::OrderStateMismatch {
            order_id: order.id.clone(),
            state: order.state,
            version: order.version,
            holder: order.holder().cloned(),
        }
        .into());
    }

    let decided_on_the_other_side = !order.acceptor.is_local();
    if decided_on_the_other_side
        && matches!(
            attempt.input,
            WorkOrderInputKind::Withdraw
                | WorkOrderInputKind::Supersede
                | WorkOrderInputKind::Expire
                | WorkOrderInputKind::Sever
        )
    {
        return Err(WorkOrderRefusal::CounterpartDecides {
            order_id: order.id.clone(),
        }
        .into());
    }

    if matches!(
        attempt.input,
        WorkOrderInputKind::Accept | WorkOrderInputKind::Decline | WorkOrderInputKind::Withdraw
    ) && !decided_on_the_other_side
        && let Some(expired_at) = order.terms.offer_expires_at
        && expired_at <= attempt.now
    {
        return Ok(WorkOrderVerdict::OfferExpired { expired_at });
    }

    let Some(step) = attempt.input.step().or_else(|| row.from.ending_step()) else {
        return Err(WorkGraphError::InvalidTransition(format!(
            "the work order input {} takes no step from {}",
            attempt.input.as_str(),
            row.from.as_str()
        ))
        .into());
    };
    Ok(WorkOrderVerdict::Admitted(WorkOrderTransition {
        to: attempt.input.resulting_state(),
        step,
    }))
}
