//! The differential rows of the work order lifecycle: the generated kernel
//! of `WorkOrderLifecycleMachine` against the hand-written decisions it
//! replaced, and against the order service that now asks it, over every
//! combination the machine's domains hold.
//!
//! The order service asks the kernel for every input and decides nothing
//! beside it (`order_lifecycle` is the shell). These rows keep the proof
//! that the switch changed no answer but the named ones, and pin the
//! service's answers and the questions it asks the host from now on.
//!
//! What is compared, and how:
//!
//! 1. **The lifecycle table** the service asked before the switch
//!    (`frozen_table::decide`, kept frozen and test-only: the party, the
//!    version, the state, the other side of an exchange, the offer's time)
//!    is called directly, for every state the kernel's invariants admit and
//!    every input, actor, operator mark, version and clock reading. Where it
//!    refuses, or reports an offer that ran out, the kernel must give that
//!    same answer for EVERY value of every later fact (the subject item, the
//!    item's own preconditions, the host's answers): the kernel is driven
//!    through that whole product.
//! 2. **The service against the kernel** (a party's standing with the
//!    host, the acceptor's answers, the holder's hold on the subject, the
//!    seat end): the service is called as callers reach it, through
//!    `offer_order` and `order_input` on the Memory store with a host whose
//!    answers the row states. Beside it the kernel is driven by the row
//!    itself as a shell would drive it: with no later fact, then with
//!    exactly the facts it asks for (`FactsRequired`), until it decides. The
//!    item's own preconditions, which the kernel asks for where they run,
//!    hold in these rows and ask the host nothing. The
//!    two decisions must be equal, and so must what each asked the host, in
//!    order: the service's shell reads exactly what the kernel names, in
//!    the kernel's order, and nothing else.
//! 3. **The pure predicates** (`holds_item`, `standing_at`) are called
//!    directly, at every instant around a lease and an offer's stated time.
//! 4. **What a move does to the subject item and its attention.** The
//!    kernel names each act as an effect, with the item revision it is
//!    applied at. In the rows through the service the same is read from
//!    what the commit did: the receipt's item revisions, the item as stored
//!    afterwards, and the attention binding the row put on the subject. The
//!    two must be equal, act for act.
//! 5. **Inputs that are wrong twice**, by an item precondition and for want
//!    of a host or of a store that can hold an answer: the item's own
//!    refusal answers, whatever kind of party stands on the other side, and
//!    the host is asked nothing. And by an item precondition and a wrong
//!    ANSWER of an installed host about the caller's own seat (gone, or
//!    replaced): at an accept and a closure the item's own refusal answers
//!    and the host is asked nothing; at an offer the offerer's own standing
//!    comes first, so the authority refusal answers, nothing of the item
//!    is told, and the host is asked the offerer's seat only.
//! 6. **A stored record that is no state of the machine** (a state and a
//!    version its invariants do not admit together): every input on it is
//!    a store fault that asks the host nothing and writes nothing; a read
//!    reads its state and version as stored and its standing as
//!    `not_classified`, never `current`.
//! 7. **An order has a party of this graph.** An offer by the other side
//!    of an exchange to the other side of an exchange is invalid input,
//!    asks the host nothing and writes nothing; the service before the
//!    kernel admitted it, a named difference by design. A
//!    stored order of that shape is no state of the machine, so no row
//!    drives one.
//!
//! A difference is never bent away and never silent. The kernel encodes the
//! intended behaviour of the order service; where the
//! frozen table differs, the difference is an EXPECTED DIFFERENCE: a
//! named class in a row below with the combinations it covers counted, both
//! answers stated and the reason, and the row fails when a class
//! gains or loses one combination, or when a difference of no named class
//! appears.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

/// The hand-written lifecycle table, frozen as the reference of these rows.
pub(crate) mod frozen_table;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};

use self::frozen_table::{WorkOrderAttempt, WorkOrderVerdict};
use crate::machine::WorkGraphMachine;
use crate::machines::work_order_lifecycle as kernel;
use crate::order::{
    OfferWorkOrderRequest, ProposedWorkItem, WORK_ORDER_PROTOCOL, WORK_ORDER_REFUSAL_CODES,
    WorkActor, WorkAuthorityBasis, WorkCounterpartPartyRef, WorkExchangeId, WorkMemberSeat,
    WorkOfferApplyFact, WorkOrder, WorkOrderCloseOutcome, WorkOrderDecision, WorkOrderDesignation,
    WorkOrderError, WorkOrderEvidenceRef, WorkOrderId, WorkOrderInput, WorkOrderInputKind,
    WorkOrderInputRequest, WorkOrderKind, WorkOrderLapseCause, WorkOrderOutcome, WorkOrderParent,
    WorkOrderParty, WorkOrderReason, WorkOrderReasonCode, WorkOrderReceipt, WorkOrderRefusal,
    WorkOrderSeverCause, WorkOrderStanding, WorkOrderState, WorkOrderStep, WorkOrderSubject,
    WorkOrderTerms, WorkSeatEndFact,
};
use crate::order_read::standing_at;
use crate::order_service::{WorkOrderHostAnswer, WorkOrderHostFacts, holds_item};
use crate::types::{
    AttentionDelegatedAuthority, AttentionProjectionPolicy, ClaimWorkItemRequest,
    CloseWorkItemRequest, CreateWorkItemRequest, GoalAttentionTarget, GoalBindExistingRequest,
    WorkAdmission, WorkAdmissionKey, WorkAttentionBindingId, WorkAttentionMode,
    WorkAttentionStatus, WorkItem, WorkItemId, WorkNamespace, WorkOwner, WorkOwnerKey, WorkStatus,
};
use crate::{MemoryWorkGraphStore, WorkGraphError, WorkGraphService, WorkGraphStore};

type Phase = kernel::WorkOrderLifecyclePhase;
type Kind = kernel::WorkOrderPartyKind;
type Relation = kernel::WorkOrderActorRelation;
type Standing = kernel::WorkOrderStandingAnswer;
type Item = kernel::WorkOrderSubjectItem;
type Claim = kernel::WorkOrderSubjectClaim;
type SeatEnd = kernel::WorkOrderSeatEndAnswer;
type Needed = kernel::WorkOrderFactsNeeded;
type Offered = kernel::WorkOrderOfferedSubject;
type CloseKind = kernel::WorkOrderCloseKind;
type Checks = kernel::WorkOrderItemPreconditions;
type KState = kernel::WorkOrderLifecycleMachineState;
type KInput = kernel::WorkOrderLifecycleInput;
type KEffect = kernel::WorkOrderLifecycleEffect;
type Authority = kernel::WorkOrderLifecycleMachineAuthority;

const REALM: &str = "realm-k";
const INCARNATION: &str = "0190a7c8-1111-4222-8333-444455556666";
/// The generation every member party of a row is pinned to, and the
/// generation of every exchange declaration a counterpart is pinned to.
const PINNED: u64 = 4;
/// The subject revision the direct rows pass to the kernel: no guard reads
/// it, it only passes into the item acts a move names.
const REVISION: u64 = 7;
/// The revision of a held subject item as the rows through the service
/// store it: created at 1, claimed at 2 (binding an attention to it does
/// not move it).
const HELD: u64 = 2;
/// The counts of the accept row.
const ACROSS: u64 = 360;
const ACCEPT_COUNTS: (u64, u64, u64, u64) = (338, 432, 436, 162);
const ACCEPTED_ELSEWHERE: u64 = 18;
const ACCEPTED_ASSIGNMENTS: u64 = 164;
const ACCEPTED_TRANSFERS: u64 = 156;
/// The counts of the closure row.
const CLOSED_ELSEWHERE: u64 = 2;
const CLOSED_HERE: u64 = 26;

fn ns() -> WorkNamespace {
    WorkNamespace::default()
}

// ---------------------------------------------------------------------
// One comparable answer for both sides.
// ---------------------------------------------------------------------

/// What one input is answered with: by the service (read from its result
/// and from the stored order) and by the kernel (read from its effects).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Verdict {
    /// The order moved: the state it is in, the step taken, the lapse cause
    /// where it lapsed, and the refusal the same input was answered with
    /// (an offer met past its time, a closure by a holder that holds no
    /// longer).
    Moved {
        to: WorkOrderState,
        step: WorkOrderStep,
        lapse: Option<WorkOrderLapseCause>,
        /// The cause where the move is a sever: the service's record of
        /// it against the cause the machine names.
        severed: Option<WorkOrderSeverCause>,
        refused: Option<&'static str>,
        /// What the move does to the subject item of this graph, in order.
        subject: Vec<Act>,
        /// Whether the move stops the attention bound to the subject item:
        /// by the order's own effect, or by the item's close.
        stops: bool,
    },
    /// Refused with this wire code; nothing moved.
    Refused(&'static str),
    /// No input of an order's lifecycle: invalid input or an invalid
    /// transition on the service's side.
    Invalid,
    /// The kernel asks for a fact (it has no counterpart in the service).
    Needs(Needed),
    /// A read's classification.
    Stands(WorkOrderStanding),
}

/// One act a move carries for the subject item, by its kind and the item
/// revision it is applied at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Act {
    Create,
    Claim(u64),
    Release(u64),
    Close(CloseKind, u64),
}

fn state_of(phase: Phase) -> WorkOrderState {
    match phase {
        Phase::Absent => panic!("no order moves to absent"),
        Phase::Offered => WorkOrderState::Offered,
        Phase::Accepted => WorkOrderState::Accepted,
        Phase::Declined => WorkOrderState::Declined,
        Phase::Withdrawn => WorkOrderState::Withdrawn,
        Phase::Superseded => WorkOrderState::Superseded,
        Phase::Expired => WorkOrderState::Expired,
        Phase::Closed => WorkOrderState::Closed,
        Phase::Lapsed => WorkOrderState::Lapsed,
        Phase::Severed => WorkOrderState::Severed,
    }
}

fn kernel_verdict(effects: &[KEffect]) -> Verdict {
    let mut moved = None;
    let mut lapse = None;
    let mut severed = None;
    let mut refused = None;
    let mut other = None;
    let mut subject = Vec::new();
    let mut stops = false;
    for effect in effects {
        match effect {
            KEffect::SeverObserved { cause } => {
                severed = Some(match cause {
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
            KEffect::CreateSubjectItem => subject.push(Act::Create),
            KEffect::ClaimSubjectItem {
                expected_revision, ..
            } => subject.push(Act::Claim(*expected_revision)),
            KEffect::ReleaseSubjectItem { expected_revision } => {
                subject.push(Act::Release(*expected_revision));
            }
            // The item's own close stops the attention bound to it.
            KEffect::CloseSubjectItemCompleted {
                expected_revision, ..
            } => {
                subject.push(Act::Close(CloseKind::Completed, *expected_revision));
                stops = true;
            }
            KEffect::CloseSubjectItemFailed {
                expected_revision, ..
            } => {
                subject.push(Act::Close(CloseKind::Failed, *expected_revision));
                stops = true;
            }
            KEffect::CloseSubjectItemCancelled {
                expected_revision, ..
            } => {
                subject.push(Act::Close(CloseKind::Cancelled, *expected_revision));
                stops = true;
            }
            KEffect::StopSubjectAttention { .. } => stops = true,
            KEffect::OrderMoved { to, step, .. } => {
                let step = match step {
                    kernel::WorkOrderStepKind::Offer => WorkOrderStep::Offer,
                    kernel::WorkOrderStepKind::Decision => WorkOrderStep::Decision,
                    kernel::WorkOrderStepKind::Closure => WorkOrderStep::Closure,
                    kernel::WorkOrderStepKind::TakeBack => WorkOrderStep::TakeBack,
                };
                moved = Some((state_of(*to), step));
            }
            KEffect::LapseObserved { cause } => {
                lapse = Some(match cause {
                    kernel::WorkOrderLapseKind::HolderClaimEnded => {
                        WorkOrderLapseCause::HolderClaimEnded
                    }
                    kernel::WorkOrderLapseKind::ItemEndedOutsideOrder => {
                        WorkOrderLapseCause::ItemEndedOutsideOrder
                    }
                });
            }
            KEffect::InputRefused { reason } => refused = Some(reason.code()),
            KEffect::InputInvalid { .. } => other = Some(Verdict::Invalid),
            KEffect::FactsRequired { facts } => other = Some(Verdict::Needs(*facts)),
            KEffect::StandingClassified { standing } => {
                other = Some(Verdict::Stands(match standing {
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
        }
    }
    match (moved, refused, other) {
        (Some((to, step)), refused, None) => Verdict::Moved {
            to,
            step,
            lapse,
            severed,
            refused,
            subject,
            stops,
        },
        (None, Some(code), None) if subject.is_empty() && !stops && severed.is_none() => {
            Verdict::Refused(code)
        }
        (None, None, Some(other)) if subject.is_empty() && !stops && severed.is_none() => other,
        shape => panic!("the kernel answered {shape:?}: {effects:?}"),
    }
}

/// One order's kernel, asked without being moved: a move is undone before
/// the next question, so one probe answers a whole product of inputs.
struct Probe {
    state: KState,
    authority: Authority,
}

impl Probe {
    fn at(state: KState) -> Self {
        let authority =
            Authority::recover_from_state(state.clone()).expect("a state the invariants admit");
        Self { state, authority }
    }

    fn ask(&mut self, input: KInput) -> Verdict {
        let transition =
            kernel::WorkOrderLifecycleMachineMutator::apply(&mut self.authority, input)
                .expect("every input resolves to an explicit typed transition");
        let verdict = kernel_verdict(transition.effects());
        if matches!(verdict, Verdict::Moved { .. }) {
            self.authority = Authority::recover_from_state(self.state.clone())
                .expect("a state the invariants admit");
        }
        verdict
    }
}

// ---------------------------------------------------------------------
// The cast: one party of each kind on each side.
// ---------------------------------------------------------------------

fn seat(generation: u64) -> WorkMemberSeat {
    WorkMemberSeat::new(INCARNATION.parse().unwrap(), generation)
}

fn member_key(who: &str) -> WorkOwnerKey {
    WorkOwnerKey::mob_agent("alpha", who).unwrap()
}

fn principal_key(who: &str) -> WorkOwnerKey {
    WorkOwnerKey::principal(who).unwrap()
}

fn exchange_of(who: &str) -> WorkExchangeId {
    WorkExchangeId::new(format!("ex-{who}")).unwrap()
}

fn party_ref(who: &str) -> WorkCounterpartPartyRef {
    WorkCounterpartPartyRef::new(format!("peer-{who}")).unwrap()
}

/// The owner key of `who` as a party of `kind`; none for a counterpart.
fn key_of(kind: Kind, who: &str) -> Option<WorkOwnerKey> {
    match kind {
        Kind::Principal => Some(principal_key(who)),
        Kind::Member => Some(member_key(who)),
        Kind::Counterpart => None,
    }
}

fn actor(kind: Kind, who: &str) -> WorkActor {
    match kind {
        Kind::Principal => WorkActor::host_principal(principal_key(who)).unwrap(),
        Kind::Member => WorkActor::mob_member(member_key(who), seat(PINNED)).unwrap(),
        Kind::Counterpart => WorkActor::counterpart(exchange_of(who), PINNED, party_ref(who)),
    }
}

fn party(kind: Kind, who: &str) -> WorkOrderParty {
    actor(kind, who).party().clone()
}

fn designation(kind: Kind, who: &str) -> WorkOrderDesignation {
    party(kind, who).designation()
}

fn kind_of(party: &WorkOrderParty) -> Kind {
    match (party.is_local(), party.seat()) {
        (false, _) => Kind::Counterpart,
        (true, Some(_)) => Kind::Member,
        (true, None) => Kind::Principal,
    }
}

fn at_ms(ms: u64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(i64::try_from(ms).unwrap()).unwrap()
}

fn ms_of(at: DateTime<Utc>) -> u64 {
    u64::try_from(at.timestamp_millis()).unwrap()
}

fn version_of(phase: Phase) -> u64 {
    match phase {
        Phase::Absent => 0,
        Phase::Offered => 1,
        Phase::Accepted
        | Phase::Declined
        | Phase::Withdrawn
        | Phase::Superseded
        | Phase::Expired => 2,
        Phase::Closed | Phase::Lapsed | Phase::Severed => 3,
    }
}

fn kernel_state(phase: Phase, offerer: Kind, acceptor: Kind, expires: Option<u64>) -> KState {
    KState {
        lifecycle_phase: phase,
        version: version_of(phase),
        offer_expires_at_utc_ms: expires,
        offerer_kind: offerer,
        acceptor_kind: acceptor,
        // The rows that build their states here walk orders that hold no
        // request to take an offer back (the frozen table knows none); the
        // request row builds its halves itself (`requested_half`).
        take_back_requested: false,
    }
}

/// The stored order a kernel state is the lifecycle of: `offerer` offered
/// to `acceptor`, with the stated offer time and the subject given.
fn record(state: &KState, subject: WorkOrderSubject) -> WorkOrder {
    let offerer = actor(state.offerer_kind, "offerer");
    let created = at_ms(0);
    WorkOrder {
        id: WorkOrderId::new("order-1").unwrap(),
        realm_id: REALM.to_string(),
        namespace: ns(),
        protocol: WORK_ORDER_PROTOCOL,
        version: state.version,
        kind: WorkOrderKind::Assign,
        offerer: offerer.party().clone(),
        acceptor: party(state.acceptor_kind, "acceptor"),
        subject,
        parent: None,
        terms: match state.offer_expires_at_utc_ms {
            Some(ms) => WorkOrderTerms::default().with_offer_expires_at(at_ms(ms)),
            None => WorkOrderTerms::default(),
        },
        state: state_of(state.lifecycle_phase),
        closure: None,
        supersedes: None,
        superseded_by: None,
        counterpart_order: None,
        decisions: vec![WorkOrderDecision {
            step: WorkOrderStep::Offer,
            input: WorkOrderInputKind::Offer,
            actor: Some(offerer.record()),
            authority: WorkAuthorityBasis::NamespaceGrant {
                realm_id: REALM.to_string(),
                namespace: ns(),
            },
            identity: Some(WorkAdmission {
                key: WorkAdmissionKey::new("offer-key").unwrap(),
                request_digest: format!("v1:sha256:{}", "a".repeat(64)),
            }),
            order_version: 1,
            item_revision_before: None,
            item_revision_after: None,
            reason: None,
            lapse_cause: None,
            sever_cause: None,
            at: created,
        }],
        created_at: created,
        updated_at: created,
        terminal_at: None,
    }
}

fn proposed() -> WorkOrderSubject {
    WorkOrderSubject::Proposed(ProposedWorkItem::new("write the report"))
}

/// Every state the kernel's invariants admit, with each of `instants` as
/// the offer's stated time.
fn every_state(instants: &[Option<u64>]) -> Vec<KState> {
    let mut states = Vec::new();
    for phase in Phase::ALL {
        for offerer in Kind::ALL {
            for acceptor in Kind::ALL {
                for expires in instants {
                    let state = kernel_state(phase, offerer, acceptor, *expires);
                    if Authority::recover_from_state(state.clone()).is_ok() {
                        states.push(state);
                    }
                }
            }
        }
    }
    states
}

// ---------------------------------------------------------------------
// Row 1: the lifecycle table against the kernel, directly.
// ---------------------------------------------------------------------

/// The clock reading of the direct rows, and the instants around it: none,
/// before it, at it and after it.
const NOW: u64 = 2;
const INSTANTS: [Option<u64>; 4] = [None, Some(1), Some(2), Some(3)];

/// What the lifecycle table answers one attempt with.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Table {
    Admitted(WorkOrderState, WorkOrderStep),
    OfferExpired,
    Refused(&'static str),
    Invalid,
}

fn table(
    order: &WorkOrder,
    input: WorkOrderInputKind,
    actor: Option<&WorkOrderParty>,
    operator: bool,
    expected_version: Option<u64>,
) -> Table {
    let attempt = WorkOrderAttempt {
        input,
        actor,
        operator,
        expected_version,
        now: at_ms(NOW),
    };
    match frozen_table::decide(order, &attempt) {
        Ok(WorkOrderVerdict::Admitted(transition)) => {
            Table::Admitted(transition.to, transition.step)
        }
        Ok(WorkOrderVerdict::OfferExpired { expired_at }) => {
            assert_eq!(Some(expired_at), order.terms.offer_expires_at);
            // The service then records the expiry as an act of no party,
            // through the same table.
            let expire = WorkOrderAttempt {
                input: WorkOrderInputKind::Expire,
                actor: None,
                operator: false,
                expected_version: None,
                now: at_ms(NOW),
            };
            match frozen_table::decide(order, &expire) {
                Ok(WorkOrderVerdict::Admitted(transition)) => {
                    assert_eq!(
                        (transition.to, transition.step),
                        (WorkOrderState::Expired, WorkOrderStep::Decision)
                    );
                }
                other => panic!("the table reported an expiry it does not record: {other:?}"),
            }
            Table::OfferExpired
        }
        Err(WorkOrderError::Refused(refusal)) => Table::Refused(refusal.code()),
        Err(WorkOrderError::Graph(
            WorkGraphError::InvalidInput(_) | WorkGraphError::InvalidTransition(_),
        )) => Table::Invalid,
        Err(other) => panic!("the table answered {other:?}"),
    }
}

/// The codes only the table gives: an answer of the service's later stages
/// is never one of them.
const TABLE_ONLY: [&str; 7] = [
    "actor_required",
    "order_not_found",
    "not_intended_acceptor",
    "not_offerer",
    "stale_order_version",
    "counterpart_decides",
    "offer_expired",
];

/// Whether the kernel, asked with no later fact, answers as the table does.
fn table_agrees(table: &Table, kernel: &Verdict) -> bool {
    match (table, kernel) {
        (Table::Refused(code), Verdict::Refused(answer)) => code == answer,
        (Table::Invalid, Verdict::Invalid) => true,
        (
            Table::OfferExpired,
            Verdict::Moved {
                to: WorkOrderState::Expired,
                step: WorkOrderStep::Decision,
                lapse: None,
                refused: Some("offer_expired"),
                ..
            },
        ) => true,
        // Admitted: the kernel moves the order the same way, or asks for
        // the first fact of a later stage.
        (
            Table::Admitted(to, step),
            Verdict::Moved {
                to: moved,
                step: taken,
                lapse: None,
                refused: None,
                ..
            },
        ) => to == moved && step == taken,
        (Table::Admitted(..), Verdict::Needs(_)) => true,
        _ => false,
    }
}

/// The count of what a direct row compared.
#[derive(Debug, Default, PartialEq, Eq)]
struct Tally {
    /// Attempts the table and the kernel were both asked.
    attempts: u64,
    /// Of those, the attempts the table refused, called invalid or met
    /// with an expired offer.
    settled_by_the_table: u64,
    /// Kernel answers over the later facts of such attempts, each equal to
    /// the kernel's answer with no later fact.
    later_facts_that_change_nothing: u64,
    /// Kernel answers over the later facts of attempts the table admitted.
    later_facts_of_admitted_attempts: u64,
}

/// The later facts of an accept: the item's own preconditions, the host,
/// the store's hold, the two standings.
fn accept_inputs(actor: Relation, expected_version: u64) -> Vec<KInput> {
    let mut inputs = Vec::new();
    for host_answers_installed in [true, false] {
        for store_holds_steps in [true, false] {
            for acceptor_standing in Standing::ALL {
                for offerer_standing in Standing::ALL {
                    for offered_subject in Offered::ALL {
                        for item_preconditions in Checks::ALL {
                            inputs.push(KInput::Accept {
                                actor,
                                expected_version,
                                now_utc_ms: NOW,
                                host_answers_installed,
                                store_holds_steps,
                                acceptor_standing,
                                offerer_standing,
                                offered_subject,
                                subject_revision: REVISION,
                                item_preconditions,
                            });
                        }
                    }
                }
            }
        }
    }
    inputs
}

fn close_inputs(actor: Relation, expected_version: u64) -> Vec<KInput> {
    let mut inputs = Vec::new();
    for subject_item in Item::ALL {
        for subject_claim in Claim::ALL {
            for claim_lease_expires_at_utc_ms in INSTANTS {
                for host_answers_installed in [true, false] {
                    for store_holds_steps in [true, false] {
                        for holder_standing in Standing::ALL {
                            for outcome in CloseKind::ALL {
                                for item_preconditions in Checks::ALL {
                                    inputs.push(KInput::Close {
                                        actor,
                                        expected_version,
                                        now_utc_ms: NOW,
                                        subject_item,
                                        subject_claim,
                                        claim_lease_expires_at_utc_ms,
                                        host_answers_installed,
                                        store_holds_steps,
                                        holder_standing,
                                        outcome,
                                        subject_revision: REVISION,
                                        item_preconditions,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    inputs
}

fn sever_inputs(
    actor: Relation,
    actor_kind: Kind,
    operator_mark: bool,
    expected_version: u64,
) -> Vec<KInput> {
    let mut inputs = Vec::new();
    for subject_item in Item::ALL {
        for subject_claim in Claim::ALL {
            for claim_lease_expires_at_utc_ms in INSTANTS {
                for host_answers_installed in [true, false] {
                    for store_holds_steps in [true, false] {
                        for holder_seat_end in SeatEnd::ALL {
                            for asker_standing in Standing::ALL {
                                inputs.push(KInput::Sever {
                                    actor,
                                    actor_kind,
                                    operator_mark,
                                    expected_version,
                                    now_utc_ms: NOW,
                                    subject_item,
                                    subject_claim,
                                    claim_lease_expires_at_utc_ms,
                                    host_answers_installed,
                                    store_holds_steps,
                                    holder_seat_end,
                                    asker_standing,
                                    subject_revision: REVISION,
                                });
                            }
                        }
                    }
                }
            }
        }
    }
    inputs
}

/// Whether `input` carries no later fact: nothing read, nothing asked, a
/// host that answers and a store that holds.
fn no_later_fact(input: &KInput) -> bool {
    match input {
        KInput::Accept {
            host_answers_installed,
            store_holds_steps,
            acceptor_standing,
            offerer_standing,
            item_preconditions,
            ..
        } => {
            *host_answers_installed
                && *store_holds_steps
                && *acceptor_standing == Standing::NotAsked
                && *offerer_standing == Standing::NotAsked
                && *item_preconditions == Checks::NotAsked
        }
        KInput::Close {
            subject_item,
            subject_claim,
            claim_lease_expires_at_utc_ms,
            host_answers_installed,
            store_holds_steps,
            holder_standing,
            item_preconditions,
            ..
        } => {
            *host_answers_installed
                && *store_holds_steps
                && *subject_item == Item::NotRead
                && *subject_claim == Claim::NoClaim
                && claim_lease_expires_at_utc_ms.is_none()
                && *holder_standing == Standing::NotAsked
                && *item_preconditions == Checks::NotAsked
        }
        KInput::Sever {
            subject_item,
            subject_claim,
            claim_lease_expires_at_utc_ms,
            host_answers_installed,
            store_holds_steps,
            holder_seat_end,
            asker_standing,
            ..
        } => {
            *host_answers_installed
                && *store_holds_steps
                && *subject_item == Item::NotRead
                && *subject_claim == Claim::NoClaim
                && claim_lease_expires_at_utc_ms.is_none()
                && *holder_seat_end == SeatEnd::NotAsked
                && *asker_standing == Standing::NotAsked
        }
        _ => true,
    }
}

/// What the kernel answers a sever by the acceptor on the other side of an
/// exchange, by this row's own reading of the facts the input carries: the
/// version, then the phase, then a host that answers, a store that holds
/// and the acceptor's own standing; on the pinned standing an accepted
/// sending half ends severed for its holder's ended seat, with no act on
/// an item. No fact of the subject or of a seat end is read.
fn mirrored_sever(state: &KState, input: &KInput) -> Verdict {
    let KInput::Sever {
        expected_version,
        host_answers_installed,
        store_holds_steps,
        asker_standing,
        ..
    } = input
    else {
        panic!("{input:?} is no sever");
    };
    if *expected_version != state.version {
        return Verdict::Refused("stale_order_version");
    }
    if state.lifecycle_phase != Phase::Accepted {
        return Verdict::Refused("order_state_mismatch");
    }
    if !host_answers_installed {
        return Verdict::Refused("authority_not_live");
    }
    if !store_holds_steps {
        return Verdict::Refused("authority_fence_unsupported");
    }
    match asker_standing {
        Standing::NotAsked => Verdict::Needs(Needed::AskerStanding),
        Standing::Pinned => Verdict::Moved {
            to: WorkOrderState::Severed,
            step: WorkOrderStep::Closure,
            lapse: None,
            severed: Some(WorkOrderSeverCause::PartySeatEnded),
            refused: None,
            subject: Vec::new(),
            stops: false,
        },
        Standing::NoAnswer | Standing::Other => Verdict::Refused("authority_not_live"),
    }
}

/// Compare one attempt: the table's answer with the kernel's over `inputs`,
/// the whole product of the attempt's later facts (one input for an input
/// that has none).
fn compare_attempt(
    probe: &mut Probe,
    table: &Table,
    inputs: Vec<KInput>,
    what: &dyn Fn() -> String,
    tally: &mut Tally,
) {
    let first = inputs
        .iter()
        .find(|input| no_later_fact(input))
        .expect("the product holds the input with no later fact")
        .clone();
    let unread = probe.ask(first);
    assert!(
        table_agrees(table, &unread),
        "{}: the table answers {table:?}, the kernel {unread:?}",
        what()
    );
    tally.attempts += 1;
    let admitted = matches!(table, Table::Admitted(..));
    if !admitted {
        tally.settled_by_the_table += 1;
    }
    for input in inputs {
        let answer = probe.ask(input.clone());
        if admitted {
            tally.later_facts_of_admitted_attempts += 1;
            // Whatever the later facts are, the answer is one of a later
            // stage: never a refusal that only the table gives.
            if let Verdict::Refused(code) = &answer {
                assert!(
                    !TABLE_ONLY.contains(code),
                    "{}: admitted by the table, and {input:?} is answered {answer:?}",
                    what()
                );
            }
        } else {
            tally.later_facts_that_change_nothing += 1;
            assert_eq!(
                answer,
                unread,
                "{}: settled by the table, and {input:?} changes the answer",
                what()
            );
        }
    }
}

/// The operator fold of the service, read from the service itself: whether
/// a service bound to an actor of each kind, marked or not, is an operator
/// of work orders.
fn service_operator_fold() -> BTreeMap<(Kind, bool), bool> {
    let mut fold = BTreeMap::new();
    for kind in Kind::ALL {
        for mark in [false, true] {
            let store: Arc<dyn WorkGraphStore> = Arc::new(MemoryWorkGraphStore::new());
            let mut service =
                WorkGraphService::with_scope(store, REALM, ns()).bound_to(actor(kind, "stranger"));
            if mark {
                service = service.as_order_operator();
            }
            fold.insert((kind, mark), service.is_order_operator());
        }
    }
    // An unbound service is no operator, marked or not.
    let store: Arc<dyn WorkGraphStore> = Arc::new(MemoryWorkGraphStore::new());
    assert!(
        !WorkGraphService::with_scope(store, REALM, ns())
            .as_order_operator()
            .is_order_operator()
    );
    fold
}

fn versions_around(version: u64) -> Vec<u64> {
    vec![version - 1, version, version + 1]
}

#[test]
fn every_kernel_refusal_is_the_service_s_wire_code_of_that_name() {
    for refusal in kernel::WorkOrderLifecycleRefusal::ALL {
        assert!(
            WORK_ORDER_REFUSAL_CODES.contains(&refusal.code()),
            "{refusal:?} is no wire code of the order service"
        );
    }
    let named = |refusal: WorkOrderRefusal| refusal.code();
    let id = || WorkOrderId::new("order-1").unwrap();
    use kernel::WorkOrderLifecycleRefusal as K;
    for (kernel_code, service_code) in [
        (K::ActorRequired, named(WorkOrderRefusal::ActorRequired)),
        (
            K::NotIntendedAcceptor,
            named(WorkOrderRefusal::NotIntendedAcceptor),
        ),
        (K::NotOfferer, named(WorkOrderRefusal::NotOfferer)),
        (
            K::StaleOrderVersion,
            named(WorkOrderRefusal::StaleOrderVersion {
                order_id: id(),
                expected: 1,
                current: 2,
            }),
        ),
        (
            K::OrderStateMismatch,
            named(WorkOrderRefusal::OrderStateMismatch {
                order_id: id(),
                state: WorkOrderState::Closed,
                version: 3,
                holder: None,
            }),
        ),
        (
            K::OfferExpired,
            named(WorkOrderRefusal::OfferExpired {
                order_id: id(),
                expired_at: at_ms(1),
            }),
        ),
        (
            K::AuthorityNotLive,
            named(WorkOrderRefusal::AuthorityNotLive),
        ),
        (
            K::AuthorityFenceUnsupported,
            named(WorkOrderRefusal::AuthorityFenceUnsupported),
        ),
        (
            K::CounterpartDecides,
            named(WorkOrderRefusal::CounterpartDecides { order_id: id() }),
        ),
        (
            K::OrderNotFound,
            named(WorkOrderRefusal::OrderNotFound { order_id: id() }),
        ),
    ] {
        assert_eq!(kernel_code.code(), service_code);
    }
}

#[test]
fn the_lifecycle_table_and_the_kernel_decide_alike_for_every_input_of_a_party() {
    let fold = service_operator_fold();
    let mut tally = Tally::default();
    let mut states = 0_u64;
    // The one expected difference of this row: attempts and kernel answers.
    let mut mirrored_severs = (0_u64, 0_u64);
    let mut mirrored_moves = 0_u64;
    // A second expected difference: the offerer's requests to take an offer
    // back from the other side.
    let mut take_back_requests = 0_u64;
    for state in every_state(&INSTANTS) {
        if state.lifecycle_phase == Phase::Absent {
            // No stored order: the service answers before the table (row
            // `an_order_that_does_not_exist_is_answered_alike`).
            continue;
        }
        states += 1;
        let order = record(&state, proposed());
        let offerer = order.offerer.clone();
        let acceptor = order.acceptor.clone();
        let mut probe = Probe::at(state.clone());
        let party_of = |relation: Relation, stranger: &WorkOrderParty| match relation {
            Relation::Unbound => None,
            Relation::Offerer => Some(offerer.clone()),
            Relation::Acceptor => Some(acceptor.clone()),
            Relation::Neither => Some(stranger.clone()),
        };
        let plain_stranger = party(Kind::Principal, "stranger");

        for relation in Relation::ALL {
            let by = party_of(relation, &plain_stranger);

            // Supersede names no version.
            let answer = table(
                &order,
                WorkOrderInputKind::Supersede,
                by.as_ref(),
                false,
                None,
            );
            compare_attempt(
                &mut probe,
                &answer,
                vec![KInput::Supersede { actor: relation }],
                &|| format!("supersede by {relation:?} on {state:?}"),
                &mut tally,
            );

            for expected_version in versions_around(state.version) {
                let expected = Some(expected_version);
                let answer = table(
                    &order,
                    WorkOrderInputKind::Accept,
                    by.as_ref(),
                    false,
                    expected,
                );
                compare_attempt(
                    &mut probe,
                    &answer,
                    accept_inputs(relation, expected_version),
                    &|| format!("accept by {relation:?} at {expected_version} on {state:?}"),
                    &mut tally,
                );
                let answer = table(
                    &order,
                    WorkOrderInputKind::Decline,
                    by.as_ref(),
                    false,
                    expected,
                );
                compare_attempt(
                    &mut probe,
                    &answer,
                    vec![KInput::Decline {
                        actor: relation,
                        expected_version,
                        now_utc_ms: NOW,
                    }],
                    &|| format!("decline by {relation:?} at {expected_version} on {state:?}"),
                    &mut tally,
                );
                let answer = table(
                    &order,
                    WorkOrderInputKind::Withdraw,
                    by.as_ref(),
                    false,
                    expected,
                );
                let withdraw = KInput::Withdraw {
                    actor: relation,
                    expected_version,
                    now_utc_ms: NOW,
                };
                // EXPECTED DIFFERENCE, taking an offer back across an
                // exchange: the table answers the offerer's withdraw of an
                // offer the other side decides `counterpart_decides`. The
                // kernel admits the first such withdraw, at the version
                // read, as a request: a step of its own that ends nothing,
                // with no act on an item. The attempt leaves the table's
                // tally and is counted here.
                if relation == Relation::Offerer
                    && state.lifecycle_phase == Phase::Offered
                    && state.acceptor_kind == Kind::Counterpart
                    && expected_version == state.version
                {
                    assert_eq!(answer, Table::Refused("counterpart_decides"));
                    assert_eq!(
                        probe.ask(withdraw),
                        Verdict::Moved {
                            to: WorkOrderState::Offered,
                            step: WorkOrderStep::TakeBack,
                            lapse: None,
                            severed: None,
                            refused: None,
                            subject: Vec::new(),
                            stops: false,
                        },
                        "withdraw by the offerer at {expected_version} on {state:?}"
                    );
                    take_back_requests += 1;
                } else {
                    compare_attempt(
                        &mut probe,
                        &answer,
                        vec![withdraw],
                        &|| format!("withdraw by {relation:?} at {expected_version} on {state:?}"),
                        &mut tally,
                    );
                }
                let answer = table(
                    &order,
                    WorkOrderInputKind::Close,
                    by.as_ref(),
                    false,
                    expected,
                );
                compare_attempt(
                    &mut probe,
                    &answer,
                    close_inputs(relation, expected_version),
                    &|| format!("close by {relation:?} at {expected_version} on {state:?}"),
                    &mut tally,
                );

                // Sever: the actor's kind and the host's mark, as the
                // service folds them. A party's kind is its party's kind.
                let kinds: Vec<Kind> = match relation {
                    Relation::Offerer => vec![state.offerer_kind],
                    Relation::Acceptor => vec![state.acceptor_kind],
                    Relation::Unbound | Relation::Neither => Kind::ALL.to_vec(),
                };
                for actor_kind in kinds {
                    let stranger = party(actor_kind, "stranger");
                    let by = party_of(relation, &stranger);
                    for operator_mark in [false, true] {
                        let operator =
                            relation != Relation::Unbound && fold[&(actor_kind, operator_mark)];
                        let answer = table(
                            &order,
                            WorkOrderInputKind::Sever,
                            by.as_ref(),
                            operator,
                            expected,
                        );
                        // EXPECTED DIFFERENCE, by design, for the
                        // typed way back across an exchange: the table
                        // answers every acceptor's sever `not_offerer`. The
                        // kernel lets the acceptor on the other side of an
                        // exchange report that its holder's seat ended: an
                        // accepted sending half ends severed, on that
                        // party's own standing, as its decline or closure
                        // would end it. An acceptor of this graph is
                        // answered `not_offerer` by both, below.
                        if relation == Relation::Acceptor
                            && state.acceptor_kind == Kind::Counterpart
                        {
                            assert_eq!(answer, Table::Refused("not_offerer"));
                            mirrored_severs.0 += 1;
                            for input in
                                sever_inputs(relation, actor_kind, operator_mark, expected_version)
                            {
                                let expected = mirrored_sever(&state, &input);
                                assert_eq!(
                                    probe.ask(input.clone()),
                                    expected,
                                    "{input:?} on {state:?}"
                                );
                                mirrored_severs.1 += 1;
                                if matches!(expected, Verdict::Moved { .. }) {
                                    mirrored_moves += 1;
                                }
                            }
                            continue;
                        }
                        compare_attempt(
                            &mut probe,
                            &answer,
                            sever_inputs(relation, actor_kind, operator_mark, expected_version),
                            &|| {
                                format!(
                                    "sever by {relation:?} ({actor_kind:?}, mark {operator_mark}) at {expected_version} on {state:?}"
                                )
                            },
                            &mut tally,
                        );
                    }
                }
            }
        }
    }
    // Every state the invariants admit but the absent ones: 242.
    assert_eq!(states, 242);
    assert_eq!(
        tally,
        Tally {
            attempts: 23_952,
            settled_by_the_table: 23_772,
            later_facts_that_change_nothing: 48_705_080,
            later_facts_of_admitted_attempts: 373_816,
        },
        "the counts of this row"
    );
    // The expected difference: the severs by an acceptor on the other side
    // (attempts, kernel answers), and of those answers the moves of an
    // accepted sending half.
    assert_eq!(
        (mirrored_severs, mirrored_moves),
        ((240, 737_280), 3_072),
        "severs by the acceptor on the other side of an exchange"
    );
    // The second expected difference, counted: one request for each offered
    // order of the other side (two kinds of offerer, each stated time of
    // the row's states), at the version it stands at.
    assert_eq!(
        take_back_requests, TAKE_BACK_REQUESTS,
        "requests to take an offer back from the other side"
    );
}

/// The offered orders whose acceptor is on the other side of an exchange,
/// among the states the sweep walks: each takes one request.
const TAKE_BACK_REQUESTS: u64 = 8;

/// An expected difference between the table and the kernel on an act no
/// party makes: the class it is of, counted.
fn note(classes: &mut BTreeMap<&'static str, u64>, class: &'static str) {
    *classes.entry(class).or_default() += 1;
}

#[test]
fn the_lifecycle_table_and_the_kernel_on_the_acts_no_party_makes() {
    let mut agreed = 0_u64;
    let mut classes: BTreeMap<&'static str, u64> = BTreeMap::new();
    let mut offers = 0_u64;
    for state in every_state(&INSTANTS) {
        if state.lifecycle_phase == Phase::Absent {
            continue;
        }
        let order = record(&state, proposed());
        let mut probe = Probe::at(state.clone());
        let by_no_party = |input: WorkOrderInputKind| table(&order, input, None, false, None);

        // An offer creates an order: on an existing one the table has no
        // row for it, whatever the offer says.
        assert_eq!(by_no_party(WorkOrderInputKind::Offer), Table::Invalid);
        for offerer_bound in [false, true] {
            for offerer_kind in Kind::ALL {
                for acceptor_is_offerer in [false, true] {
                    for offer_expires_at_utc_ms in INSTANTS {
                        for host_answers_installed in [false, true] {
                            for store_holds_steps in [false, true] {
                                for offerer_standing in Standing::ALL {
                                    for acceptor_kind in Kind::ALL {
                                        for acceptor_answer in kernel::WorkOrderAcceptorAnswer::ALL
                                        {
                                            for acceptor_apply in kernel::WorkOrderApplyAnswer::ALL
                                            {
                                                let answer = probe.ask(KInput::Offer {
                                                    offerer_bound,
                                                    offerer_kind,
                                                    acceptor_is_offerer,
                                                    now_utc_ms: NOW,
                                                    offer_expires_at_utc_ms,
                                                    host_answers_installed,
                                                    store_holds_steps,
                                                    offerer_standing,
                                                    acceptor_kind,
                                                    acceptor_answer,
                                                    acceptor_apply,
                                                    item_preconditions: Checks::Hold,
                                                });
                                                assert_eq!(answer, Verdict::Invalid);
                                                offers += 1;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Expire. The table reads no clock for it: its callers report an
        // expiry only after the table told them of one. The kernel reads
        // the clock.
        let answer = by_no_party(WorkOrderInputKind::Expire);
        let kernel_answer = probe.ask(KInput::Expire { now_utc_ms: NOW });
        match (&answer, &kernel_answer) {
            (Table::Admitted(..), Verdict::Invalid) => {
                note(&mut classes, "expire_before_the_offers_time");
            }
            _ => {
                assert!(
                    table_agrees(&answer, &kernel_answer),
                    "expire on {state:?}: the table answers {answer:?}, the kernel {kernel_answer:?}"
                );
                agreed += 1;
            }
        }

        // Hand over. The table reads no fact of the successor.
        let answer = by_no_party(WorkOrderInputKind::HandOver);
        for successor_offered_by_holder in [false, true] {
            let kernel_answer = probe.ask(KInput::HandOver {
                successor_offered_by_holder,
            });
            match (&answer, &kernel_answer) {
                (Table::Admitted(..), Verdict::Invalid) => {
                    assert!(!successor_offered_by_holder);
                    note(
                        &mut classes,
                        "hand_over_to_a_successor_the_holder_did_not_offer",
                    );
                }
                _ => {
                    assert!(
                        table_agrees(&answer, &kernel_answer),
                        "hand over on {state:?}: the table answers {answer:?}, the kernel {kernel_answer:?}"
                    );
                    agreed += 1;
                }
            }
        }

        // Lapse. The table reads no fact of the subject.
        let answer = by_no_party(WorkOrderInputKind::Lapse);
        for subject_item in Item::ALL {
            for subject_claim in Claim::ALL {
                for claim_lease_expires_at_utc_ms in INSTANTS {
                    let kernel_answer = probe.ask(KInput::Lapse {
                        now_utc_ms: NOW,
                        subject_item,
                        subject_claim,
                        claim_lease_expires_at_utc_ms,
                    });
                    match (&answer, &kernel_answer) {
                        (Table::Admitted(..), Verdict::Invalid) => {
                            note(&mut classes, "lapse_of_a_holder_that_still_holds");
                        }
                        (Table::Admitted(..), Verdict::Refused("counterpart_decides")) => {
                            assert_eq!(state.acceptor_kind, Kind::Counterpart);
                            note(&mut classes, "lapse_of_a_holder_on_the_other_side");
                        }
                        (
                            Table::Admitted(to, step),
                            Verdict::Moved {
                                to: moved,
                                step: taken,
                                lapse: Some(_),
                                refused: None,
                                ..
                            },
                        ) => {
                            assert_eq!((to, step), (moved, taken));
                            agreed += 1;
                        }
                        _ => {
                            assert!(
                                table_agrees(&answer, &kernel_answer),
                                "lapse on {state:?}: the table answers {answer:?}, the kernel {kernel_answer:?}"
                            );
                            agreed += 1;
                        }
                    }
                }
            }
        }
    }
    // THE EXPECTED DIFFERENCES OF THIS ROW. In the first three classes the
    // table admits on trust: it reads no clock, no subject and no successor
    // for an act no party makes, and its callers establish the fact first.
    // By design that is no defect of the table, and the kernel
    // REQUIRES the raw fact; the service passes it when it asks the kernel.
    // The fourth class is decided the kernel's way.
    let expected: BTreeMap<&'static str, u64> = [
        // The table admits `Expire` on any offered order of a local
        // acceptor; the kernel calls it no input (`OfferStillStands`)
        // where the offer states no time or its time has not run out.
        ("expire_before_the_offers_time", 12),
        // The table admits `HandOver` on any accepted order; the kernel
        // calls it no input (`SuccessorNotOfferedByHolder`) where the
        // successor was not offered by this order's holder.
        ("hand_over_to_a_successor_the_holder_did_not_offer", 32),
        // The table admits `Lapse` on any accepted order; the kernel calls
        // it no input (`HolderStillHolds`) where the holder holds the
        // subject, and asks for the subject where it was not read.
        ("lapse_of_a_holder_that_still_holds", 48),
        // The table admits `Lapse` of an order whose holder is the other
        // side of an exchange; the kernel refuses it
        // (`counterpart_decides`). By design: refuse it. No fact
        // of this graph shows that holder's claim, and no path of the
        // service reaches such a lapse today (a counterpart's item is in
        // its own graph, so no local item finds the order).
        ("lapse_of_a_holder_on_the_other_side", 384),
    ]
    .into_iter()
    .collect();
    assert_eq!(
        classes, expected,
        "the expected differences of this row, by class (it agreed on {agreed} combinations)"
    );
    assert_eq!(
        (offers, agreed),
        (8_363_520, 11_866),
        "offers on an existing order, each invalid, and the combinations of the acts no party makes that the table and the kernel agree on"
    );
}

// ---------------------------------------------------------------------
// The host of a row, its rig, and the kernel driven as a shell drives it.
// ---------------------------------------------------------------------

/// What the host of a row answers, and every question it was asked, in
/// order. Its answers do not change during a row, so its hold always runs
/// the commit.
#[derive(Default)]
struct Host {
    seats: Mutex<BTreeMap<WorkOwnerKey, WorkMemberSeat>>,
    applies: Mutex<BTreeMap<WorkOwnerKey, WorkOfferApplyFact>>,
    exchanges: Mutex<BTreeMap<WorkExchangeId, u64>>,
    seat_ends: Mutex<BTreeMap<WorkOwnerKey, WorkSeatEndFact>>,
    asked: Mutex<Vec<String>>,
}

#[async_trait]
impl WorkOrderHostFacts for Host {
    async fn member_seat(&self, key: &WorkOwnerKey) -> crate::WorkMemberSeatFact {
        self.asked
            .lock()
            .unwrap()
            .push(format!("seat {}", key.canonical()));
        self.seats.lock().unwrap().get(key).copied().into()
    }

    async fn offer_apply(&self, key: &WorkOwnerKey) -> WorkOfferApplyFact {
        self.asked
            .lock()
            .unwrap()
            .push(format!("apply {}", key.canonical()));
        self.applies
            .lock()
            .unwrap()
            .get(key)
            .copied()
            .unwrap_or(WorkOfferApplyFact::NotApplied)
    }

    async fn exchange_generation(
        &self,
        exchange: &WorkExchangeId,
        _usage: crate::WorkExchangeUse<'_>,
    ) -> crate::WorkExchangeAnswer {
        self.asked
            .lock()
            .unwrap()
            .push(format!("exchange {exchange}"));
        self.exchanges.lock().unwrap().get(exchange).copied().into()
    }

    async fn seat_end(&self, key: &WorkOwnerKey, _seat: WorkMemberSeat) -> WorkSeatEndFact {
        self.asked
            .lock()
            .unwrap()
            .push(format!("seat_end {}", key.canonical()));
        self.seat_ends
            .lock()
            .unwrap()
            .get(key)
            .copied()
            .unwrap_or(WorkSeatEndFact::CannotTell)
    }

    fn commit_while_current(
        &self,
        _answers: &[WorkOrderHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> crate::WorkOrderHoldAnswer {
        commit();
        crate::WorkOrderHoldAnswer::Held
    }
}

/// What the host answers about a party's seat or declaration, against what
/// the party is pinned to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HostStanding {
    NoAnswer,
    Pinned,
    Other,
}

impl HostStanding {
    const ALL: [Self; 3] = [Self::NoAnswer, Self::Pinned, Self::Other];

    fn fact(self) -> Standing {
        match self {
            Self::NoAnswer => Standing::NoAnswer,
            Self::Pinned => Standing::Pinned,
            Self::Other => Standing::Other,
        }
    }
}

impl Host {
    /// Make the host answer `standing` about `who` as a party of `kind`. A
    /// principal stands on no answer.
    fn stand(&self, kind: Kind, who: &str, standing: HostStanding) {
        let generation = match standing {
            HostStanding::NoAnswer => None,
            HostStanding::Pinned => Some(PINNED),
            HostStanding::Other => Some(PINNED + 1),
        };
        match (kind, generation) {
            (Kind::Principal, _) | (_, None) => {}
            (Kind::Member, Some(generation)) => {
                self.seats
                    .lock()
                    .unwrap()
                    .insert(member_key(who), seat(generation));
            }
            (Kind::Counterpart, Some(generation)) => {
                self.exchanges
                    .lock()
                    .unwrap()
                    .insert(exchange_of(who), generation);
            }
        }
    }
}

struct Rig {
    store: Arc<MemoryWorkGraphStore>,
    host: Arc<Host>,
    /// The attention binding the row put on the subject item, if it did.
    binding: Mutex<Option<WorkAttentionBindingId>>,
}

impl Rig {
    fn new(store_holds_steps: bool) -> Self {
        let store = if store_holds_steps {
            MemoryWorkGraphStore::new()
        } else {
            MemoryWorkGraphStore::refusing_order_step_holds()
        };
        Self {
            store: Arc::new(store),
            host: Arc::new(Host::default()),
            binding: Mutex::new(None),
        }
    }

    async fn item(&self, id: &WorkItemId) -> WorkItem {
        self.store
            .get_item(REALM, &ns(), id)
            .await
            .unwrap()
            .expect("the item is stored")
    }

    /// Bind an attention to `item`, as a holder's work on it is driven,
    /// and return the item as it stands afterwards.
    async fn bind_attention(&self, item: WorkItem) -> WorkItem {
        let session_id =
            meerkat_core::SessionId::parse("019e63c2-0000-7000-8000-000000000077").unwrap();
        let bound = self
            .plain()
            .bind_goal_attention(GoalBindExistingRequest {
                item_id: item.id.clone(),
                expected_item_revision: item.revision,
                realm_id: None,
                namespace: None,
                target: GoalAttentionTarget::Session { session_id },
                mode: WorkAttentionMode::Pursue,
                delegated_authority: AttentionDelegatedAuthority::AddEvidence,
                projection_policy: AttentionProjectionPolicy::default(),
            })
            .await
            .unwrap();
        assert_eq!(bound.attention.status, WorkAttentionStatus::Active);
        *self.binding.lock().unwrap() = Some(bound.attention.binding_id.clone());
        self.item(&item.id).await
    }

    /// Whether the attention the row bound to the subject no longer runs.
    async fn attention_stopped(&self) -> bool {
        let binding_id = self.binding.lock().unwrap().clone();
        match binding_id {
            None => false,
            Some(binding_id) => {
                let binding = self
                    .store
                    .get_attention(REALM, &ns(), &binding_id)
                    .await
                    .unwrap()
                    .expect("the binding is stored");
                match binding.status {
                    WorkAttentionStatus::Stopped => true,
                    WorkAttentionStatus::Active => false,
                    other => panic!("the row's binding is {other:?}"),
                }
            }
        }
    }

    /// What a committed input did to the subject item, read from its
    /// receipt and from the item as stored afterwards: each act the item's
    /// own machine applied, with the revision it was applied at.
    async fn subject_acts(&self, receipt: &WorkOrderReceipt) -> Vec<Act> {
        let Some(change) = &receipt.item else {
            return Vec::new();
        };
        let after = self.item(&change.item_id).await;
        assert_eq!(after.revision, change.revision_after);
        match change.revision_before {
            // Created by the commit, and claimed: a new item starts at
            // revision 1.
            None => {
                assert_eq!(after.revision, 2, "created, then claimed");
                assert_eq!(after.status, WorkStatus::InProgress);
                assert!(after.claim.is_some());
                vec![Act::Create, Act::Claim(1)]
            }
            Some(before) => match after.revision - before {
                0 => Vec::new(),
                1 => {
                    let closed = match after.status {
                        WorkStatus::Completed => Some(CloseKind::Completed),
                        WorkStatus::Failed => Some(CloseKind::Failed),
                        WorkStatus::Cancelled => Some(CloseKind::Cancelled),
                        _ => None,
                    };
                    match closed {
                        Some(kind) => vec![Act::Close(kind, before)],
                        None => {
                            assert_eq!(after.status, WorkStatus::Open);
                            assert!(after.claim.is_none(), "released");
                            vec![Act::Release(before)]
                        }
                    }
                }
                2 => {
                    assert_eq!(after.status, WorkStatus::InProgress);
                    assert!(after.claim.is_some(), "released, then claimed");
                    vec![Act::Release(before), Act::Claim(before + 1)]
                }
                other => panic!("the commit moved the item by {other} revisions"),
            },
        }
    }

    /// The service as an unbound WorkGraph caller has it.
    fn plain(&self) -> WorkGraphService {
        let store: Arc<dyn WorkGraphStore> = self.store.clone();
        WorkGraphService::with_scope(store, REALM, ns())
    }

    /// The service as a host builds it for `actor`: with the host's
    /// answers where the row installs them, and the operator's mark where
    /// the row gives it.
    fn service(
        &self,
        actor: Option<WorkActor>,
        host_answers_installed: bool,
        operator_mark: bool,
    ) -> WorkGraphService {
        let mut service = self.plain();
        if host_answers_installed {
            let facts: Arc<dyn WorkOrderHostFacts> = self.host.clone();
            service = service.with_order_host_facts(facts);
        }
        if let Some(actor) = actor {
            service = service.bound_to(actor);
        }
        if operator_mark {
            service = service.as_order_operator();
        }
        service
    }

    /// Store `order` as it is, without an input.
    async fn put(&self, order: &WorkOrder) {
        self.store
            .inner
            .write()
            .await
            .orders
            .insert((REALM.to_string(), ns(), order.id.clone()), order.clone());
    }

    async fn stored(&self, id: &WorkOrderId) -> Option<WorkOrder> {
        self.store.get_order(REALM, &ns(), id).await.unwrap()
    }

    async fn now(&self) -> DateTime<Utc> {
        self.store.get_store_time_utc().await.unwrap()
    }

    fn asked(&self) -> Vec<String> {
        self.host.asked.lock().unwrap().clone()
    }
}

fn key(text: &str) -> WorkAdmissionKey {
    WorkAdmissionKey::new(text).unwrap()
}

/// What the service answered one input on `before` with, read from its
/// result and from the order as stored afterwards.
async fn observed(
    rig: &Rig,
    before: &WorkOrder,
    result: Result<WorkOrderOutcome, WorkOrderError>,
) -> Verdict {
    let stored = rig.stored(&before.id).await.expect("the order is stored");
    let moved = (stored.version != before.version).then(|| {
        let last = stored
            .decisions
            .last()
            .expect("a moved order has a decision");
        assert_eq!(last.order_version, stored.version);
        (stored.state, last.step, last.lapse_cause, last.sever_cause)
    });
    let stops = rig.attention_stopped().await;
    match (result, moved) {
        (Ok(WorkOrderOutcome::Committed { receipt }), Some((to, step, lapse, severed))) => {
            Verdict::Moved {
                to,
                step,
                lapse,
                severed,
                refused: None,
                subject: rig.subject_acts(&receipt).await,
                stops,
            }
        }
        // A move that is also refused records an observation: an expiry or
        // a lapse, which touch no item.
        (Err(WorkOrderError::Refused(refusal)), Some((to, step, lapse, severed))) => {
            Verdict::Moved {
                to,
                step,
                lapse,
                severed,
                refused: Some(refusal.code()),
                subject: Vec::new(),
                stops,
            }
        }
        (Err(WorkOrderError::Refused(refusal)), None) => Verdict::Refused(refusal.code()),
        (
            Err(WorkOrderError::Graph(
                WorkGraphError::InvalidInput(_) | WorkGraphError::InvalidTransition(_),
            )),
            None,
        ) => Verdict::Invalid,
        other => panic!("the service answered {other:?}"),
    }
}

/// Drive the kernel as a shell does: ask with no later fact, read exactly
/// the fact it names, ask again, until it decides. `build` makes the input
/// from the facts read so far.
fn drive(state: &KState, build: &dyn Fn(&BTreeSet<Needed>) -> KInput) -> (Verdict, Vec<Needed>) {
    let mut probe = Probe::at(state.clone());
    let mut read = BTreeSet::new();
    let mut asked = Vec::new();
    loop {
        match probe.ask(build(&read)) {
            Verdict::Needs(facts) => {
                assert!(read.insert(facts), "the kernel asked twice for {facts:?}");
                asked.push(facts);
            }
            verdict => return (verdict, asked),
        }
    }
}

/// The item's own preconditions as a shell states them: not asked until
/// the kernel names them, holding from then on (the rows state subjects
/// whose preconditions hold; where one fails the service answers the
/// item's own refusal and the kernel is asked no further).
fn checks_of(read: &BTreeSet<Needed>) -> Checks {
    if read.contains(&Needed::ItemPreconditions) {
        Checks::Hold
    } else {
        Checks::NotAsked
    }
}

/// The questions a shell asks the host for what the kernel named, in
/// order: a member's seat, an exchange's declaration, a member's seat and
/// apply together, a seat's end. The subject is read from the store.
fn questions(asked: &[Needed], offerer: Kind, acceptor: Kind, asker: (Kind, &str)) -> Vec<String> {
    let standing = |kind: Kind, who: &str| match kind {
        Kind::Principal => panic!("the kernel asked for a principal's standing"),
        Kind::Member => vec![format!("seat {}", member_key(who).canonical())],
        Kind::Counterpart => vec![format!("exchange {}", exchange_of(who))],
    };
    let mut questions = Vec::new();
    for need in asked {
        questions.extend(match need {
            Needed::OffererStanding | Needed::OffererStandingAtAccept => {
                standing(offerer, "offerer")
            }
            Needed::AcceptorAnswers => match acceptor {
                Kind::Member => vec![
                    format!("seat {}", member_key("acceptor").canonical()),
                    format!("apply {}", member_key("acceptor").canonical()),
                ],
                _ => standing(acceptor, "acceptor"),
            },
            Needed::AcceptorStanding => standing(acceptor, "acceptor"),
            // The subject is read from the store, and the item's own
            // preconditions are the shell's own checks: neither asks the
            // host anything.
            Needed::SubjectHold | Needed::ItemPreconditions => Vec::new(),
            Needed::HolderSeatEnd => {
                vec![format!("seat_end {}", member_key("acceptor").canonical())]
            }
            Needed::AskerStanding => standing(asker.0, asker.1),
        });
    }
    questions
}

/// What a row found: how many combinations it compared, and every one the
/// service and the kernel answered apart (or asked the host apart).
#[derive(Default)]
struct Found {
    compared: u64,
    answers: BTreeMap<Verdict, u64>,
    apart: Vec<String>,
}

impl Found {
    fn compare(
        &mut self,
        what: &dyn Fn() -> String,
        service: Verdict,
        service_asked: Vec<String>,
        kernel: Verdict,
        kernel_asks: Vec<String>,
    ) {
        self.compared += 1;
        if service != kernel {
            self.apart.push(format!(
                "{}: the service answers {service:?}, the kernel {kernel:?}",
                what()
            ));
        } else if service_asked != kernel_asks {
            self.apart.push(format!(
                "{}: both answer {service:?}; the service asked {service_asked:?}, the kernel's facts are {kernel_asks:?}",
                what()
            ));
        }
        *self.answers.entry(service).or_default() += 1;
    }

    fn agreed(&self) {
        assert!(
            self.apart.is_empty(),
            "{} of {} combinations answered apart:\n{}",
            self.apart.len(),
            self.compared,
            self.apart
                .iter()
                .take(40)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    /// How many combinations ended in a move to `to`, refused or not.
    fn moved_to(&self, to: WorkOrderState) -> u64 {
        self.answers
            .iter()
            .filter(
                |(verdict, _)| matches!(verdict, Verdict::Moved { to: moved, .. } if *moved == to),
            )
            .map(|(_, count)| count)
            .sum()
    }

    fn refused(&self, code: &str) -> u64 {
        self.answers
            .iter()
            .filter(|(verdict, _)| matches!(verdict, Verdict::Refused(refused) if *refused == code))
            .map(|(_, count)| count)
            .sum()
    }
}

// ---------------------------------------------------------------------
// Row 2: the subject item, and the pure predicates over it.
// ---------------------------------------------------------------------

/// The subject item of an accepted order, as the item's own lifecycle can
/// leave it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Subject {
    /// In progress under the holder's claim, with no lease.
    Held,
    /// In progress under the holder's claim, under a lease.
    HeldUnderALease,
    /// In progress under another owner's claim, with no lease.
    AnotherHolds,
    /// In progress under another owner's claim, under a lease.
    AnotherHoldsUnderALease,
    /// Open: nobody claims it.
    Unclaimed,
    /// Ended outside the order: cancelled.
    Ended,
}

impl Subject {
    const ALL: [Self; 6] = [
        Self::Held,
        Self::HeldUnderALease,
        Self::AnotherHolds,
        Self::AnotherHoldsUnderALease,
        Self::Unclaimed,
        Self::Ended,
    ];

    fn claimed_by(self, holder: &WorkOwnerKey) -> Option<WorkOwnerKey> {
        match self {
            Self::Held | Self::HeldUnderALease => Some(holder.clone()),
            Self::AnotherHolds | Self::AnotherHoldsUnderALease => Some(principal_key("another")),
            Self::Unclaimed | Self::Ended => None,
        }
    }

    fn leased(self) -> bool {
        matches!(self, Self::HeldUnderALease | Self::AnotherHoldsUnderALease)
    }
}

/// The subject item as a shell reads it for the kernel: whether it ended
/// (the item machine's own verdict), whether it is in progress, whose claim
/// it carries and the claim's lease instant.
fn subject_facts(item: &WorkItem, holder: &WorkOwnerKey) -> (Item, Claim, Option<u64>) {
    let subject_item = if WorkGraphMachine::classify_terminality(item).unwrap() {
        Item::Ended
    } else if item.status == WorkStatus::InProgress {
        Item::InProgress
    } else {
        Item::NotInProgress
    };
    match &item.claim {
        None => (subject_item, Claim::NoClaim, None),
        Some(claim) => (
            subject_item,
            if &claim.owner.key == holder {
                Claim::Holder
            } else {
                Claim::Another
            },
            claim.lease_expires_at.map(ms_of),
        ),
    }
}

/// `subject` made by the item's own machine at `made_at`, with a lease
/// that runs out at `lease` where it has one.
fn subject_item(
    subject: Subject,
    holder: &WorkOwnerKey,
    made_at: DateTime<Utc>,
    lease: DateTime<Utc>,
) -> WorkItem {
    let (open, _) = WorkGraphMachine::create_item(
        CreateWorkItemRequest {
            title: "the subject".to_string(),
            ..CreateWorkItemRequest::default()
        },
        REALM.to_string(),
        ns(),
        made_at,
    )
    .unwrap();
    let item = match subject.claimed_by(holder) {
        Some(owner) => {
            let claim = ClaimWorkItemRequest {
                id: open.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: open.revision,
                owner: WorkOwner::new(owner),
                lease_seconds: None,
                lease_expires_at: subject.leased().then_some(lease),
            };
            WorkGraphMachine::claim_item(open, claim, made_at)
                .unwrap()
                .0
        }
        None => open,
    };
    if subject == Subject::Ended {
        let close = CloseWorkItemRequest {
            id: item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: item.revision,
            status: WorkStatus::Cancelled,
        };
        WorkGraphMachine::close_item(item, close, made_at)
            .unwrap()
            .0
    } else {
        item
    }
}

/// The kernel's reading of a holder's hold: a lapse reported for a holder
/// that holds is no input, and one reported for a holder that holds no
/// longer moves the order.
fn kernel_holds(holder_kind: Kind, facts: (Item, Claim, Option<u64>), now_utc_ms: u64) -> bool {
    let state = kernel_state(Phase::Accepted, Kind::Principal, holder_kind, None);
    match Probe::at(state).ask(KInput::Lapse {
        now_utc_ms,
        subject_item: facts.0,
        subject_claim: facts.1,
        claim_lease_expires_at_utc_ms: facts.2,
    }) {
        Verdict::Invalid => true,
        Verdict::Moved {
            to: WorkOrderState::Lapsed,
            subject,
            stops,
            ..
        } => {
            assert!(subject.is_empty() && !stops, "a lapse touches no item");
            false
        }
        other => panic!("the kernel answered a lapse with {other:?}"),
    }
}

fn kernel_standing(state: &KState, facts: (Item, Claim, Option<u64>), now_utc_ms: u64) -> Verdict {
    Probe::at(state.clone()).ask(KInput::ClassifyStanding {
        now_utc_ms,
        subject_item: facts.0,
        subject_claim: facts.1,
        claim_lease_expires_at_utc_ms: facts.2,
    })
}

const NOT_READ: (Item, Claim, Option<u64>) = (Item::NotRead, Claim::NoClaim, None);

#[test]
fn an_unreadable_subject_is_not_a_current_order_or_a_lapse_witness() {
    let now = at_ms(1_800_000_000_000);
    let holder = key_of(Kind::Member, "acceptor").unwrap();
    let mut item = subject_item(Subject::Held, &holder, now, now + Duration::hours(1));
    let state = kernel_state(Phase::Accepted, Kind::Principal, Kind::Member, None);
    let order = record(
        &state,
        WorkOrderSubject::item(item.id.clone(), item.revision),
    );
    assert_eq!(
        standing_at(&order, Some(&item), now),
        crate::WorkOrderStanding::Current
    );
    item.revision += 1;
    assert_eq!(
        standing_at(&order, Some(&item), now),
        crate::WorkOrderStanding::NotClassified
    );
    assert!(crate::order_read::try_standing_at(&order, Some(&item), now).is_err());
}

#[test]
fn a_holders_hold_and_a_read_s_standing_are_classified_alike_at_every_instant() {
    // A whole millisecond, so that every instant of this row is one.
    let made_at = at_ms(1_800_000_000_000);
    let lease = made_at + Duration::hours(1);
    let around = [
        lease - Duration::milliseconds(1),
        lease,
        lease + Duration::milliseconds(1),
    ];
    let mut compared = 0_u64;

    // The holder's hold, and the standing of an accepted order.
    for holder_kind in [Kind::Principal, Kind::Member] {
        let holder = key_of(holder_kind, "acceptor").unwrap();
        for subject in Subject::ALL {
            let item = subject_item(subject, &holder, made_at, lease);
            let facts = subject_facts(&item, &holder);
            let state = kernel_state(Phase::Accepted, Kind::Principal, holder_kind, None);
            let order = record(
                &state,
                WorkOrderSubject::item(item.id.clone(), item.revision),
            );
            for now in around {
                assert_eq!(
                    holds_item(&item, &holder, now),
                    kernel_holds(holder_kind, facts, ms_of(now)) && facts.0 == Item::InProgress,
                    "{subject:?} held by a {holder_kind:?} at {now}"
                );
                assert_eq!(
                    Verdict::Stands(standing_at(&order, Some(&item), now)),
                    kernel_standing(&state, facts, ms_of(now)),
                    "{subject:?} held by a {holder_kind:?} read at {now}"
                );
                compared += 2;
            }
            // A subject that cannot be read (the item is gone) is read as
            // it stands.
            assert_eq!(
                Verdict::Stands(standing_at(&order, None, lease)),
                kernel_standing(&state, NOT_READ, ms_of(lease))
            );
            compared += 1;
        }
    }

    // Every other order: an offer around its stated time, an order held on
    // the other side of an exchange, an ended order.
    let stated = ms_of(lease);
    for state in every_state(&[None, Some(stated)]) {
        if state.lifecycle_phase == Phase::Absent {
            continue;
        }
        if state.lifecycle_phase == Phase::Accepted && state.acceptor_kind != Kind::Counterpart {
            continue;
        }
        let order = record(&state, proposed());
        for now in around {
            assert_eq!(
                Verdict::Stands(standing_at(&order, None, now)),
                kernel_standing(&state, NOT_READ, ms_of(now)),
                "{state:?} read at {now}"
            );
            compared += 1;
        }
    }
    assert_eq!(compared, 402, "the classifications this row compared");
}

/// Milliseconds are the unit, by design: stored
/// instants are whole milliseconds. At the last millisecond before a
/// lease's instant the holder holds, and at the lease's own millisecond it
/// holds no longer; the service and the kernel read both alike.
#[test]
fn at_a_lease_s_last_millisecond_the_service_and_the_kernel_read_the_hold_alike() {
    let made_at = at_ms(1_800_000_000_000);
    let lease = made_at + Duration::hours(1);
    for holder_kind in [Kind::Principal, Kind::Member] {
        let holder = key_of(holder_kind, "acceptor").unwrap();
        let item = subject_item(Subject::HeldUnderALease, &holder, made_at, lease);
        let facts = subject_facts(&item, &holder);
        assert_eq!(facts.2, Some(ms_of(lease)));
        let last = lease - Duration::milliseconds(1);
        assert!(holds_item(&item, &holder, last), "the service: it holds");
        assert!(
            kernel_holds(holder_kind, facts, ms_of(last)),
            "the kernel: it holds"
        );
        assert!(
            !holds_item(&item, &holder, lease),
            "the service: it holds no longer"
        );
        assert!(
            !kernel_holds(holder_kind, facts, ms_of(lease)),
            "the kernel: it holds no longer"
        );
    }
}

/// The kernel reads its clock in whole milliseconds, as the item machine
/// keeps a claim's lease (`lease_expires_at_utc_ms`). A lease instant is
/// not bound to a whole millisecond (an offer's stated time is, by
/// validation). The ruling: milliseconds are the unit, and the service
/// compares the lease and the store's time in whole milliseconds
/// (`holds_item`), so inside the last millisecond of a lease finer than a
/// millisecond the service and the kernel read the hold alike: the lease
/// runs out with its millisecond. Before the service asked the kernel it
/// compared the two instants at their full precision and said the holder
/// holds there; that difference went with the switch.
#[test]
fn a_lease_finer_than_a_millisecond_runs_out_with_its_millisecond_for_the_service_and_the_kernel() {
    let made_at = at_ms(1_800_000_000_000);
    let lease = made_at + Duration::hours(1) + Duration::microseconds(700);
    let now = made_at + Duration::hours(1) + Duration::microseconds(200);
    let holder = principal_key("acceptor");
    let item = subject_item(Subject::HeldUnderALease, &holder, made_at, lease);
    let facts = subject_facts(&item, &holder);

    assert_eq!(facts.2, Some(ms_of(now)), "the same whole millisecond");
    assert!(
        !holds_item(&item, &holder, now),
        "the service: it holds no longer"
    );
    assert!(
        !kernel_holds(Kind::Principal, facts, ms_of(now)),
        "the kernel: it holds no longer"
    );
    // A read classifies it alike.
    let state = kernel_state(Phase::Accepted, Kind::Principal, Kind::Principal, None);
    let order = record(
        &state,
        WorkOrderSubject::item(item.id.clone(), item.revision),
    );
    assert_eq!(
        standing_at(&order, Some(&item), now),
        WorkOrderStanding::HolderLapsedUnobserved
    );
    // One whole millisecond earlier both say it holds, and one later both
    // say it does not.
    let before = now - Duration::milliseconds(1);
    assert!(holds_item(&item, &holder, before));
    assert!(kernel_holds(Kind::Principal, facts, ms_of(before)));
    assert_eq!(
        standing_at(&order, Some(&item), before),
        WorkOrderStanding::Current
    );
    let after = now + Duration::milliseconds(1);
    assert!(!holds_item(&item, &holder, after));
    assert!(!kernel_holds(Kind::Principal, facts, ms_of(after)));
}

// ---------------------------------------------------------------------
// Row 3: what the service decides after the table admits, through the
// service on the Memory store.
// ---------------------------------------------------------------------

/// When an offer's stated time is, against the store's time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stated {
    NoTime,
    AnHourAhead,
    AnHourAgo,
}

impl Stated {
    const ALL: [Self; 3] = [Self::NoTime, Self::AnHourAhead, Self::AnHourAgo];

    fn at(self, now_utc_ms: u64) -> Option<u64> {
        match self {
            Self::NoTime => None,
            Self::AnHourAhead => Some(now_utc_ms + 3_600_000),
            Self::AnHourAgo => Some(now_utc_ms - 3_600_000),
        }
    }
}

/// What the host answers about a new offer's acceptor under its
/// declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Apply {
    NotDeclared,
    NotApplied,
    ToTheAnsweredSeat,
    ToAnotherSeat,
}

impl Apply {
    const ALL: [Self; 4] = [
        Self::NotDeclared,
        Self::NotApplied,
        Self::ToTheAnsweredSeat,
        Self::ToAnotherSeat,
    ];

    fn host_answer(self) -> WorkOfferApplyFact {
        match self {
            Self::NotDeclared => WorkOfferApplyFact::NotDeclared,
            Self::NotApplied => WorkOfferApplyFact::NotApplied,
            Self::ToTheAnsweredSeat => WorkOfferApplyFact::AppliedInThisLoad(seat(PINNED)),
            Self::ToAnotherSeat => WorkOfferApplyFact::AppliedInThisLoad(seat(PINNED + 1)),
        }
    }

    fn fact(self) -> kernel::WorkOrderApplyAnswer {
        match self {
            Self::NotDeclared => kernel::WorkOrderApplyAnswer::NotDeclared,
            Self::NotApplied => kernel::WorkOrderApplyAnswer::NotApplied,
            Self::ToTheAnsweredSeat => kernel::WorkOrderApplyAnswer::AppliedToAnsweredSeat,
            Self::ToAnotherSeat => kernel::WorkOrderApplyAnswer::AppliedToAnotherSeat,
        }
    }
}

#[tokio::test]
async fn the_service_and_the_kernel_decide_an_offer_alike() {
    let mut found = Found::default();
    let offerers = [
        None,
        Some(Kind::Principal),
        Some(Kind::Member),
        Some(Kind::Counterpart),
    ];
    // The acceptor: the offerer itself, or another party of each kind.
    let acceptors = [
        None,
        Some(Kind::Principal),
        Some(Kind::Member),
        Some(Kind::Counterpart),
    ];
    for offerer in offerers {
        for acceptor in acceptors {
            for stated in Stated::ALL {
                for host_answers_installed in [true, false] {
                    for store_holds_steps in [true, false] {
                        for offerer_standing in HostStanding::ALL {
                            for acceptor_present in [true, false] {
                                for apply in Apply::ALL {
                                    let offerer_kind = offerer.unwrap_or(Kind::Principal);
                                    let acceptor_kind = acceptor.unwrap_or(offerer_kind);
                                    let acceptor_who = match acceptor {
                                        None => "offerer",
                                        Some(_) => "acceptor",
                                    };

                                    let rig = Rig::new(store_holds_steps);
                                    rig.host.stand(offerer_kind, "offerer", offerer_standing);
                                    if acceptor.is_some() {
                                        let present = if acceptor_present {
                                            HostStanding::Pinned
                                        } else {
                                            HostStanding::NoAnswer
                                        };
                                        rig.host.stand(acceptor_kind, "acceptor", present);
                                        if acceptor_kind == Kind::Member {
                                            rig.host.applies.lock().unwrap().insert(
                                                member_key("acceptor"),
                                                apply.host_answer(),
                                            );
                                        }
                                    }
                                    let now = ms_of(rig.now().await);
                                    let expires = stated.at(now);
                                    let mut request = OfferWorkOrderRequest::assign(
                                        designation(acceptor_kind, acceptor_who),
                                        ProposedWorkItem::new("write the report"),
                                    );
                                    if let Some(expires) = expires {
                                        request = request.with_terms(
                                            WorkOrderTerms::default()
                                                .with_offer_expires_at(at_ms(expires)),
                                        );
                                    }
                                    let service = rig.service(
                                        offerer.map(|kind| actor(kind, "offerer")),
                                        host_answers_installed,
                                        false,
                                    );
                                    let service_answer = match service
                                        .offer_order(request, key("k1"))
                                        .await
                                    {
                                        Ok(WorkOrderOutcome::Committed { receipt }) => {
                                            let stored =
                                                rig.stored(&receipt.order_id).await.unwrap();
                                            assert_eq!(stored.version, 1);
                                            assert_eq!(kind_of(&stored.offerer), offerer_kind);
                                            assert_eq!(kind_of(&stored.acceptor), acceptor_kind);
                                            Verdict::Moved {
                                                to: stored.state,
                                                step: receipt.step,
                                                lapse: None,
                                                severed: None,
                                                refused: None,
                                                subject: rig.subject_acts(&receipt).await,
                                                stops: false,
                                            }
                                        }
                                        Err(WorkOrderError::Refused(refusal)) => {
                                            Verdict::Refused(refusal.code())
                                        }
                                        Err(WorkOrderError::Graph(
                                            WorkGraphError::InvalidInput(_)
                                            | WorkGraphError::InvalidTransition(_),
                                        )) => Verdict::Invalid,
                                        other => panic!("the service answered {other:?}"),
                                    };

                                    let absent = kernel_state(
                                        Phase::Absent,
                                        Kind::Principal,
                                        Kind::Principal,
                                        None,
                                    );
                                    let (kernel_answer, asked) = drive(&absent, &|read| {
                                        let answers = read.contains(&Needed::AcceptorAnswers);
                                        KInput::Offer {
                                            offerer_bound: offerer.is_some(),
                                            offerer_kind,
                                            acceptor_is_offerer: acceptor.is_none(),
                                            now_utc_ms: now,
                                            offer_expires_at_utc_ms: expires,
                                            host_answers_installed,
                                            store_holds_steps,
                                            offerer_standing: if read
                                                .contains(&Needed::OffererStanding)
                                            {
                                                offerer_standing.fact()
                                            } else {
                                                Standing::NotAsked
                                            },
                                            acceptor_kind,
                                            acceptor_answer: match (answers, acceptor_present) {
                                                (false, _) => {
                                                    kernel::WorkOrderAcceptorAnswer::NotAsked
                                                }
                                                (true, true) => {
                                                    kernel::WorkOrderAcceptorAnswer::Present
                                                }
                                                (true, false) => {
                                                    kernel::WorkOrderAcceptorAnswer::Absent
                                                }
                                            },
                                            acceptor_apply: if answers {
                                                apply.fact()
                                            } else {
                                                kernel::WorkOrderApplyAnswer::NotAsked
                                            },
                                            item_preconditions: checks_of(read),
                                        }
                                    });
                                    found.compare(
                                        &|| {
                                            format!(
                                                "an offer by {offerer:?} ({offerer_standing:?}) to {acceptor:?} (present {acceptor_present}, {apply:?}), stated {stated:?}, host {host_answers_installed}, store holds {store_holds_steps}"
                                            )
                                        },
                                        service_answer,
                                        rig.asked(),
                                        kernel_answer,
                                        questions(
                                            &asked,
                                            offerer_kind,
                                            acceptor_kind,
                                            (offerer_kind, "offerer"),
                                        ),
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    found.agreed();
    assert_eq!(found.compared, 4_608);
    assert_eq!(
        (
            found.moved_to(WorkOrderState::Offered),
            found.refused("actor_required"),
            found.refused("authority_not_live"),
            found.refused("authority_fence_unsupported"),
            found.answers.get(&Verdict::Invalid).copied().unwrap_or(0),
        ),
        (274, 1_152, 1_054, 384, 1_744),
        "offered, unbound, not live, no hold, invalid"
    );
    // Of the invalid ones, the offers by the other side of an exchange to
    // the other side of an exchange (itself included) are invalid whatever
    // the host answers and ask it nothing (row 7): before the guard 8 of
    // them were offered, 264 refused as not live and 96 for want of a
    // hold.
}

#[tokio::test]
async fn the_service_and_the_kernel_decide_an_accept_alike() {
    let mut found = Found::default();
    for offered in Offered::ALL {
        for offerer_kind in Kind::ALL {
            for acceptor_kind in Kind::ALL {
                // An order has a party of this graph: one with the other
                // side of an exchange on both ends is no state of the
                // machine, and no offer stores one (row 7).
                if offerer_kind == Kind::Counterpart && acceptor_kind == Kind::Counterpart {
                    continue;
                }
                for stated in Stated::ALL {
                    for host_answers_installed in [true, false] {
                        for store_holds_steps in [true, false] {
                            for acceptor_standing in HostStanding::ALL {
                                for offerer_standing in HostStanding::ALL {
                                    let rig = Rig::new(store_holds_steps);
                                    rig.host.stand(acceptor_kind, "acceptor", acceptor_standing);
                                    rig.host.stand(offerer_kind, "offerer", offerer_standing);
                                    // An assignment proposes its item; a
                                    // transfer names the item its offerer
                                    // holds, pinned at its revision, with
                                    // an attention binding driving the work
                                    // on it. (An offerer on the other side
                                    // of an exchange has no key in this
                                    // graph: a stand-in owner holds it.)
                                    let (subject, kind, pinned) = match offered {
                                        Offered::Proposed => (proposed(), WorkOrderKind::Assign, 0),
                                        Offered::Existing => {
                                            let holder = key_of(offerer_kind, "offerer")
                                                .unwrap_or_else(|| principal_key("somebody"));
                                            let item =
                                                stored_subject(&rig, Subject::Held, false, &holder)
                                                    .await;
                                            (
                                                WorkOrderSubject::item(
                                                    item.id.clone(),
                                                    item.revision,
                                                ),
                                                WorkOrderKind::Transfer,
                                                item.revision,
                                            )
                                        }
                                    };
                                    let now = ms_of(rig.now().await);
                                    let state = kernel_state(
                                        Phase::Offered,
                                        offerer_kind,
                                        acceptor_kind,
                                        stated.at(now),
                                    );
                                    let mut order = record(&state, subject);
                                    order.kind = kind;
                                    rig.put(&order).await;

                                    let service = rig.service(
                                        Some(actor(acceptor_kind, "acceptor")),
                                        host_answers_installed,
                                        false,
                                    );
                                    let result = service
                                        .order_input(
                                            WorkOrderInputRequest::new(
                                                order.id.clone(),
                                                1,
                                                WorkOrderInput::accept(),
                                            ),
                                            key("k1"),
                                        )
                                        .await;
                                    let service_answer = observed(&rig, &order, result).await;

                                    let reveal =
                                        |read: &BTreeSet<Needed>, need, standing: HostStanding| {
                                            if read.contains(&need) {
                                                standing.fact()
                                            } else {
                                                Standing::NotAsked
                                            }
                                        };
                                    let (kernel_answer, asked) =
                                        drive(&state, &|read| KInput::Accept {
                                            actor: Relation::Acceptor,
                                            expected_version: 1,
                                            now_utc_ms: now,
                                            host_answers_installed,
                                            store_holds_steps,
                                            acceptor_standing: reveal(
                                                read,
                                                Needed::AcceptorStanding,
                                                acceptor_standing,
                                            ),
                                            offerer_standing: reveal(
                                                read,
                                                Needed::OffererStandingAtAccept,
                                                offerer_standing,
                                            ),
                                            offered_subject: offered,
                                            subject_revision: pinned,
                                            item_preconditions: checks_of(read),
                                        });
                                    let kernel_asks = questions(
                                        &asked,
                                        offerer_kind,
                                        acceptor_kind,
                                        (acceptor_kind, "acceptor"),
                                    );
                                    found.compare(
                                        &|| {
                                            format!(
                                                "an accept of {offered:?} by a {acceptor_kind:?} ({acceptor_standing:?}) of an offer of a {offerer_kind:?} ({offerer_standing:?}), stated {stated:?}, host {host_answers_installed}, store holds {store_holds_steps}"
                                            )
                                        },
                                        service_answer,
                                        rig.asked(),
                                        kernel_answer,
                                        kernel_asks,
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    found.agreed();
    // A transfer keeps its item in this graph: with a party on the other
    // side of an exchange both sides refuse it (`custody_stays_local`), on
    // the stored order alone and before the host is asked. Such an order
    // is never stored through the service (the offer's shape refuses a
    // transfer to a counterpart, and the item's own rule an offerer that
    // holds nothing here); the row stores it directly.
    assert_eq!(found.compared, 1_728);
    assert_eq!(found.refused("custody_stays_local"), ACROSS);
    assert_eq!(
        (
            found.moved_to(WorkOrderState::Accepted),
            found.moved_to(WorkOrderState::Expired),
            found.refused("authority_not_live"),
            found.refused("authority_fence_unsupported"),
        ),
        ACCEPT_COUNTS,
        "accepted, expired and refused, not live, no hold"
    );
    // What an accept does to the subject, by what was offered and where
    // the acceptor is: an assignment creates and claims, a transfer
    // releases at the pinned revision and claims at the next and stops the
    // item's attention, and the other side's accept touches nothing here.
    let mut acts: BTreeMap<(Vec<Act>, bool), u64> = BTreeMap::new();
    for (verdict, count) in &found.answers {
        if let Verdict::Moved {
            to: WorkOrderState::Accepted,
            subject,
            stops,
            ..
        } = verdict
        {
            *acts.entry((subject.clone(), *stops)).or_default() += count;
        }
    }
    assert_eq!(
        acts.into_iter().collect::<Vec<_>>(),
        vec![
            ((Vec::new(), false), ACCEPTED_ELSEWHERE),
            (
                (vec![Act::Create, Act::Claim(1)], false),
                ACCEPTED_ASSIGNMENTS
            ),
            (
                (vec![Act::Release(HELD), Act::Claim(HELD + 1)], true),
                ACCEPTED_TRANSFERS
            ),
        ],
        "accepted on the other side, assignments, transfers"
    );
}

/// The subject of a row's accepted order, made through the item's own
/// service: `subject`, with its lease an hour ahead or, where the row says
/// so, an hour past (the store's time is moved on).
async fn stored_subject(
    rig: &Rig,
    subject: Subject,
    lease_ran_out: bool,
    holder: &WorkOwnerKey,
) -> WorkItem {
    let plain = rig.plain();
    let open = plain
        .create(CreateWorkItemRequest {
            title: "the subject".to_string(),
            ..CreateWorkItemRequest::default()
        })
        .await
        .unwrap();
    let item = match subject.claimed_by(holder) {
        Some(owner) => plain
            .claim(ClaimWorkItemRequest {
                id: open.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: open.revision,
                owner: WorkOwner::new(owner),
                lease_seconds: None,
                lease_expires_at: subject
                    .leased()
                    .then_some(rig.now().await + Duration::hours(1)),
            })
            .await
            .unwrap(),
        None => open,
    };
    let item = if subject == Subject::Ended {
        plain
            .close(CloseWorkItemRequest {
                id: item.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: item.revision,
                status: WorkStatus::Cancelled,
            })
            .await
            .unwrap()
    } else {
        // The work on a live item is driven by an attention binding: the
        // row reads afterwards whether the commit stopped it.
        rig.bind_attention(item).await
    };
    if lease_ran_out {
        rig.store.advance_time(Duration::hours(2));
    }
    item
}

/// Every subject a row drives: each condition, and each leased one also
/// past its lease.
fn subjects() -> Vec<(Subject, bool)> {
    let mut subjects = Vec::new();
    for subject in Subject::ALL {
        subjects.push((subject, false));
        if subject.leased() {
            subjects.push((subject, true));
        }
    }
    subjects
}

#[tokio::test]
async fn the_service_and_the_kernel_decide_a_closure_alike() {
    let mut found = Found::default();
    for holder_kind in Kind::ALL {
        // A holder on the other side of an exchange has no item here.
        let conditions = match holder_kind {
            Kind::Counterpart => vec![None],
            _ => subjects().into_iter().map(Some).collect(),
        };
        for condition in conditions {
            for host_answers_installed in [true, false] {
                for store_holds_steps in [true, false] {
                    for holder_standing in HostStanding::ALL {
                        // A completed closure names evidence of the item (the
                        // request's shape, the service's): the row closes as
                        // failed and as cancelled.
                        for (outcome, stated_outcome) in [
                            (CloseKind::Failed, WorkOrderCloseOutcome::Failed),
                            (CloseKind::Cancelled, WorkOrderCloseOutcome::Cancelled),
                        ] {
                            let rig = Rig::new(store_holds_steps);
                            rig.host.stand(holder_kind, "acceptor", holder_standing);
                            let state =
                                kernel_state(Phase::Accepted, Kind::Principal, holder_kind, None);
                            let (order, facts, revision) = match condition {
                                Some((subject, lease_ran_out)) => {
                                    let holder = key_of(holder_kind, "acceptor").unwrap();
                                    let item =
                                        stored_subject(&rig, subject, lease_ran_out, &holder).await;
                                    (
                                        record(
                                            &state,
                                            WorkOrderSubject::item(item.id.clone(), item.revision),
                                        ),
                                        subject_facts(&item, &holder),
                                        item.revision,
                                    )
                                }
                                None => (record(&state, proposed()), NOT_READ, 0),
                            };
                            rig.put(&order).await;
                            let now = ms_of(rig.now().await);

                            let service = rig.service(
                                Some(actor(holder_kind, "acceptor")),
                                host_answers_installed,
                                false,
                            );
                            let result = service
                                .order_input(
                                    WorkOrderInputRequest::new(
                                        order.id.clone(),
                                        2,
                                        WorkOrderInput::close(stated_outcome, Vec::new()),
                                    ),
                                    key("k1"),
                                )
                                .await;
                            let service_answer = observed(&rig, &order, result).await;

                            let (kernel_answer, asked) = drive(&state, &|read| {
                                let subject = if read.contains(&Needed::SubjectHold) {
                                    facts
                                } else {
                                    NOT_READ
                                };
                                KInput::Close {
                                    actor: Relation::Acceptor,
                                    expected_version: 2,
                                    now_utc_ms: now,
                                    subject_item: subject.0,
                                    subject_claim: subject.1,
                                    claim_lease_expires_at_utc_ms: subject.2,
                                    host_answers_installed,
                                    store_holds_steps,
                                    holder_standing: if read.contains(&Needed::AcceptorStanding) {
                                        holder_standing.fact()
                                    } else {
                                        Standing::NotAsked
                                    },
                                    outcome,
                                    // The revision is read with the subject.
                                    subject_revision: if read.contains(&Needed::SubjectHold) {
                                        revision
                                    } else {
                                        0
                                    },
                                    item_preconditions: checks_of(read),
                                }
                            });
                            found.compare(
                            &|| {
                                format!(
                                    "a closure as {outcome:?} by a {holder_kind:?} ({holder_standing:?}) of {condition:?}, host {host_answers_installed}, store holds {store_holds_steps}"
                                )
                            },
                            service_answer,
                            rig.asked(),
                            kernel_answer,
                            questions(
                                &asked,
                                Kind::Principal,
                                holder_kind,
                                (holder_kind, "acceptor"),
                            ),
                        );
                        }
                    }
                }
            }
        }
    }
    found.agreed();
    assert_eq!(found.compared, 408);
    assert_eq!(
        (
            found.moved_to(WorkOrderState::Closed),
            found.moved_to(WorkOrderState::Lapsed),
            found.refused("authority_not_live"),
            found.refused("authority_fence_unsupported"),
        ),
        (54, 288, 48, 18),
        "closed, lapsed and refused, not live, no hold"
    );
    // What a closure does to the subject: a holder of this graph closes the
    // item with the outcome it states, at the revision read, and the item's
    // close stops its attention; the mirrored closure of the other side
    // touches nothing here; a lapse touches nothing and stops nothing.
    let mut acts: BTreeMap<(WorkOrderState, Vec<Act>, bool), u64> = BTreeMap::new();
    for (verdict, count) in &found.answers {
        if let Verdict::Moved {
            to, subject, stops, ..
        } = verdict
        {
            *acts.entry((*to, subject.clone(), *stops)).or_default() += count;
        }
    }
    assert_eq!(
        acts.into_iter().collect::<Vec<_>>(),
        vec![
            (
                (WorkOrderState::Closed, Vec::new(), false),
                CLOSED_ELSEWHERE
            ),
            (
                (
                    WorkOrderState::Closed,
                    vec![Act::Close(CloseKind::Failed, HELD)],
                    true
                ),
                CLOSED_HERE
            ),
            (
                (
                    WorkOrderState::Closed,
                    vec![Act::Close(CloseKind::Cancelled, HELD)],
                    true
                ),
                CLOSED_HERE
            ),
            ((WorkOrderState::Lapsed, Vec::new(), false), 288),
        ],
        "closed on the other side, closed here as failed and as cancelled, lapsed"
    );
}

/// Who asks for an order to be severed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asker {
    /// The order's offerer, a party of this kind.
    Offerer(Kind),
    /// A principal of the host that is no party of the order, marked as an
    /// operator.
    Operator,
    /// The order's holder itself, a principal the host marked as an
    /// operator. The mark adds nothing to a party: it is told that it is
    /// not the offerer, and nothing is read or asked for it.
    HolderAsOperator,
}

#[tokio::test]
async fn the_service_and_the_kernel_decide_a_sever_alike() {
    let mut found = Found::default();
    let seat_ends = [
        (WorkSeatEndFact::Stands, SeatEnd::Stands),
        (WorkSeatEndFact::Ended, SeatEnd::Ended),
        (WorkSeatEndFact::CannotTell, SeatEnd::CannotTell),
    ];
    for holder_kind in [Kind::Principal, Kind::Member] {
        let mut askers = vec![
            Asker::Offerer(Kind::Principal),
            Asker::Offerer(Kind::Member),
            Asker::Offerer(Kind::Counterpart),
            Asker::Operator,
        ];
        if holder_kind == Kind::Principal {
            askers.push(Asker::HolderAsOperator);
        }
        for asker in askers {
            let (asker_actor, relation, asker_kind, asker_who, operator_mark) = match asker {
                Asker::Offerer(kind) => (
                    actor(kind, "offerer"),
                    Relation::Offerer,
                    kind,
                    "offerer",
                    false,
                ),
                Asker::Operator => (
                    actor(Kind::Principal, "operator"),
                    Relation::Neither,
                    Kind::Principal,
                    "operator",
                    true,
                ),
                Asker::HolderAsOperator => (
                    actor(Kind::Principal, "acceptor"),
                    Relation::Acceptor,
                    Kind::Principal,
                    "acceptor",
                    true,
                ),
            };
            let offerer_kind = match asker {
                Asker::Offerer(kind) => kind,
                Asker::Operator | Asker::HolderAsOperator => Kind::Principal,
            };
            for (subject, lease_ran_out) in subjects() {
                for host_answers_installed in [true, false] {
                    for store_holds_steps in [true, false] {
                        for (host_seat_end, seat_end) in seat_ends {
                            for asker_standing in HostStanding::ALL {
                                let rig = Rig::new(store_holds_steps);
                                rig.host.stand(asker_kind, asker_who, asker_standing);
                                let holder = key_of(holder_kind, "acceptor").unwrap();
                                rig.host
                                    .seat_ends
                                    .lock()
                                    .unwrap()
                                    .insert(holder.clone(), host_seat_end);
                                let item =
                                    stored_subject(&rig, subject, lease_ran_out, &holder).await;
                                let facts = subject_facts(&item, &holder);
                                let state =
                                    kernel_state(Phase::Accepted, offerer_kind, holder_kind, None);
                                let order = record(
                                    &state,
                                    WorkOrderSubject::item(item.id.clone(), item.revision),
                                );
                                rig.put(&order).await;
                                let now = ms_of(rig.now().await);

                                let service = rig.service(
                                    Some(asker_actor.clone()),
                                    host_answers_installed,
                                    operator_mark,
                                );
                                let result = service
                                    .order_input(
                                        WorkOrderInputRequest::new(
                                            order.id.clone(),
                                            2,
                                            WorkOrderInput::sever(),
                                        ),
                                        key("k1"),
                                    )
                                    .await;
                                let service_answer = observed(&rig, &order, result).await;

                                let (kernel_answer, asked) = drive(&state, &|read| {
                                    let subject = if read.contains(&Needed::SubjectHold) {
                                        facts
                                    } else {
                                        NOT_READ
                                    };
                                    KInput::Sever {
                                        actor: relation,
                                        actor_kind: asker_kind,
                                        operator_mark,
                                        expected_version: 2,
                                        now_utc_ms: now,
                                        subject_item: subject.0,
                                        subject_claim: subject.1,
                                        claim_lease_expires_at_utc_ms: subject.2,
                                        host_answers_installed,
                                        store_holds_steps,
                                        holder_seat_end: if read.contains(&Needed::HolderSeatEnd) {
                                            seat_end
                                        } else {
                                            SeatEnd::NotAsked
                                        },
                                        asker_standing: if read.contains(&Needed::AskerStanding) {
                                            asker_standing.fact()
                                        } else {
                                            Standing::NotAsked
                                        },
                                        // The revision is read with the
                                        // subject.
                                        subject_revision: if read.contains(&Needed::SubjectHold) {
                                            item.revision
                                        } else {
                                            0
                                        },
                                    }
                                });
                                found.compare(
                                    &|| {
                                        format!(
                                            "a sever by {asker:?} ({asker_standing:?}) of an order held by a {holder_kind:?}, {subject:?} (lease out {lease_ran_out}), seat {host_seat_end:?}, host {host_answers_installed}, store holds {store_holds_steps}"
                                        )
                                    },
                                    service_answer,
                                    rig.asked(),
                                    kernel_answer,
                                    questions(
                                        &asked,
                                        offerer_kind,
                                        holder_kind,
                                        (asker_kind, asker_who),
                                    ),
                                );
                            }
                        }
                    }
                }
            }
        }
    }
    found.agreed();
    assert_eq!(found.compared, 2_592);
    assert_eq!(
        (
            found.moved_to(WorkOrderState::Severed),
            found.moved_to(WorkOrderState::Lapsed),
            found.refused("order_state_mismatch"),
            found.refused("authority_not_live"),
            found.refused("authority_fence_unsupported"),
            found.refused("not_offerer"),
        ),
        (16, 1_728, 312, 176, 72, 288),
        "severed, lapsed, a live holder, not live, no hold, a marked holder"
    );
    // What a sever does to the subject: at a seat end, asked in the
    // holder's own graph, it releases the gone holder's claim at the
    // revision read and stops the item's attention; asked by the other side
    // of an exchange as the order's offerer it ends the order alone; a
    // sever that records a lapse touches nothing and stops nothing.
    let mut acts: BTreeMap<(WorkOrderState, Vec<Act>, bool), u64> = BTreeMap::new();
    for (verdict, count) in &found.answers {
        if let Verdict::Moved {
            to, subject, stops, ..
        } = verdict
        {
            *acts.entry((*to, subject.clone(), *stops)).or_default() += count;
        }
    }
    assert_eq!(
        acts.into_iter().collect::<Vec<_>>(),
        vec![
            ((WorkOrderState::Lapsed, Vec::new(), false), 1_728),
            ((WorkOrderState::Severed, Vec::new(), false), 2),
            (
                (WorkOrderState::Severed, vec![Act::Release(HELD)], true),
                14
            ),
        ],
        "lapsed, severed across a pair, severed in the holder's graph"
    );
}

#[tokio::test]
async fn an_order_that_does_not_exist_is_answered_alike() {
    let missing = WorkOrderId::new("order-missing").unwrap();
    let absent = kernel_state(Phase::Absent, Kind::Principal, Kind::Principal, None);
    let inputs = [
        WorkOrderInput::accept(),
        WorkOrderInput::decline(WorkOrderReason::new(WorkOrderReasonCode::Unspecified)),
        WorkOrderInput::withdraw(),
        WorkOrderInput::close(WorkOrderCloseOutcome::Cancelled, Vec::new()),
        WorkOrderInput::sever(),
    ];
    let mut compared = 0_u64;
    for bound in [false, true] {
        for operator_mark in [false, true] {
            for input in &inputs {
                let rig = Rig::new(true);
                let service = rig.service(
                    bound.then(|| actor(Kind::Principal, "stranger")),
                    true,
                    operator_mark,
                );
                let service_answer = match service
                    .order_input(
                        WorkOrderInputRequest::new(missing.clone(), 1, input.clone()),
                        key("k1"),
                    )
                    .await
                {
                    Err(WorkOrderError::Refused(refusal)) => Verdict::Refused(refusal.code()),
                    other => panic!("the service answered {other:?}"),
                };
                let relation = if bound {
                    Relation::Neither
                } else {
                    Relation::Unbound
                };
                let (kernel_answer, asked) = drive(&absent, &|_| match input.kind() {
                    WorkOrderInputKind::Accept => KInput::Accept {
                        actor: relation,
                        expected_version: 1,
                        now_utc_ms: NOW,
                        host_answers_installed: true,
                        store_holds_steps: true,
                        acceptor_standing: Standing::NotAsked,
                        offerer_standing: Standing::NotAsked,
                        offered_subject: Offered::Proposed,
                        subject_revision: 0,
                        item_preconditions: Checks::NotAsked,
                    },
                    WorkOrderInputKind::Decline => KInput::Decline {
                        actor: relation,
                        expected_version: 1,
                        now_utc_ms: NOW,
                    },
                    WorkOrderInputKind::Withdraw => KInput::Withdraw {
                        actor: relation,
                        expected_version: 1,
                        now_utc_ms: NOW,
                    },
                    WorkOrderInputKind::Close => KInput::Close {
                        actor: relation,
                        expected_version: 1,
                        now_utc_ms: NOW,
                        subject_item: Item::NotRead,
                        subject_claim: Claim::NoClaim,
                        claim_lease_expires_at_utc_ms: None,
                        host_answers_installed: true,
                        store_holds_steps: true,
                        holder_standing: Standing::NotAsked,
                        outcome: CloseKind::Cancelled,
                        subject_revision: 0,
                        item_preconditions: Checks::NotAsked,
                    },
                    WorkOrderInputKind::Sever => KInput::Sever {
                        actor: relation,
                        actor_kind: Kind::Principal,
                        operator_mark,
                        expected_version: 1,
                        now_utc_ms: NOW,
                        subject_item: Item::NotRead,
                        subject_claim: Claim::NoClaim,
                        claim_lease_expires_at_utc_ms: None,
                        host_answers_installed: true,
                        store_holds_steps: true,
                        holder_seat_end: SeatEnd::NotAsked,
                        asker_standing: Standing::NotAsked,
                        subject_revision: 0,
                    },
                    other => panic!("{other:?} is no input of a party"),
                });
                assert!(asked.is_empty());
                assert!(rig.asked().is_empty());
                assert_eq!(
                    service_answer, kernel_answer,
                    "{input:?}, bound {bound}, mark {operator_mark}"
                );
                let expected = if bound {
                    "order_not_found"
                } else {
                    "actor_required"
                };
                assert_eq!(service_answer, Verdict::Refused(expected));
                compared += 1;
            }
        }
    }
    assert_eq!(compared, 20);
}

// ---------------------------------------------------------------------
// Row 5: an input that is wrong twice.
// ---------------------------------------------------------------------

/// What is wrong with the subject item of an input, beside whatever is
/// wrong with the host: each is one of the item's own preconditions, which
/// the order service checks itself and the kernel asks for where they run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ItemFault {
    /// The item to transfer is not in progress.
    NotInProgress,
    /// Another owner holds the item to transfer.
    AnotherHolds,
    /// The offerer's lease on the item to transfer ran out.
    LeaseRanOut,
    /// The item to transfer stands at another revision than the one named.
    RevisionMoved,
    /// Another offered order stands on the item to transfer.
    OfferPending,
    /// The offerer of a delegated child does not hold its parent item.
    ParentNotHeld,
    /// The order a new offer replaces does not exist.
    ReplacedUnknown,
    /// A completed closure names evidence the subject item does not hold.
    EvidenceUnknown,
}

impl ItemFault {
    /// The item's own refusal, by its wire code.
    fn code(self) -> &'static str {
        match self {
            Self::NotInProgress => "item_not_transferable",
            Self::AnotherHolds => "old_owner_mismatch",
            Self::LeaseRanOut => "old_owner_lease_expired",
            Self::RevisionMoved => "item_revision_moved",
            Self::OfferPending => "order_pending",
            Self::ParentNotHeld => "parent_not_held",
            Self::ReplacedUnknown => "order_not_found",
            Self::EvidenceUnknown => "evidence_unknown",
        }
    }

    /// Whether the fault is of an item a transfer names (the others are of
    /// an assignment's parent or of an order the offer replaces).
    fn of_a_transfer(self) -> bool {
        matches!(
            self,
            Self::NotInProgress
                | Self::AnotherHolds
                | Self::LeaseRanOut
                | Self::RevisionMoved
                | Self::OfferPending
        )
    }

    /// The item with this fault, as `owner` would have to hold it, and the
    /// revision an input names for it.
    async fn item(self, rig: &Rig, owner: &WorkOwnerKey) -> (WorkItem, u64) {
        let (subject, lease_ran_out) = match self {
            Self::NotInProgress => (Subject::Unclaimed, false),
            Self::AnotherHolds | Self::ParentNotHeld => (Subject::AnotherHolds, false),
            Self::LeaseRanOut => (Subject::HeldUnderALease, true),
            Self::RevisionMoved | Self::OfferPending => (Subject::Held, false),
            Self::ReplacedUnknown | Self::EvidenceUnknown => {
                panic!("{self:?} is no fault of an item made here")
            }
        };
        let item = stored_subject(rig, subject, lease_ran_out, owner).await;
        let named = match self {
            Self::RevisionMoved => item.revision + 1,
            _ => item.revision,
        };
        (item, named)
    }
}

/// What a host lacks for an input that stands on it, as (host answers
/// installed, the store holds an answer across its commit): no host
/// answers, no hold, neither; and the control, where nothing is lacking.
const LACKING: [(bool, bool); 4] = [(false, true), (true, false), (false, false), (true, true)];

/// The kernel's refusal for what the host lacks, where an input stands on
/// it: no host answers first, then the store's hold.
fn lacking_refusal(host_answers_installed: bool, store_holds_steps: bool) -> Option<&'static str> {
    match (host_answers_installed, store_holds_steps) {
        (false, _) => Some("authority_not_live"),
        (true, false) => Some("authority_fence_unsupported"),
        (true, true) => None,
    }
}

fn refusal_code(result: Result<WorkOrderOutcome, WorkOrderError>) -> &'static str {
    match result {
        Err(WorkOrderError::Refused(refusal)) => refusal.code(),
        other => panic!("the service answered {other:?}"),
    }
}

/// An input that is wrong twice, by one of the item's own preconditions
/// AND for want of a host or of a store that can hold an answer, is
/// answered by the item's own refusal, and the host is asked nothing. The
/// owner's rule: the offerer's own checks, the slot included, stand before
/// the acceptor is looked at; so the refusal does not depend on what kind
/// of party stands on the other side, nor on what the host lacks. The
/// kernel owns that order: with the preconditions not yet asked it asks
/// for them and refuses nothing of the host; told that they hold, it
/// answers what the host lacks. The service runs its checks exactly there
/// and answers their refusal itself.
#[tokio::test]
async fn an_input_that_is_wrong_twice_is_answered_by_the_item_s_own_refusal() {
    let asks = Verdict::Needs(Needed::ItemPreconditions);
    let mut compared = 0_u64;
    let mut preempted = 0_u64;

    // An OFFER by a principal of this graph, which stands on no answer
    // itself, to a principal, a mob member and the other side of an
    // exchange.
    let offer_faults = [
        ItemFault::NotInProgress,
        ItemFault::AnotherHolds,
        ItemFault::LeaseRanOut,
        ItemFault::RevisionMoved,
        ItemFault::OfferPending,
        ItemFault::ParentNotHeld,
        ItemFault::ReplacedUnknown,
    ];
    for fault in offer_faults {
        for acceptor_kind in Kind::ALL {
            // A transfer keeps its item in this graph: the request's own
            // shape refuses one to the other side of an exchange.
            if fault.of_a_transfer() && acceptor_kind == Kind::Counterpart {
                continue;
            }
            for (host_answers_installed, store_holds_steps) in LACKING {
                let rig = Rig::new(store_holds_steps);
                // Nothing is wrong with the acceptor itself.
                rig.host
                    .stand(acceptor_kind, "acceptor", HostStanding::Pinned);
                rig.host.applies.lock().unwrap().insert(
                    member_key("acceptor"),
                    WorkOfferApplyFact::AppliedInThisLoad(seat(PINNED)),
                );
                let offerer = principal_key("offerer");
                let to = designation(acceptor_kind, "acceptor");
                let request = match fault {
                    ItemFault::ParentNotHeld => {
                        let (parent, _) = fault.item(&rig, &offerer).await;
                        OfferWorkOrderRequest::assign(to, ProposedWorkItem::new("a child"))
                            .with_parent(WorkOrderParent::new(parent.id))
                    }
                    ItemFault::ReplacedUnknown => {
                        OfferWorkOrderRequest::assign(to, ProposedWorkItem::new("a second try"))
                            .with_supersedes(WorkOrderId::new("order-nowhere").unwrap())
                    }
                    _ => {
                        let (item, named) = fault.item(&rig, &offerer).await;
                        if fault == ItemFault::OfferPending {
                            // Another offer of the same item stands.
                            let first = rig
                                .service(Some(actor(Kind::Principal, "offerer")), false, false)
                                .offer_order(
                                    OfferWorkOrderRequest::transfer(
                                        designation(Kind::Principal, "somebody"),
                                        item.id.clone(),
                                        named,
                                    ),
                                    key("k0"),
                                )
                                .await;
                            assert!(
                                matches!(first, Ok(WorkOrderOutcome::Committed { .. })),
                                "{first:?}"
                            );
                        }
                        OfferWorkOrderRequest::transfer(to, item.id, named)
                    }
                };
                let now = ms_of(rig.now().await);
                let service = rig.service(
                    Some(actor(Kind::Principal, "offerer")),
                    host_answers_installed,
                    false,
                );
                let what = || {
                    format!(
                        "an offer with {fault:?} to a {acceptor_kind:?}, host {host_answers_installed}, store holds {store_holds_steps}"
                    )
                };
                assert_eq!(
                    refusal_code(service.offer_order(request, key("k1")).await),
                    fault.code(),
                    "{}",
                    what()
                );
                assert!(rig.asked().is_empty(), "{}: {:?}", what(), rig.asked());

                let absent = kernel_state(Phase::Absent, Kind::Principal, Kind::Principal, None);
                let kernel = |item_preconditions| {
                    Probe::at(absent.clone()).ask(KInput::Offer {
                        offerer_bound: true,
                        offerer_kind: Kind::Principal,
                        acceptor_is_offerer: false,
                        now_utc_ms: now,
                        offer_expires_at_utc_ms: None,
                        host_answers_installed,
                        store_holds_steps,
                        offerer_standing: Standing::NotAsked,
                        acceptor_kind,
                        acceptor_answer: kernel::WorkOrderAcceptorAnswer::NotAsked,
                        acceptor_apply: kernel::WorkOrderApplyAnswer::NotAsked,
                        item_preconditions,
                    })
                };
                assert_eq!(kernel(Checks::NotAsked), asks, "{}", what());
                // What the item's own refusal stands before: told that the
                // preconditions hold, the kernel answers what the host
                // lacks for an acceptor that stands on it.
                match (
                    acceptor_kind,
                    lacking_refusal(host_answers_installed, store_holds_steps),
                ) {
                    (Kind::Member | Kind::Counterpart, Some(code)) => {
                        assert_eq!(kernel(Checks::Hold), Verdict::Refused(code), "{}", what());
                        preempted += 1;
                    }
                    (Kind::Member | Kind::Counterpart, None) => {
                        assert_eq!(
                            kernel(Checks::Hold),
                            Verdict::Needs(Needed::AcceptorAnswers),
                            "{}",
                            what()
                        );
                    }
                    (Kind::Principal, _) => {
                        assert!(
                            matches!(
                                kernel(Checks::Hold),
                                Verdict::Moved {
                                    to: WorkOrderState::Offered,
                                    ..
                                }
                            ),
                            "{}",
                            what()
                        );
                    }
                }
                compared += 1;
            }
        }
    }

    // An ACCEPT by a mob member, which stands on the host, of an offer of a
    // principal of this graph.
    let accept_faults = [
        ItemFault::NotInProgress,
        ItemFault::AnotherHolds,
        ItemFault::LeaseRanOut,
        ItemFault::RevisionMoved,
        ItemFault::ParentNotHeld,
    ];
    for fault in accept_faults {
        for (host_answers_installed, store_holds_steps) in LACKING {
            let rig = Rig::new(store_holds_steps);
            rig.host
                .stand(Kind::Member, "acceptor", HostStanding::Pinned);
            let offerer = principal_key("offerer");
            let state = kernel_state(Phase::Offered, Kind::Principal, Kind::Member, None);
            let (item, named) = fault.item(&rig, &offerer).await;
            let (order, offered, pinned) = if fault.of_a_transfer() {
                let mut order = record(&state, WorkOrderSubject::item(item.id.clone(), named));
                order.kind = WorkOrderKind::Transfer;
                (order, Offered::Existing, named)
            } else {
                let mut order = record(&state, proposed());
                order.parent = Some(WorkOrderParent::new(item.id.clone()));
                (order, Offered::Proposed, 0)
            };
            rig.put(&order).await;
            let now = ms_of(rig.now().await);
            let service = rig.service(
                Some(actor(Kind::Member, "acceptor")),
                host_answers_installed,
                false,
            );
            let what = || {
                format!(
                    "an accept with {fault:?}, host {host_answers_installed}, store holds {store_holds_steps}"
                )
            };
            let result = service
                .order_input(
                    WorkOrderInputRequest::new(order.id.clone(), 1, WorkOrderInput::accept()),
                    key("k1"),
                )
                .await;
            assert_eq!(refusal_code(result), fault.code(), "{}", what());
            assert!(rig.asked().is_empty(), "{}: {:?}", what(), rig.asked());
            assert_eq!(
                rig.stored(&order.id).await,
                Some(order.clone()),
                "{}",
                what()
            );

            let kernel = |item_preconditions| {
                Probe::at(state.clone()).ask(KInput::Accept {
                    actor: Relation::Acceptor,
                    expected_version: 1,
                    now_utc_ms: now,
                    host_answers_installed,
                    store_holds_steps,
                    acceptor_standing: Standing::NotAsked,
                    offerer_standing: Standing::NotAsked,
                    offered_subject: offered,
                    subject_revision: pinned,
                    item_preconditions,
                })
            };
            assert_eq!(kernel(Checks::NotAsked), asks, "{}", what());
            match lacking_refusal(host_answers_installed, store_holds_steps) {
                Some(code) => {
                    assert_eq!(kernel(Checks::Hold), Verdict::Refused(code), "{}", what());
                    preempted += 1;
                }
                None => assert_eq!(
                    kernel(Checks::Hold),
                    Verdict::Needs(Needed::AcceptorStanding),
                    "{}",
                    what()
                ),
            }
            compared += 1;
        }
    }

    // A CLOSURE by a mob member that holds its subject: a completed closure
    // names evidence the item does not hold.
    for (host_answers_installed, store_holds_steps) in LACKING {
        let fault = ItemFault::EvidenceUnknown;
        let rig = Rig::new(store_holds_steps);
        rig.host
            .stand(Kind::Member, "acceptor", HostStanding::Pinned);
        let holder = member_key("acceptor");
        let state = kernel_state(Phase::Accepted, Kind::Principal, Kind::Member, None);
        let item = stored_subject(&rig, Subject::Held, false, &holder).await;
        let order = record(
            &state,
            WorkOrderSubject::item(item.id.clone(), item.revision),
        );
        rig.put(&order).await;
        let now = ms_of(rig.now().await);
        let facts = subject_facts(&item, &holder);
        let service = rig.service(
            Some(actor(Kind::Member, "acceptor")),
            host_answers_installed,
            false,
        );
        let what = || {
            format!(
                "a closure with {fault:?}, host {host_answers_installed}, store holds {store_holds_steps}"
            )
        };
        let result = service
            .order_input(
                WorkOrderInputRequest::new(
                    order.id.clone(),
                    2,
                    WorkOrderInput::close(
                        WorkOrderCloseOutcome::Completed,
                        vec![WorkOrderEvidenceRef::item("no-such-evidence")],
                    ),
                ),
                key("k1"),
            )
            .await;
        assert_eq!(refusal_code(result), fault.code(), "{}", what());
        assert!(rig.asked().is_empty(), "{}: {:?}", what(), rig.asked());
        assert_eq!(
            rig.stored(&order.id).await,
            Some(order.clone()),
            "{}",
            what()
        );

        let kernel = |item_preconditions| {
            Probe::at(state.clone()).ask(KInput::Close {
                actor: Relation::Acceptor,
                expected_version: 2,
                now_utc_ms: now,
                subject_item: facts.0,
                subject_claim: facts.1,
                claim_lease_expires_at_utc_ms: facts.2,
                host_answers_installed,
                store_holds_steps,
                holder_standing: Standing::NotAsked,
                outcome: CloseKind::Completed,
                subject_revision: item.revision,
                item_preconditions,
            })
        };
        assert_eq!(kernel(Checks::NotAsked), asks, "{}", what());
        match lacking_refusal(host_answers_installed, store_holds_steps) {
            Some(code) => {
                assert_eq!(kernel(Checks::Hold), Verdict::Refused(code), "{}", what());
                preempted += 1;
            }
            None => assert_eq!(
                kernel(Checks::Hold),
                Verdict::Needs(Needed::AcceptorStanding),
                "{}",
                what()
            ),
        }
        compared += 1;
    }

    // Offers: five transfer faults to two kinds of acceptor and two other
    // faults to three, each under four states of the host: 64. Accepts:
    // five faults under four: 20. Closures: 4.
    assert_eq!(compared, 88);
    // Of those, the inputs the host's side would have refused had the
    // item's own preconditions not stood before it: an acceptor (or, at an
    // accept and a closure, the acting member) that stands on the host,
    // under each of the three ways the host lacks. Offers: seven faults to
    // a member and two to an exchange, under three: 27. Accepts: 15.
    // Closures: 3.
    assert_eq!(preempted, 45);
}

/// What a host answers about the caller's own seat where that answer is
/// wrong for the caller: nothing (the seat is gone) or another generation
/// (the seat was replaced).
const WRONG_ANSWERS: [HostStanding; 2] = [HostStanding::NoAnswer, HostStanding::Other];

/// Make the host answer `standing` about the seat of the member `who` from
/// here on, and forget what it was asked while the row prepared its item.
fn restand(rig: &Rig, who: &str, standing: HostStanding) {
    rig.host.seats.lock().unwrap().remove(&member_key(who));
    rig.host.stand(Kind::Member, who, standing);
    rig.host.asked.lock().unwrap().clear();
}

/// An input that is wrong twice, by one of the item's own preconditions
/// AND by what an installed host ANSWERS about the caller's own seat (gone,
/// or replaced), is answered in the order the kernel's arms run, which is
/// the order the service had before it asked the kernel:
///
/// - at an OFFER the offerer's own standing comes first. A member whose
///   seat is gone or was replaced, offering an item that also fails, is
///   answered `authority_not_live`, and learns nothing about the item; a
///   member that stands is answered the item's own refusal. Either way the
///   host was asked the offerer's seat and nothing else: nothing about the
///   acceptor, whatever its kind;
/// - at an ACCEPT and a CLOSURE the item's preconditions come first: the
///   item's own refusal answers and the host is asked nothing, though the
///   caller's seat is gone or was replaced.
///
/// The kernel owns that order: at an offer it asks for the offerer's
/// standing before it asks for the preconditions, and refuses on a wrong
/// standing whatever the preconditions are; at an accept and a closure it
/// asks for the preconditions whatever the caller's standing is, and
/// refuses on the standing only once told that they hold.
#[tokio::test]
async fn an_item_that_fails_and_a_seat_the_host_answers_wrongly_are_answered_in_the_arms_order() {
    let asks = Verdict::Needs(Needed::ItemPreconditions);
    let not_live = Verdict::Refused("authority_not_live");
    let mut compared = 0_u64;
    let mut authority_first = 0_u64;
    let mut item_first = 0_u64;

    // An OFFER by a mob member, to a principal, a mob member and the other
    // side of an exchange, each of which stands.
    let offerer = member_key("offerer");
    let the_offerer_s_seat = vec![format!("seat {}", offerer.canonical())];
    let offer_faults = [
        ItemFault::NotInProgress,
        ItemFault::AnotherHolds,
        ItemFault::LeaseRanOut,
        ItemFault::RevisionMoved,
        ItemFault::OfferPending,
        ItemFault::ParentNotHeld,
        ItemFault::ReplacedUnknown,
    ];
    for fault in offer_faults {
        for acceptor_kind in Kind::ALL {
            // A transfer keeps its item in this graph: the request's own
            // shape refuses one to the other side of an exchange.
            if fault.of_a_transfer() && acceptor_kind == Kind::Counterpart {
                continue;
            }
            for standing in HostStanding::ALL {
                let rig = Rig::new(true);
                rig.host
                    .stand(acceptor_kind, "acceptor", HostStanding::Pinned);
                rig.host.applies.lock().unwrap().insert(
                    member_key("acceptor"),
                    WorkOfferApplyFact::AppliedInThisLoad(seat(PINNED)),
                );
                // The offerer stands while the row prepares its item.
                rig.host
                    .stand(Kind::Member, "offerer", HostStanding::Pinned);
                let to = designation(acceptor_kind, "acceptor");
                let request = match fault {
                    ItemFault::ParentNotHeld => {
                        let (parent, _) = fault.item(&rig, &offerer).await;
                        OfferWorkOrderRequest::assign(to, ProposedWorkItem::new("a child"))
                            .with_parent(WorkOrderParent::new(parent.id))
                    }
                    ItemFault::ReplacedUnknown => {
                        OfferWorkOrderRequest::assign(to, ProposedWorkItem::new("a second try"))
                            .with_supersedes(WorkOrderId::new("order-nowhere").unwrap())
                    }
                    _ => {
                        let (item, named) = fault.item(&rig, &offerer).await;
                        if fault == ItemFault::OfferPending {
                            // Another offer of the same item stands.
                            let first = rig
                                .service(Some(actor(Kind::Member, "offerer")), true, false)
                                .offer_order(
                                    OfferWorkOrderRequest::transfer(
                                        designation(Kind::Principal, "somebody"),
                                        item.id.clone(),
                                        named,
                                    ),
                                    key("k0"),
                                )
                                .await;
                            assert!(
                                matches!(first, Ok(WorkOrderOutcome::Committed { .. })),
                                "{first:?}"
                            );
                        }
                        OfferWorkOrderRequest::transfer(to, item.id, named)
                    }
                };
                restand(&rig, "offerer", standing);
                let now = ms_of(rig.now().await);
                let service = rig.service(Some(actor(Kind::Member, "offerer")), true, false);
                let what = || {
                    format!(
                        "an offer with {fault:?} by a member whose seat the host answers {standing:?}, to a {acceptor_kind:?}"
                    )
                };
                let expected = match standing {
                    HostStanding::Pinned => fault.code(),
                    HostStanding::NoAnswer | HostStanding::Other => "authority_not_live",
                };
                assert_eq!(
                    refusal_code(service.offer_order(request, key("k1")).await),
                    expected,
                    "{}",
                    what()
                );
                assert_eq!(rig.asked(), the_offerer_s_seat, "{}", what());

                let absent = kernel_state(Phase::Absent, Kind::Principal, Kind::Principal, None);
                let kernel = |offerer_standing, item_preconditions| {
                    Probe::at(absent.clone()).ask(KInput::Offer {
                        offerer_bound: true,
                        offerer_kind: Kind::Member,
                        acceptor_is_offerer: false,
                        now_utc_ms: now,
                        offer_expires_at_utc_ms: None,
                        host_answers_installed: true,
                        store_holds_steps: true,
                        offerer_standing,
                        acceptor_kind,
                        acceptor_answer: kernel::WorkOrderAcceptorAnswer::NotAsked,
                        acceptor_apply: kernel::WorkOrderApplyAnswer::NotAsked,
                        item_preconditions,
                    })
                };
                // The offerer's standing is asked for before the item's
                // preconditions are.
                assert_eq!(
                    kernel(Standing::NotAsked, Checks::NotAsked),
                    Verdict::Needs(Needed::OffererStanding),
                    "{}",
                    what()
                );
                match standing {
                    HostStanding::Pinned => {
                        assert_eq!(
                            kernel(standing.fact(), Checks::NotAsked),
                            asks,
                            "{}",
                            what()
                        );
                        item_first += 1;
                    }
                    HostStanding::NoAnswer | HostStanding::Other => {
                        for checks in Checks::ALL {
                            assert_eq!(kernel(standing.fact(), checks), not_live, "{}", what());
                        }
                        authority_first += 1;
                    }
                }
                compared += 1;
            }
        }
    }

    // An ACCEPT by a mob member whose seat is gone or was replaced, of an
    // offer of a principal of this graph.
    let accept_faults = [
        ItemFault::NotInProgress,
        ItemFault::AnotherHolds,
        ItemFault::LeaseRanOut,
        ItemFault::RevisionMoved,
        ItemFault::ParentNotHeld,
    ];
    for fault in accept_faults {
        for standing in WRONG_ANSWERS {
            let rig = Rig::new(true);
            rig.host.stand(Kind::Member, "acceptor", standing);
            let state = kernel_state(Phase::Offered, Kind::Principal, Kind::Member, None);
            let (item, named) = fault.item(&rig, &principal_key("offerer")).await;
            let (order, offered, pinned) = if fault.of_a_transfer() {
                let mut order = record(&state, WorkOrderSubject::item(item.id.clone(), named));
                order.kind = WorkOrderKind::Transfer;
                (order, Offered::Existing, named)
            } else {
                let mut order = record(&state, proposed());
                order.parent = Some(WorkOrderParent::new(item.id.clone()));
                (order, Offered::Proposed, 0)
            };
            rig.put(&order).await;
            let now = ms_of(rig.now().await);
            let service = rig.service(Some(actor(Kind::Member, "acceptor")), true, false);
            let what = || {
                format!(
                    "an accept with {fault:?} by a member whose seat the host answers {standing:?}"
                )
            };
            let result = service
                .order_input(
                    WorkOrderInputRequest::new(order.id.clone(), 1, WorkOrderInput::accept()),
                    key("k1"),
                )
                .await;
            assert_eq!(refusal_code(result), fault.code(), "{}", what());
            assert!(rig.asked().is_empty(), "{}: {:?}", what(), rig.asked());
            assert_eq!(
                rig.stored(&order.id).await,
                Some(order.clone()),
                "{}",
                what()
            );

            let kernel = |acceptor_standing, item_preconditions| {
                Probe::at(state.clone()).ask(KInput::Accept {
                    actor: Relation::Acceptor,
                    expected_version: 1,
                    now_utc_ms: now,
                    host_answers_installed: true,
                    store_holds_steps: true,
                    acceptor_standing,
                    offerer_standing: Standing::NotAsked,
                    offered_subject: offered,
                    subject_revision: pinned,
                    item_preconditions,
                })
            };
            // The preconditions are asked for whatever the caller's
            // standing is; the standing refuses only behind them.
            for acceptor_standing in [Standing::NotAsked, standing.fact()] {
                assert_eq!(
                    kernel(acceptor_standing, Checks::NotAsked),
                    asks,
                    "{}",
                    what()
                );
            }
            assert_eq!(
                kernel(Standing::NotAsked, Checks::Hold),
                Verdict::Needs(Needed::AcceptorStanding),
                "{}",
                what()
            );
            assert_eq!(
                kernel(standing.fact(), Checks::Hold),
                not_live,
                "{}",
                what()
            );
            item_first += 1;
            compared += 1;
        }
    }

    // A CLOSURE by a mob member that holds its subject and whose seat is
    // gone or was replaced: a completed closure names evidence the item
    // does not hold.
    for standing in WRONG_ANSWERS {
        let fault = ItemFault::EvidenceUnknown;
        let rig = Rig::new(true);
        rig.host.stand(Kind::Member, "acceptor", standing);
        let holder = member_key("acceptor");
        let state = kernel_state(Phase::Accepted, Kind::Principal, Kind::Member, None);
        let item = stored_subject(&rig, Subject::Held, false, &holder).await;
        let order = record(
            &state,
            WorkOrderSubject::item(item.id.clone(), item.revision),
        );
        rig.put(&order).await;
        let now = ms_of(rig.now().await);
        let facts = subject_facts(&item, &holder);
        let service = rig.service(Some(actor(Kind::Member, "acceptor")), true, false);
        let what = || {
            format!("a closure with {fault:?} by a member whose seat the host answers {standing:?}")
        };
        let result = service
            .order_input(
                WorkOrderInputRequest::new(
                    order.id.clone(),
                    2,
                    WorkOrderInput::close(
                        WorkOrderCloseOutcome::Completed,
                        vec![WorkOrderEvidenceRef::item("no-such-evidence")],
                    ),
                ),
                key("k1"),
            )
            .await;
        assert_eq!(refusal_code(result), fault.code(), "{}", what());
        assert!(rig.asked().is_empty(), "{}: {:?}", what(), rig.asked());
        assert_eq!(
            rig.stored(&order.id).await,
            Some(order.clone()),
            "{}",
            what()
        );

        let kernel = |holder_standing, item_preconditions| {
            Probe::at(state.clone()).ask(KInput::Close {
                actor: Relation::Acceptor,
                expected_version: 2,
                now_utc_ms: now,
                subject_item: facts.0,
                subject_claim: facts.1,
                claim_lease_expires_at_utc_ms: facts.2,
                host_answers_installed: true,
                store_holds_steps: true,
                holder_standing,
                outcome: CloseKind::Completed,
                subject_revision: item.revision,
                item_preconditions,
            })
        };
        for holder_standing in [Standing::NotAsked, standing.fact()] {
            assert_eq!(
                kernel(holder_standing, Checks::NotAsked),
                asks,
                "{}",
                what()
            );
        }
        assert_eq!(
            kernel(Standing::NotAsked, Checks::Hold),
            Verdict::Needs(Needed::AcceptorStanding),
            "{}",
            what()
        );
        assert_eq!(
            kernel(standing.fact(), Checks::Hold),
            not_live,
            "{}",
            what()
        );
        item_first += 1;
        compared += 1;
    }

    // Offers: five transfer faults to two kinds of acceptor and two other
    // faults to three, each under three answers about the offerer's seat:
    // 48. Accepts: five faults under two wrong answers: 10. Closures: 2.
    assert_eq!(compared, 60);
    // The authority refusal answered, and nothing of the item: the offers
    // of a member whose seat is gone or was replaced, 16 under two answers.
    assert_eq!(authority_first, 32);
    // The item's own refusal answered: the offers of a member that stands
    // (16), and every accept and closure (12), where the caller's own
    // standing comes behind the item's preconditions.
    assert_eq!(item_first, 28);
}

// ---------------------------------------------------------------------
// Row 6: a stored record that is no state of the machine.
// ---------------------------------------------------------------------

/// A stored order whose state and version the machine's invariants do not
/// admit together (an offered order at version 2, an accepted one at
/// version 3) is no state of the lifecycle machine. No commit of the
/// service writes one; a store that holds one is damaged. Every input on
/// it, and an offer that would replace it, is a store fault that asks the
/// host nothing and writes nothing: the shell rebuilds the machine from
/// the record as stored and maps no such record onto a state the machine
/// would decide from. A READ still answers: it reads the record's state and
/// version as stored, and its standing as `not_classified`, a value of its
/// own. Nobody could classify the record, so the read does not say that the
/// order stands as its state says: a read records nothing and refuses
/// nothing, and it does not answer `current` for a fact nobody established.
///
/// RED before the read had that value: it answered `current`.
#[tokio::test]
async fn a_stored_record_that_is_no_machine_state_faults_every_input_and_is_read_as_stored() {
    let mut faulted = 0_u64;
    let mut reads = 0_u64;
    // The phase, the version stored with it, and the version the machine
    // gives that phase.
    for (phase, stored_version, proper_version) in
        [(Phase::Offered, 2_u64, 1_u64), (Phase::Accepted, 3, 2)]
    {
        let rig = Rig::new(true);
        rig.host
            .stand(Kind::Member, "acceptor", HostStanding::Pinned);
        let holder = member_key("acceptor");
        let state = KState {
            version: stored_version,
            ..kernel_state(phase, Kind::Principal, Kind::Member, None)
        };
        assert!(
            Authority::recover_from_state(state.clone()).is_err(),
            "{state:?} is no state of the machine"
        );
        // An accepted order holds an item: one its holder holds.
        let subject = match phase {
            Phase::Accepted => {
                let item = stored_subject(&rig, Subject::Held, false, &holder).await;
                WorkOrderSubject::item(item.id, item.revision)
            }
            _ => proposed(),
        };
        let order = record(&state, subject);
        assert_eq!(order.version, stored_version);
        rig.put(&order).await;
        let now = rig.now().await;

        let is_the_fault =
            |result: Result<WorkOrderOutcome, WorkOrderError>, what: &str| match result {
                Err(WorkOrderError::Graph(WorkGraphError::Store(message))) => assert!(
                    message.contains("no state of its lifecycle machine"),
                    "{what} on {state:?}: {message}"
                ),
                other => panic!("{what} on {state:?} was answered {other:?}"),
            };

        // Every input of a party and of the operator, naming the version
        // stored and the version the phase would have.
        let acceptor = || Some(actor(Kind::Member, "acceptor"));
        let offerer = || Some(actor(Kind::Principal, "offerer"));
        let operator = || Some(actor(Kind::Principal, "operator"));
        let inputs = [
            ("an accept", acceptor(), false, WorkOrderInput::accept()),
            (
                "a decline",
                acceptor(),
                false,
                WorkOrderInput::decline(WorkOrderReason::new(WorkOrderReasonCode::Unspecified)),
            ),
            ("a withdrawal", offerer(), false, WorkOrderInput::withdraw()),
            (
                "a closure",
                acceptor(),
                false,
                WorkOrderInput::close(WorkOrderCloseOutcome::Cancelled, Vec::new()),
            ),
            ("a sever", operator(), true, WorkOrderInput::sever()),
        ];
        for (what, by, operator_mark, input) in &inputs {
            for expected_version in [stored_version, proper_version] {
                let service = rig.service(by.clone(), true, *operator_mark);
                let result = service
                    .order_input(
                        WorkOrderInputRequest::new(
                            order.id.clone(),
                            expected_version,
                            input.clone(),
                        ),
                        key(&format!("k-{faulted}")),
                    )
                    .await;
                is_the_fault(result, what);
                faulted += 1;
            }
        }
        // An offer of the same offerer that would replace it.
        let replacing = rig
            .service(offerer(), true, false)
            .offer_order(
                OfferWorkOrderRequest::assign(
                    designation(Kind::Principal, "somebody"),
                    ProposedWorkItem::new("a second try"),
                )
                .with_supersedes(order.id.clone()),
                key("k-replacing"),
            )
            .await;
        is_the_fault(replacing, "a replacing offer");
        faulted += 1;

        // Nothing was asked of the host, and nothing was written.
        assert!(rig.asked().is_empty(), "{state:?}: {:?}", rig.asked());
        assert_eq!(rig.stored(&order.id).await, Some(order.clone()));

        // A read reads the record's state and version as stored, and says
        // that nobody could classify how it stands.
        for reader in [acceptor(), offerer()] {
            let read = rig
                .service(reader, true, false)
                .get_order(&order.id)
                .await
                .unwrap();
            assert_eq!(
                (read.state, read.version, read.standing),
                (
                    order.state,
                    stored_version,
                    WorkOrderStanding::NotClassified
                ),
                "{state:?}"
            );
            reads += 1;
        }
        assert_eq!(
            standing_at(&order, None, now),
            WorkOrderStanding::NotClassified,
            "{state:?}"
        );
        assert!(rig.asked().is_empty(), "{state:?}: {:?}", rig.asked());
    }
    // Two records, five inputs at two versions and one replacing offer
    // each: 22 faults; two readers each: 4 reads.
    assert_eq!((faulted, reads), (22, 4));
}

// ---------------------------------------------------------------------
// Row 7: an order has a party of this graph.
// ---------------------------------------------------------------------

/// An offer by the other side of an exchange to the other side of an
/// exchange (another exchange, another party of its own, or itself) is no
/// order of this graph. The service answers invalid input, as for an offer
/// to oneself, asks the host NOTHING (not the offerer's own declaration
/// either) and writes nothing, whatever the host installs and answers and
/// whatever the store holds. The kernel decides it on the request's own
/// two parties, before it asks for any fact.
///
/// A NAMED DIFFERENCE from the service before it asked the kernel: that
/// one admitted such an offer on two host answers (the offerer's
/// declaration and the acceptor's), so the other side of one exchange
/// could also learn from the answer whether another exchange is declared
/// here. The design's answer: no such
/// order is meant to exist; an order held by this graph has a party of
/// this graph.
///
/// And a stored order with the other side on both ends is no state of the
/// machine: an input on it is a store fault and a read says that its
/// standing is not classified (row 6).
#[tokio::test]
async fn an_offer_between_two_parties_of_other_graphs_is_no_order_and_asks_no_host() {
    let no_party = KEffect::InputInvalid {
        reason: kernel::WorkOrderLifecycleInvalid::NoPartyOfThisGraph,
    };
    let acceptors = [
        // The other side of another exchange.
        (designation(Kind::Counterpart, "acceptor"), false),
        // Another party of the offerer's own exchange.
        (
            WorkOrderParty::counterpart(exchange_of("offerer"), PINNED, party_ref("acceptor"))
                .designation(),
            false,
        ),
        // The offerer itself.
        (designation(Kind::Counterpart, "offerer"), true),
    ];
    let mut compared = 0_u64;
    for (to, acceptor_is_offerer) in &acceptors {
        for host_answers_installed in [true, false] {
            for store_holds_steps in [true, false] {
                for offerer_standing in HostStanding::ALL {
                    for acceptor_declared in [true, false] {
                        let rig = Rig::new(store_holds_steps);
                        rig.host
                            .stand(Kind::Counterpart, "offerer", offerer_standing);
                        if acceptor_declared {
                            rig.host
                                .stand(Kind::Counterpart, "acceptor", HostStanding::Pinned);
                        }
                        let now = ms_of(rig.now().await);
                        let what = || {
                            format!(
                                "an offer by the other side to {to:?}, host {host_answers_installed}, store holds {store_holds_steps}, offerer {offerer_standing:?}, acceptor declared {acceptor_declared}"
                            )
                        };
                        let result = rig
                            .service(
                                Some(actor(Kind::Counterpart, "offerer")),
                                host_answers_installed,
                                false,
                            )
                            .offer_order(
                                OfferWorkOrderRequest::assign(
                                    to.clone(),
                                    ProposedWorkItem::new("write the report"),
                                ),
                                key("k1"),
                            )
                            .await;
                        match result {
                            Err(WorkOrderError::Graph(WorkGraphError::InvalidInput(message))) => {
                                assert!(
                                    message.contains("a work order has a party of this graph"),
                                    "{}: {message}",
                                    what()
                                );
                            }
                            other => panic!("{}: the service answered {other:?}", what()),
                        }
                        assert!(rig.asked().is_empty(), "{}: {:?}", what(), rig.asked());
                        assert!(
                            rig.store.inner.read().await.orders.is_empty(),
                            "{}: an order was written",
                            what()
                        );

                        // The kernel, asked with no later fact and with
                        // every later fact as the host would give it.
                        let absent =
                            kernel_state(Phase::Absent, Kind::Principal, Kind::Principal, None);
                        for asked_facts in [false, true] {
                            let mut authority =
                                Authority::recover_from_state(absent.clone()).unwrap();
                            let transition = kernel::WorkOrderLifecycleMachineMutator::apply(
                                &mut authority,
                                KInput::Offer {
                                    offerer_bound: true,
                                    offerer_kind: Kind::Counterpart,
                                    acceptor_is_offerer: *acceptor_is_offerer,
                                    now_utc_ms: now,
                                    offer_expires_at_utc_ms: None,
                                    host_answers_installed,
                                    store_holds_steps,
                                    offerer_standing: if asked_facts {
                                        offerer_standing.fact()
                                    } else {
                                        Standing::NotAsked
                                    },
                                    acceptor_kind: Kind::Counterpart,
                                    acceptor_answer: match (asked_facts, acceptor_declared) {
                                        (false, _) => kernel::WorkOrderAcceptorAnswer::NotAsked,
                                        (true, true) => kernel::WorkOrderAcceptorAnswer::Present,
                                        (true, false) => kernel::WorkOrderAcceptorAnswer::Absent,
                                    },
                                    acceptor_apply: kernel::WorkOrderApplyAnswer::NotAsked,
                                    item_preconditions: if asked_facts {
                                        Checks::Hold
                                    } else {
                                        Checks::NotAsked
                                    },
                                },
                            )
                            .unwrap();
                            assert_eq!(
                                transition.effects(),
                                std::slice::from_ref(&no_party),
                                "{}",
                                what()
                            );
                            assert_eq!(authority.state(), &absent, "{}", what());
                        }
                        compared += 1;
                    }
                }
            }
        }
    }
    // Three acceptors, a host installed or not, a store that holds or not,
    // three answers about the offerer and two about the acceptor.
    assert_eq!(compared, 72);

    // A stored order with the other side on both ends: no state of the
    // machine; an input faults and writes nothing, a read reads its state
    // and version as stored and its standing as not classified.
    let rig = Rig::new(true);
    rig.host
        .stand(Kind::Counterpart, "offerer", HostStanding::Pinned);
    rig.host
        .stand(Kind::Counterpart, "acceptor", HostStanding::Pinned);
    let state = kernel_state(Phase::Offered, Kind::Counterpart, Kind::Counterpart, None);
    assert!(Authority::recover_from_state(state.clone()).is_err());
    let order = record(&state, proposed());
    rig.put(&order).await;
    let by_the_acceptor = rig.service(Some(actor(Kind::Counterpart, "acceptor")), true, false);
    match by_the_acceptor
        .order_input(
            WorkOrderInputRequest::new(order.id.clone(), 1, WorkOrderInput::accept()),
            key("k1"),
        )
        .await
    {
        Err(WorkOrderError::Graph(WorkGraphError::Store(message))) => assert!(
            message.contains("no state of its lifecycle machine"),
            "{message}"
        ),
        other => panic!("an accept of it was answered {other:?}"),
    }
    assert!(rig.asked().is_empty(), "{:?}", rig.asked());
    assert_eq!(rig.stored(&order.id).await, Some(order.clone()));
    let read = by_the_acceptor.get_order(&order.id).await.unwrap();
    assert_eq!(
        (read.state, read.version, read.standing),
        (WorkOrderState::Offered, 1, WorkOrderStanding::NotClassified)
    );
}

// ---------------------------------------------------------------------
// Row 9: a half that holds a request to take its offer back.
// ---------------------------------------------------------------------

/// The phases a sending half that holds a request can stand in, each at its
/// version: the request is a version of its own, so every phase stands one
/// version later than on a half without one. (Superseded, expired and
/// lapsed are not among them: an offer the other side decides ends only by
/// that side's decision or a sever.)
const REQUESTED: [(Phase, u64); 7] = [
    (Phase::Offered, 2),
    (Phase::Accepted, 3),
    (Phase::Declined, 3),
    (Phase::Withdrawn, 3),
    (Phase::Closed, 4),
    (Phase::Severed, 3),
    (Phase::Severed, 4),
];

/// One input of a party on such a half.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Attempt {
    /// The offerer withdraws again: a second request.
    OffererWithdraws,
    /// The other side withdraws: it honours the request.
    AcceptorWithdraws,
    Accepts,
    Declines,
    Closes,
    /// The other side reports that its holder's seat ended.
    AcceptorSevers,
    OffererSevers,
}

impl Attempt {
    const ALL: [Self; 7] = [
        Self::OffererWithdraws,
        Self::AcceptorWithdraws,
        Self::Accepts,
        Self::Declines,
        Self::Closes,
        Self::AcceptorSevers,
        Self::OffererSevers,
    ];

    fn by_the_offerer(self) -> bool {
        matches!(self, Self::OffererWithdraws | Self::OffererSevers)
    }

    fn input(self) -> WorkOrderInput {
        match self {
            Self::OffererWithdraws | Self::AcceptorWithdraws => WorkOrderInput::withdraw(),
            Self::Accepts => WorkOrderInput::accept(),
            Self::Declines => WorkOrderInput::decline(WorkOrderReason::default()),
            Self::Closes => WorkOrderInput::close(WorkOrderCloseOutcome::Failed, Vec::new()),
            Self::AcceptorSevers | Self::OffererSevers => WorkOrderInput::sever(),
        }
    }

    /// The kernel's input for this attempt, with each later fact stated
    /// only once the kernel named it. A sending half has no item of this
    /// graph: the subject is never read and no seat end is asked.
    #[allow(clippy::too_many_arguments)]
    fn kernel_input(
        self,
        expected_version: u64,
        now_utc_ms: u64,
        host_answers_installed: bool,
        store_holds_steps: bool,
        offerer_kind: Kind,
        acceptor_standing: HostStanding,
        read: &BTreeSet<Needed>,
    ) -> KInput {
        let revealed = |need: Needed, standing: Standing| {
            if read.contains(&need) {
                standing
            } else {
                Standing::NotAsked
            }
        };
        let sever = |actor: Relation, actor_kind: Kind, asker_standing: Standing| KInput::Sever {
            actor,
            actor_kind,
            operator_mark: false,
            expected_version,
            now_utc_ms,
            subject_item: NOT_READ.0,
            subject_claim: NOT_READ.1,
            claim_lease_expires_at_utc_ms: NOT_READ.2,
            host_answers_installed,
            store_holds_steps,
            holder_seat_end: SeatEnd::NotAsked,
            asker_standing: revealed(Needed::AskerStanding, asker_standing),
            subject_revision: 0,
        };
        match self {
            Self::OffererWithdraws => KInput::Withdraw {
                actor: Relation::Offerer,
                expected_version,
                now_utc_ms,
            },
            Self::AcceptorWithdraws => KInput::Withdraw {
                actor: Relation::Acceptor,
                expected_version,
                now_utc_ms,
            },
            Self::Declines => KInput::Decline {
                actor: Relation::Acceptor,
                expected_version,
                now_utc_ms,
            },
            Self::Accepts => KInput::Accept {
                actor: Relation::Acceptor,
                expected_version,
                now_utc_ms,
                host_answers_installed,
                store_holds_steps,
                acceptor_standing: revealed(Needed::AcceptorStanding, acceptor_standing.fact()),
                // The offerer is of this graph: its standing is not asked
                // at an accept.
                offerer_standing: revealed(Needed::OffererStandingAtAccept, Standing::Pinned),
                offered_subject: Offered::Proposed,
                subject_revision: 0,
                item_preconditions: checks_of(read),
            },
            Self::Closes => KInput::Close {
                actor: Relation::Acceptor,
                expected_version,
                now_utc_ms,
                subject_item: NOT_READ.0,
                subject_claim: NOT_READ.1,
                claim_lease_expires_at_utc_ms: NOT_READ.2,
                host_answers_installed,
                store_holds_steps,
                holder_standing: revealed(Needed::AcceptorStanding, acceptor_standing.fact()),
                outcome: CloseKind::Failed,
                subject_revision: 0,
                item_preconditions: checks_of(read),
            },
            Self::AcceptorSevers => sever(
                Relation::Acceptor,
                Kind::Counterpart,
                acceptor_standing.fact(),
            ),
            // The offerer's own seat stands in this row where it has one.
            Self::OffererSevers => sever(Relation::Offerer, offerer_kind, Standing::Pinned),
        }
    }
}

/// A sending half that holds a request, as the kernel state and as the
/// stored order it is the lifecycle of: the order's record holds the
/// request's own decision entry, which is what the shell reads the request
/// from.
fn requested_half(
    phase: Phase,
    version: u64,
    offerer: Kind,
    expires: Option<u64>,
) -> (KState, WorkOrder) {
    let state = KState {
        lifecycle_phase: phase,
        version,
        offer_expires_at_utc_ms: expires,
        offerer_kind: offerer,
        acceptor_kind: Kind::Counterpart,
        take_back_requested: true,
    };
    assert!(
        Authority::recover_from_state(state.clone()).is_ok(),
        "{state:?} is a state the invariants admit"
    );
    let mut order = record(&state, proposed());
    let request = WorkOrderDecision {
        step: WorkOrderStep::TakeBack,
        input: WorkOrderInputKind::TakeBack,
        identity: Some(WorkAdmission {
            key: WorkAdmissionKey::new("take-back-key").unwrap(),
            request_digest: format!("v1:sha256:{}", "b".repeat(64)),
        }),
        order_version: 2,
        ..order.decisions[0].clone()
    };
    order.decisions.push(request);
    (state, order)
}

/// The rows above walk orders that hold no request. This one walks the
/// halves that hold one: every phase such a half can stand in, each kind of
/// offerer of this graph, a stated time before and after the store's, a
/// host that answers or not, a store that holds or not, each standing of the
/// other side's declaration, and every input of a party at the half's
/// version and at the one before it. The service and the kernel answer each
/// alike and ask the host the same questions in the same order.
///
/// What it holds beside the agreement: a second request is refused and
/// nothing else of the offerer's moves the half; the other side's withdraw
/// honours the request on no host answer, as its decline is admitted (both
/// only release), while its accept, its closure and its sever stand on its
/// declaration; and no input at the version before the request moves
/// anything.
#[tokio::test]
async fn the_service_and_the_kernel_decide_alike_on_a_half_that_holds_a_request() {
    let mut found = Found::default();
    let mut stale_moves = 0_u64;
    for (phase, version) in REQUESTED {
        for offerer_kind in [Kind::Principal, Kind::Member] {
            for stated in Stated::ALL {
                for host_answers_installed in [true, false] {
                    for store_holds_steps in [true, false] {
                        for acceptor_standing in HostStanding::ALL {
                            for attempt in Attempt::ALL {
                                for expected_version in [version, version - 1] {
                                    let rig = Rig::new(store_holds_steps);
                                    rig.host.stand(
                                        Kind::Counterpart,
                                        "acceptor",
                                        acceptor_standing,
                                    );
                                    rig.host
                                        .stand(offerer_kind, "offerer", HostStanding::Pinned);
                                    let now = ms_of(rig.now().await);
                                    let (state, order) = requested_half(
                                        phase,
                                        version,
                                        offerer_kind,
                                        stated.at(now),
                                    );
                                    rig.put(&order).await;

                                    let asker = if attempt.by_the_offerer() {
                                        (offerer_kind, "offerer")
                                    } else {
                                        (Kind::Counterpart, "acceptor")
                                    };
                                    let service = rig.service(
                                        Some(actor(asker.0, asker.1)),
                                        host_answers_installed,
                                        false,
                                    );
                                    let result = service
                                        .order_input(
                                            WorkOrderInputRequest::new(
                                                order.id.clone(),
                                                expected_version,
                                                attempt.input(),
                                            ),
                                            key("k1"),
                                        )
                                        .await;
                                    let service_answer = observed(&rig, &order, result).await;
                                    if expected_version != version
                                        && matches!(service_answer, Verdict::Moved { .. })
                                    {
                                        stale_moves += 1;
                                    }

                                    let (kernel_answer, asked) = drive(&state, &|read| {
                                        attempt.kernel_input(
                                            expected_version,
                                            now,
                                            host_answers_installed,
                                            store_holds_steps,
                                            offerer_kind,
                                            acceptor_standing,
                                            read,
                                        )
                                    });
                                    found.compare(
                                        &|| {
                                            format!(
                                                "{attempt:?} at {expected_version} on a half that holds a request, {phase:?} at {version}, offered by a {offerer_kind:?}, stated {stated:?}, the other side {acceptor_standing:?}, host {host_answers_installed}, store holds {store_holds_steps}"
                                            )
                                        },
                                        service_answer,
                                        rig.asked(),
                                        kernel_answer,
                                        questions(&asked, offerer_kind, Kind::Counterpart, asker),
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    found.agreed();
    assert_eq!(found.compared, 7_056);
    assert_eq!(stale_moves, 0, "an input at the version before the request");
    assert_eq!(
        (
            found.moved_to(WorkOrderState::Offered),
            found.moved_to(WorkOrderState::Withdrawn),
            found.moved_to(WorkOrderState::Declined),
            found.moved_to(WorkOrderState::Accepted),
            found.moved_to(WorkOrderState::Closed),
            found.moved_to(WorkOrderState::Severed),
            found.refused("counterpart_decides"),
        ),
        REQUESTED_COUNTS,
        "requests, honours, declines, accepts, closures, severs, and the offerer's inputs the other side decides"
    );
}

/// What the request row counts: no second request moves a half; the honour
/// and the decline are admitted on no host answer (each offerer kind, each
/// stated time, each host, each store, each standing: 72); the accept, the
/// closure and the other side's sever where the host answers, the store
/// holds and the declaration stands as pinned (6 each); and the offerer's
/// second request and its sever of an accepted half, which the other side
/// decides (72 each).
const REQUESTED_COUNTS: (u64, u64, u64, u64, u64, u64, u64) = (0, 72, 72, 6, 6, 6, 144);
