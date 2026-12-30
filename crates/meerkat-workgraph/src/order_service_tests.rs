//! Rows of the order service on the Memory store: the offer (the asking
//! commit), the other inputs, the reads and the lifecycle table.
//!
//! The host's answers come from a fake that COUNTS what it is asked, per
//! key, so a row can say not only what an offer answered but also what it
//! asked the host on the way: both answers about a member in every case,
//! and nothing about the acceptor before the offerer's own checks passed.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;
use std::sync::{Arc, Mutex};
use std::time::Duration as StdDuration;

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};

use crate::order::{
    OfferWorkOrderRequest, ProposedWorkItem, WorkActor, WorkActorSource, WorkAuthorityBasis,
    WorkCounterpartPartyRef, WorkExchangeId, WorkMemberSeat, WorkOfferApplyFact, WorkOrder,
    WorkOrderCloseOutcome, WorkOrderDesignation, WorkOrderError, WorkOrderEvent,
    WorkOrderEventKind, WorkOrderEvidenceRef, WorkOrderFilter, WorkOrderId, WorkOrderInput,
    WorkOrderInputKind, WorkOrderInputRequest, WorkOrderItemChange, WorkOrderKind,
    WorkOrderLapseCause, WorkOrderOutcome, WorkOrderParent, WorkOrderParty, WorkOrderReason,
    WorkOrderReasonCode, WorkOrderReceipt, WorkOrderRefusal, WorkOrderRole, WorkOrderScope,
    WorkOrderState, WorkOrderStep, WorkOrderSubject, WorkOrderTerms, WorkSeatEndFact,
};
// The lifecycle table these rows pin is the hand-written one, kept frozen
// as the reference of the differential rows since the order service asks
// the generated lifecycle machine.
use crate::order_lifecycle_kernel_rows::frozen_table::{
    self as order_lifecycle, WORK_ORDER_TRANSITIONS, WorkOrderAttempt, WorkOrderBy,
    WorkOrderVerdict,
};
use crate::order_read::{WorkOrderRead, read_for};
use crate::order_service::{WorkOrderHostAnswer, WorkOrderHostFacts};
use crate::order_store::{WorkOrderEventQuery, WorkOrderQuery, WorkOrderStepOutcome};
use crate::order_store_tests::{namespace, offered, party, proposed};
use crate::store::WorkGraphEventFilter;
use crate::types::{
    AddEvidenceRequest, ClaimWorkItemRequest, CreateWorkItemRequest, ReleaseWorkItemRequest,
    UpdateWorkItemRequest, WorkAdmissionKey, WorkEdgeKind, WorkEvidenceRef, WorkGraphEventKind,
    WorkItem, WorkItemFilter, WorkItemId, WorkOwner, WorkOwnerKey, WorkStatus,
};
use crate::{MemoryWorkGraphStore, WorkGraphError, WorkGraphService, WorkGraphStore};

const REALM: &str = "realm-a";
const INCARNATION: &str = "0190a7c8-1111-4222-8333-444455556666";

fn seat(generation: u64) -> WorkMemberSeat {
    WorkMemberSeat::new(INCARNATION.parse().unwrap(), generation)
}

fn member(name: &str) -> WorkOwnerKey {
    WorkOwnerKey::mob_agent("alpha", name).unwrap()
}

/// The liaison sits in generation 3, the reviewer in 1, the analyst in 7, the
/// outsider in 2.
fn liaison_actor() -> WorkActor {
    WorkActor::mob_member(member("liaison"), seat(3)).unwrap()
}

fn reviewer_actor() -> WorkActor {
    WorkActor::mob_member(member("reviewer"), seat(1)).unwrap()
}

fn analyst_actor() -> WorkActor {
    WorkActor::mob_member(member("analyst"), seat(7)).unwrap()
}

fn outsider_actor() -> WorkActor {
    WorkActor::mob_member(member("outsider"), seat(2)).unwrap()
}

fn ops_actor() -> WorkActor {
    WorkActor::host_principal(WorkOwnerKey::principal("ops").unwrap()).unwrap()
}

fn exchange() -> WorkExchangeId {
    WorkExchangeId::new("ops-to-research").unwrap()
}

fn other_side() -> WorkCounterpartPartyRef {
    WorkCounterpartPartyRef::new("research-liaison").unwrap()
}

fn to(name: &str) -> WorkOrderDesignation {
    WorkOrderDesignation::local(member(name))
}

fn key(text: &str) -> WorkAdmissionKey {
    WorkAdmissionKey::new(text).unwrap()
}

fn assign(acceptor: &str, title: &str) -> OfferWorkOrderRequest {
    OfferWorkOrderRequest::assign(to(acceptor), ProposedWorkItem::new(title))
}

fn transfer(acceptor: &str, item: &WorkItem) -> OfferWorkOrderRequest {
    OfferWorkOrderRequest::transfer(to(acceptor), item.id.clone(), item.revision)
}

fn input(receipt: &WorkOrderReceipt, input: WorkOrderInput) -> WorkOrderInputRequest {
    WorkOrderInputRequest::new(receipt.order_id.clone(), receipt.order_version, input)
}

fn committed(outcome: WorkOrderOutcome) -> WorkOrderReceipt {
    match outcome {
        WorkOrderOutcome::Committed { receipt } => receipt,
        other => panic!("expected a committed input, got {other:?}"),
    }
}

fn refusal<T: Debug>(result: Result<T, WorkOrderError>) -> WorkOrderRefusal {
    match result {
        Err(WorkOrderError::Refused(refusal)) => refusal,
        other => panic!("expected a typed refusal, got {other:?}"),
    }
}

fn graph_error<T: Debug>(result: Result<T, WorkOrderError>) -> WorkGraphError {
    match result {
        Err(WorkOrderError::Graph(error)) => error,
        other => panic!("expected a WorkGraph error, got {other:?}"),
    }
}

/// The host's answers, and a count of every question asked.
#[derive(Default)]
struct CountingFacts {
    seats: Mutex<BTreeMap<WorkOwnerKey, WorkMemberSeat>>,
    applies: Mutex<BTreeMap<WorkOwnerKey, WorkOfferApplyFact>>,
    exchanges: Mutex<BTreeMap<WorkExchangeId, u64>>,
    seat_asked: Mutex<Vec<WorkOwnerKey>>,
    apply_asked: Mutex<Vec<WorkOwnerKey>>,
    exchange_asked: Mutex<Vec<WorkExchangeId>>,
    /// The seats this host KNOWS to have ended: its own record, which a
    /// row writes with `end_seat`. A member it merely does not seat is not
    /// in it.
    ended: Mutex<BTreeSet<(WorkOwnerKey, WorkMemberSeat)>>,
    seat_end_asked: Mutex<Vec<WorkOwnerKey>>,
    /// The answers each hold was handed, one entry per commit attempted
    /// inside a hold.
    held: Mutex<Vec<Vec<WorkOrderHostAnswer>>>,
    /// Run once, after the next answer about an apply was given and before
    /// the service goes on: what happens between a read and the commit.
    after_apply_answered: Mutex<Option<Between>>,
    /// Run once, after the next answer about a seat was given.
    after_seat_answered: Mutex<Option<Between>>,
    /// Run once, at the start of the next hold: a change of the host's own
    /// tables after its answers were taken and before the commit.
    before_hold: Mutex<Option<TableChange>>,
}

/// Something a row does between two steps of the service.
pub(crate) type Between = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;

/// A change of the fake host's tables.
type TableChange = Box<dyn FnOnce(&CountingFacts) + Send>;

impl CountingFacts {
    fn after_apply_answered(&self, what: Between) {
        *self.after_apply_answered.lock().unwrap() = Some(what);
    }

    fn after_seat_answered(&self, what: Between) {
        *self.after_seat_answered.lock().unwrap() = Some(what);
    }

    fn before_hold(&self, change: impl FnOnce(&CountingFacts) + Send + 'static) {
        *self.before_hold.lock().unwrap() = Some(Box::new(change));
    }

    /// Record that `seat` of `key` has ended.
    fn end_seat(&self, key: &WorkOwnerKey, seat: WorkMemberSeat) {
        self.ended.lock().unwrap().insert((key.clone(), seat));
    }

    /// Lose the record that `seat` of `key` has ended.
    fn forget_seat_end(&self, key: &WorkOwnerKey, seat: WorkMemberSeat) {
        self.ended.lock().unwrap().remove(&(key.clone(), seat));
    }

    fn seat_end_asks(&self, key: &WorkOwnerKey) -> usize {
        let asked = self.seat_end_asked.lock().unwrap();
        asked.iter().filter(|asked| *asked == key).count()
    }

    /// The answers the last hold was handed.
    fn last_held(&self) -> Vec<WorkOrderHostAnswer> {
        self.held
            .lock()
            .unwrap()
            .last()
            .cloned()
            .unwrap_or_default()
    }

    /// How many commits were attempted inside a hold.
    fn holds(&self) -> usize {
        self.held.lock().unwrap().len()
    }

    fn seat(&self, key: &WorkOwnerKey, seat: Option<WorkMemberSeat>) {
        let mut seats = self.seats.lock().unwrap();
        match seat {
            Some(seat) => seats.insert(key.clone(), seat),
            None => seats.remove(key),
        };
    }

    fn apply(&self, key: &WorkOwnerKey, fact: WorkOfferApplyFact) {
        self.applies.lock().unwrap().insert(key.clone(), fact);
    }

    /// Seated in `seat`, declared, and applied to that seat in this load.
    fn eligible(&self, key: &WorkOwnerKey, seat: WorkMemberSeat) {
        self.seat(key, Some(seat));
        self.apply(key, WorkOfferApplyFact::AppliedInThisLoad(seat));
    }

    fn declare_exchange(&self, exchange: &WorkExchangeId, generation: Option<u64>) {
        let mut exchanges = self.exchanges.lock().unwrap();
        match generation {
            Some(generation) => exchanges.insert(exchange.clone(), generation),
            None => exchanges.remove(exchange),
        };
    }

    fn seat_asks(&self, key: &WorkOwnerKey) -> usize {
        let asked = self.seat_asked.lock().unwrap();
        asked.iter().filter(|asked| *asked == key).count()
    }

    fn apply_asks(&self, key: &WorkOwnerKey) -> usize {
        let asked = self.apply_asked.lock().unwrap();
        asked.iter().filter(|asked| *asked == key).count()
    }

    fn exchange_asks(&self) -> usize {
        self.exchange_asked.lock().unwrap().len()
    }

    /// Every question asked, about anyone.
    fn asks(&self) -> usize {
        self.seat_asked.lock().unwrap().len()
            + self.apply_asked.lock().unwrap().len()
            + self.seat_end_asked.lock().unwrap().len()
            + self.exchange_asks()
    }

    /// The questions asked about `key` as an acceptor: (seat, apply).
    fn asked_about(&self, key: &WorkOwnerKey) -> (usize, usize) {
        (self.seat_asks(key), self.apply_asks(key))
    }
}

#[async_trait]
impl WorkOrderHostFacts for CountingFacts {
    async fn member_seat(&self, key: &WorkOwnerKey) -> crate::WorkMemberSeatFact {
        self.seat_asked.lock().unwrap().push(key.clone());
        let answer = self.seats.lock().unwrap().get(key).copied();
        let between = self.after_seat_answered.lock().unwrap().take();
        if let Some(between) = between {
            between.await;
        }
        answer.into()
    }

    async fn offer_apply(&self, key: &WorkOwnerKey) -> WorkOfferApplyFact {
        self.apply_asked.lock().unwrap().push(key.clone());
        // A host that has no answer has "not applied".
        let answer = self
            .applies
            .lock()
            .unwrap()
            .get(key)
            .copied()
            .unwrap_or(WorkOfferApplyFact::NotApplied);
        let between = self.after_apply_answered.lock().unwrap().take();
        if let Some(between) = between {
            between.await;
        }
        answer
    }

    async fn exchange_generation(
        &self,
        exchange: &WorkExchangeId,
        _usage: crate::WorkExchangeUse<'_>,
    ) -> crate::WorkExchangeAnswer {
        self.exchange_asked.lock().unwrap().push(exchange.clone());
        self.exchanges.lock().unwrap().get(exchange).copied().into()
    }

    /// From this host's own record: a seat it recorded as ended has
    /// ended, the seat a member sits in stands, and of any other seat it
    /// cannot tell (a member it does not seat now is not an ended seat).
    async fn seat_end(&self, key: &WorkOwnerKey, seat: WorkMemberSeat) -> WorkSeatEndFact {
        self.seat_end_asked.lock().unwrap().push(key.clone());
        if self.ended.lock().unwrap().contains(&(key.clone(), seat)) {
            WorkSeatEndFact::Ended
        } else if self.seats.lock().unwrap().get(key) == Some(&seat) {
            WorkSeatEndFact::Stands
        } else {
            WorkSeatEndFact::CannotTell
        }
    }

    /// The fake's tables are its guard: the commit runs only while they
    /// still give every answer the input stands on. It counts no question,
    /// since it asks none, and keeps what each hold was handed.
    fn commit_while_current(
        &self,
        answers: &[WorkOrderHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> crate::WorkOrderHoldAnswer {
        self.held.lock().unwrap().push(answers.to_vec());
        let change = self.before_hold.lock().unwrap().take();
        if let Some(change) = change {
            change(self);
        }
        let seat_now = |key: &WorkOwnerKey| self.seats.lock().unwrap().get(key).copied();
        let current = answers.iter().all(|answer| match answer {
            WorkOrderHostAnswer::Member { key, seat, apply } => {
                seat_now(key) == *seat
                    && self
                        .applies
                        .lock()
                        .unwrap()
                        .get(key)
                        .copied()
                        .unwrap_or(WorkOfferApplyFact::NotApplied)
                        == *apply
            }
            WorkOrderHostAnswer::Seat { key, seat } => seat_now(key) == *seat,
            WorkOrderHostAnswer::SeatEnded { key, seat } => {
                self.ended.lock().unwrap().contains(&(key.clone(), *seat))
            }
            WorkOrderHostAnswer::Exchange {
                exchange,
                generation,
                ..
            } => self.exchanges.lock().unwrap().get(exchange).copied() == *generation,
        });
        if current {
            commit();
        }
        current.into()
    }
}

/// `order`, a record without a stated offer time, as the actor `service`
/// is bound to reads it: a read made for that party.
fn as_read_by(service: &WorkGraphService, order: &WorkOrder) -> WorkOrderRead {
    read_for(
        service.bound_actor().unwrap().party(),
        order.clone(),
        None,
        Utc::now(),
    )
}

/// What the order storage holds: orders, recorded keys, ledger entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Written {
    orders: usize,
    keys: usize,
    events: usize,
}

const NOTHING: Written = Written {
    orders: 0,
    keys: 0,
    events: 0,
};

struct Rig {
    store: Arc<MemoryWorkGraphStore>,
    facts: Arc<CountingFacts>,
}

impl Rig {
    /// The liaison, the reviewer and the analyst are seated, declared and
    /// applied; the outsider is seated and nothing more.
    fn new() -> Self {
        let facts = CountingFacts::default();
        facts.eligible(&member("liaison"), seat(3));
        facts.eligible(&member("reviewer"), seat(1));
        facts.eligible(&member("analyst"), seat(7));
        facts.seat(&member("outsider"), Some(seat(2)));
        Self {
            store: Arc::new(MemoryWorkGraphStore::new()),
            facts: Arc::new(facts),
        }
    }

    /// The service as an ordinary, unbound WorkGraph caller has it.
    fn unbound(&self) -> WorkGraphService {
        let store: Arc<dyn WorkGraphStore> = self.store.clone();
        WorkGraphService::with_scope(store, REALM, namespace())
    }

    fn bound(&self, actor: WorkActor) -> WorkGraphService {
        let facts: Arc<dyn WorkOrderHostFacts> = self.facts.clone();
        self.unbound().with_order_host_facts(facts).bound_to(actor)
    }

    fn liaison(&self) -> WorkGraphService {
        self.bound(liaison_actor())
    }

    fn reviewer(&self) -> WorkGraphService {
        self.bound(reviewer_actor())
    }

    fn analyst(&self) -> WorkGraphService {
        self.bound(analyst_actor())
    }

    fn outsider(&self) -> WorkGraphService {
        self.bound(outsider_actor())
    }

    async fn written(&self) -> Written {
        let state = self.store.inner.read().await;
        Written {
            orders: state.orders.len(),
            keys: state.order_keys.len(),
            events: state.order_events.len(),
        }
    }

    /// An open item nobody holds.
    async fn open_item(&self, title: &str) -> WorkItem {
        self.unbound()
            .create(CreateWorkItemRequest {
                title: title.to_string(),
                ..CreateWorkItemRequest::default()
            })
            .await
            .unwrap()
    }

    /// An item `owner` holds, optionally under a lease that runs out at
    /// `lease_expires_at`.
    async fn leased_item(
        &self,
        owner: &WorkOwnerKey,
        title: &str,
        lease_expires_at: Option<DateTime<Utc>>,
    ) -> WorkItem {
        let open = self.open_item(title).await;
        self.unbound()
            .claim(ClaimWorkItemRequest {
                id: open.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: open.revision,
                owner: WorkOwner::new(owner.clone()),
                lease_seconds: None,
                lease_expires_at,
            })
            .await
            .unwrap()
    }

    async fn held_item(&self, owner: &WorkOwnerKey, title: &str) -> WorkItem {
        self.leased_item(owner, title, None).await
    }

    async fn item(&self, id: &WorkItemId) -> WorkItem {
        self.store
            .get_item(REALM, &namespace(), id)
            .await
            .unwrap()
            .unwrap()
    }

    async fn items(&self) -> Vec<WorkItem> {
        self.unbound()
            .list(WorkItemFilter {
                include_terminal: true,
                ..WorkItemFilter::default()
            })
            .await
            .unwrap()
    }

    /// The order as stored, read past every party check.
    async fn stored(&self, id: &WorkOrderId) -> WorkOrder {
        self.store
            .get_order(REALM, &namespace(), id)
            .await
            .unwrap()
            .unwrap()
    }

    async fn ledger(&self) -> Vec<WorkOrderEvent> {
        self.store
            .list_order_events(WorkOrderEventQuery::new(REALM, namespace()))
            .await
            .unwrap()
    }

    async fn ledger_kinds(&self) -> Vec<WorkOrderEventKind> {
        self.ledger().await.iter().map(|entry| entry.kind).collect()
    }

    async fn item_ledger_kinds(&self) -> Vec<WorkGraphEventKind> {
        self.store
            .list_events(WorkGraphEventFilter::default())
            .await
            .unwrap()
            .iter()
            .map(|entry| entry.kind)
            .collect()
    }
}

// ---------------------------------------------------------------------
// Who may ask at all
// ---------------------------------------------------------------------

#[tokio::test]
async fn an_unbound_service_is_refused_actor_required_everywhere() {
    let rig = Rig::new();
    let facts: Arc<dyn WorkOrderHostFacts> = rig.facts.clone();
    let service = rig.unbound().with_order_host_facts(facts);
    let order_id = WorkOrderId::generated();

    let offer = service
        .offer_order(assign("reviewer", "a task"), key("k-1"))
        .await;
    assert_eq!(refusal(offer).code(), "actor_required");
    let accept = service
        .order_input(
            WorkOrderInputRequest::new(order_id.clone(), 1, WorkOrderInput::accept()),
            key("k-2"),
        )
        .await;
    assert_eq!(refusal(accept).code(), "actor_required");
    assert_eq!(
        refusal(service.get_order(&order_id).await).code(),
        "actor_required"
    );
    let page = service.orders_page(WorkOrderFilter::default()).await;
    assert_eq!(refusal(page).code(), "actor_required");

    assert_eq!(rig.written().await, NOTHING);
    assert_eq!(rig.facts.asks(), 0);
}

#[tokio::test]
async fn without_host_answers_nothing_stands_behind_a_member_and_no_other_code_is_answered() {
    let rig = Rig::new();

    // A host principal: its own checks need no answer; a mob member as
    // acceptor has nothing standing behind it, which is the one value.
    let principal = rig.unbound().bound_to(ops_actor());
    let offer = principal
        .offer_order(assign("reviewer", "a task"), key("k-1"))
        .await;
    assert_eq!(refusal(offer).code(), "authority_not_live");

    // A mob member: already its own seat cannot be checked.
    let liaison = rig.unbound().bound_to(liaison_actor());
    let offer = liaison
        .offer_order(assign("reviewer", "a task"), key("k-2"))
        .await;
    assert_eq!(refusal(offer).code(), "authority_not_live");

    assert_eq!(rig.written().await, NOTHING);

    // An offer between two owners that are no mob members reads no host
    // answer and is served.
    let user = WorkOwnerKey::principal("user-17").unwrap();
    let request = OfferWorkOrderRequest::assign(
        WorkOrderDesignation::local(user),
        ProposedWorkItem::new("sign the form"),
    );
    committed(principal.offer_order(request, key("k-3")).await.unwrap());
}

// ---------------------------------------------------------------------
// The admitted offer
// ---------------------------------------------------------------------

#[tokio::test]
async fn an_admitted_assign_offer_is_stored_and_read_by_its_two_parties_only() {
    let rig = Rig::new();
    let request = assign("reviewer", "review the design").with_terms(
        WorkOrderTerms::default()
            .with_holder_lease_seconds(600)
            .with_note("by Friday"),
    );

    let receipt = committed(
        rig.liaison()
            .offer_order(request, key("k-1"))
            .await
            .unwrap(),
    );

    assert_eq!(receipt.step, WorkOrderStep::Offer);
    assert_eq!(receipt.input, WorkOrderInputKind::Offer);
    assert_eq!(receipt.state, WorkOrderState::Offered);
    assert_eq!(receipt.order_version, 1);
    assert_eq!(receipt.identity.key, key("k-1"));
    assert!(receipt.item.is_none() && receipt.supersedes.is_none());

    let order = rig.stored(&receipt.order_id).await;
    assert_eq!(order.kind, WorkOrderKind::Assign);
    assert_eq!(order.version, 1);
    assert_eq!(order.state, WorkOrderState::Offered);
    assert_eq!(&order.offerer, liaison_actor().party());
    // The acceptor is pinned to the seat the host answered, not to a name.
    assert_eq!(&order.acceptor, reviewer_actor().party());
    assert_eq!(
        order.subject,
        WorkOrderSubject::Proposed(ProposedWorkItem::new("review the design"))
    );
    assert_eq!(order.terms.holder_lease_seconds, Some(600));
    assert_eq!(order.receipt(WorkOrderStep::Offer), Some(receipt.clone()));
    let decision = order.decision(WorkOrderStep::Offer).unwrap();
    let actor = decision.actor.as_ref().unwrap();
    assert_eq!(&actor.party, liaison_actor().party());
    assert_eq!(actor.source, WorkActorSource::MobMember);
    assert_eq!(
        decision.authority,
        WorkAuthorityBasis::NamespaceGrant {
            realm_id: REALM.to_string(),
            namespace: namespace(),
        }
    );

    // One order, one key, one ledger entry; an assign offer creates no item.
    assert_eq!(
        rig.written().await,
        Written {
            orders: 1,
            keys: 1,
            events: 1
        }
    );
    assert_eq!(rig.ledger_kinds().await, vec![WorkOrderEventKind::Offered]);
    assert_eq!(rig.ledger().await[0].order, order);
    assert!(rig.items().await.is_empty());

    // Both parties read it, by id and in their pages.
    for service in [rig.liaison(), rig.reviewer()] {
        assert_eq!(
            service.get_order(&order.id).await.unwrap(),
            as_read_by(&service, &order)
        );
        let (page, cursor) = service
            .orders_page(WorkOrderFilter::default())
            .await
            .unwrap();
        assert_eq!(page, vec![as_read_by(&service, &order)]);
        assert!(cursor.is_none());
    }
    // Nobody else does: it answers exactly like an order that is not there.
    let missing = WorkOrderId::generated();
    for service in [rig.outsider(), rig.analyst(), rig.bound(ops_actor())] {
        assert_eq!(
            refusal(service.get_order(&order.id).await),
            WorkOrderRefusal::OrderNotFound {
                order_id: order.id.clone()
            }
        );
        assert_eq!(
            refusal(service.get_order(&missing).await).code(),
            "order_not_found"
        );
        let (page, _) = service
            .orders_page(WorkOrderFilter::default())
            .await
            .unwrap();
        assert!(page.is_empty());
    }
}

#[tokio::test]
async fn an_admitted_transfer_offer_pins_the_item_and_leaves_it_untouched() {
    let rig = Rig::new();
    let item = rig.held_item(&member("liaison"), "the report").await;
    let item_ledger = rig.item_ledger_kinds().await;

    let receipt = committed(
        rig.liaison()
            .offer_order(transfer("reviewer", &item), key("k-1"))
            .await
            .unwrap(),
    );

    let order = rig.stored(&receipt.order_id).await;
    assert_eq!(order.kind, WorkOrderKind::Transfer);
    assert_eq!(
        order.subject,
        WorkOrderSubject::item(item.id.clone(), item.revision)
    );
    assert_eq!(&order.acceptor, reviewer_actor().party());
    // The offer pins a revision; it writes nothing of the item.
    assert!(receipt.item.is_none());
    assert_eq!(rig.item(&item.id).await, item);
    assert_eq!(rig.item_ledger_kinds().await, item_ledger);

    for service in [rig.liaison(), rig.reviewer()] {
        assert_eq!(
            service.get_order(&order.id).await.unwrap(),
            as_read_by(&service, &order)
        );
    }
    assert_eq!(
        refusal(rig.outsider().get_order(&order.id).await).code(),
        "order_not_found"
    );
}

#[tokio::test]
async fn an_offer_to_an_owner_that_is_no_mob_member_pins_it_without_a_seat() {
    let rig = Rig::new();
    let acceptor = WorkOwnerKey::principal("user-17").unwrap();
    let request = OfferWorkOrderRequest::assign(
        WorkOrderDesignation::local(acceptor.clone()),
        ProposedWorkItem::new("sign the form"),
    );

    let receipt = committed(
        rig.liaison()
            .offer_order(request, key("k-1"))
            .await
            .unwrap(),
    );

    let order = rig.stored(&receipt.order_id).await;
    assert_eq!(
        order.acceptor,
        WorkOrderParty::local(acceptor.clone()).unwrap()
    );
    // Nothing is asked about an owner that is no mob member: the fold
    // reads no answer for it, so no answer of a host can change how it is
    // pinned.
    assert_eq!(rig.facts.asked_about(&acceptor), (0, 0));
    let user = rig.bound(WorkActor::host_principal(acceptor).unwrap());
    assert_eq!(
        user.get_order(&order.id).await.unwrap(),
        as_read_by(&user, &order)
    );
}

// ---------------------------------------------------------------------
// Replay and conflict
// ---------------------------------------------------------------------

#[tokio::test]
async fn an_exact_replay_returns_the_first_receipt_and_writes_and_asks_nothing() {
    let rig = Rig::new();
    let item = rig.held_item(&member("liaison"), "the report").await;
    let first = committed(
        rig.liaison()
            .offer_order(transfer("reviewer", &item), key("k-1"))
            .await
            .unwrap(),
    );
    let written = rig.written().await;
    let asks = rig.facts.asks();

    // The same key and request again: the first receipt, and nothing is
    // written or asked.
    let replayed = WorkOrderOutcome::Replayed {
        receipt: first.clone(),
    };
    let again = rig
        .liaison()
        .offer_order(transfer("reviewer", &item), key("k-1"))
        .await
        .unwrap();
    assert_eq!(again, replayed);
    assert_eq!(rig.written().await, written);
    assert_eq!(rig.facts.asks(), asks);

    // And again after the acceptor lost its seat and the offerer let the
    // item go: a replay checks nothing of the present.
    rig.facts.seat(&member("reviewer"), None);
    rig.unbound()
        .release(ReleaseWorkItemRequest {
            id: item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: item.revision,
        })
        .await
        .unwrap();
    let again = rig
        .liaison()
        .offer_order(transfer("reviewer", &item), key("k-1"))
        .await
        .unwrap();
    assert_eq!(again, replayed);
    assert_eq!(rig.written().await, written);
    assert_eq!(rig.facts.asks(), asks);
}

#[tokio::test]
async fn the_same_key_with_other_content_is_a_conflict_and_writes_nothing() {
    let rig = Rig::new();
    let first = committed(
        rig.liaison()
            .offer_order(assign("reviewer", "a task"), key("k-1"))
            .await
            .unwrap(),
    );
    let written = rig.written().await;
    let asks = rig.facts.asks();
    let conflict = WorkOrderOutcome::Conflict {
        input_key: key("k-1"),
        order_id: first.order_id.clone(),
        step: WorkOrderStep::Offer,
    };

    // Another title and another acceptor are other content under that
    // key.
    let other_title = rig
        .liaison()
        .offer_order(assign("reviewer", "another task"), key("k-1"))
        .await
        .unwrap();
    assert_eq!(other_title, conflict);
    let other_acceptor = rig
        .liaison()
        .offer_order(assign("analyst", "a task"), key("k-1"))
        .await
        .unwrap();
    assert_eq!(other_acceptor, conflict);
    assert_eq!(rig.written().await, written);
    assert_eq!(rig.facts.asks(), asks);
    assert!(conflict.receipt().is_none());

    // A key is its caller's. The same key text chosen by another caller is
    // a new key there: the order's other party accepts under it, and a
    // third actor offers under it, each committed as its own input and
    // neither told anything of the liaison's.
    let accepted = committed(
        rig.reviewer()
            .order_input(input(&first, WorkOrderInput::accept()), key("k-1"))
            .await
            .unwrap(),
    );
    assert_eq!(accepted.order_id, first.order_id);
    assert_eq!(accepted.step, WorkOrderStep::Decision);
    let third = committed(
        rig.analyst()
            .offer_order(assign("reviewer", "a task"), key("k-1"))
            .await
            .unwrap(),
    );
    assert_ne!(third.order_id, first.order_id);
    assert_eq!(rig.written().await.keys, written.keys + 2);

    // Each caller's key still answers that caller's own input.
    assert_eq!(
        rig.liaison()
            .offer_order(assign("reviewer", "a task"), key("k-1"))
            .await
            .unwrap(),
        WorkOrderOutcome::Replayed { receipt: first }
    );
    assert_eq!(
        rig.reviewer()
            .order_input(
                WorkOrderInputRequest::new(accepted.order_id.clone(), 1, WorkOrderInput::accept()),
                key("k-1")
            )
            .await
            .unwrap(),
        WorkOrderOutcome::Replayed { receipt: accepted }
    );
    // The same member in another seat is another caller.
    let respawned = rig.bound(WorkActor::mob_member(member("liaison"), seat(4)).unwrap());
    rig.facts.eligible(&member("liaison"), seat(4));
    let anew = committed(
        respawned
            .offer_order(assign("reviewer", "a task"), key("k-1"))
            .await
            .unwrap(),
    );
    assert_ne!(anew.order_id, third.order_id);
}

// ---------------------------------------------------------------------
// The acceptor's side of a new offer: one refusal, both answers asked
// ---------------------------------------------------------------------

#[tokio::test]
async fn every_failure_on_the_acceptors_side_is_authority_not_live_and_writes_nothing() {
    let other_seat = seat(9);
    // (what is wrong, the seat the host answers, the apply it answers)
    // (A seated member no declaration names is admitted for an offerer of
    // this graph, as the fold has it: it is no failure.)
    let cases: [(&str, Option<WorkMemberSeat>, WorkOfferApplyFact); 5] = [
        (
            "not seated",
            None,
            WorkOfferApplyFact::AppliedInThisLoad(seat(1)),
        ),
        ("not applied", Some(seat(1)), WorkOfferApplyFact::NotApplied),
        (
            "applied to another seat",
            Some(seat(1)),
            WorkOfferApplyFact::AppliedInThisLoad(other_seat),
        ),
        (
            "seated elsewhere than applied",
            Some(other_seat),
            WorkOfferApplyFact::AppliedInThisLoad(seat(1)),
        ),
        ("neither", None, WorkOfferApplyFact::NotDeclared),
    ];
    let reviewer = member("reviewer");

    for (what, seat_answer, apply_answer) in cases {
        let rig = Rig::new();
        rig.facts.seat(&reviewer, seat_answer);
        rig.facts.apply(&reviewer, apply_answer);
        let item = rig.held_item(&member("liaison"), "the report").await;

        for (kind, request) in [
            ("assign", assign("reviewer", "a task")),
            ("transfer", transfer("reviewer", &item)),
        ] {
            let before = rig.facts.asked_about(&reviewer);
            let refused = refusal(rig.liaison().offer_order(request, key("k-1")).await);

            assert_eq!(
                refused,
                WorkOrderRefusal::AuthorityNotLive,
                "{what}, {kind}"
            );
            assert_eq!(refused.code(), "authority_not_live", "{what}, {kind}");
            assert_ne!(refused.code(), "acceptor_not_seated", "{what}, {kind}");
            // No order, no key, no event.
            assert_eq!(rig.written().await, NOTHING, "{what}, {kind}");
            // Both answers were asked, once each, also when the first one
            // already failed.
            let after = rig.facts.asked_about(&reviewer);
            assert_eq!(
                (after.0 - before.0, after.1 - before.1),
                (1, 1),
                "{what}, {kind}"
            );
            assert_eq!(rig.item(&item.id).await, item, "{what}, {kind}");
        }

        // The refused key was not recorded: once the host's answers are
        // good, the same key is a new attempt and commits.
        rig.facts.eligible(&reviewer, seat(1));
        let receipt = committed(
            rig.liaison()
                .offer_order(assign("reviewer", "a task"), key("k-1"))
                .await
                .unwrap(),
        );
        assert_eq!(receipt.identity.key, key("k-1"), "{what}");
    }
}

#[tokio::test]
async fn a_name_no_member_has_is_refused_like_every_other_acceptor() {
    let rig = Rig::new();
    let ghost = member("ghost");

    let refused = refusal(
        rig.liaison()
            .offer_order(assign("ghost", "a task"), key("k-1"))
            .await,
    );

    assert_eq!(refused.code(), "authority_not_live");
    assert_eq!(rig.facts.asked_about(&ghost), (1, 1));
    assert_eq!(rig.written().await, NOTHING);
}

#[tokio::test]
async fn an_admitted_offer_asked_both_answers_about_its_acceptor_once() {
    let rig = Rig::new();
    let reviewer = member("reviewer");

    committed(
        rig.liaison()
            .offer_order(assign("reviewer", "a task"), key("k-1"))
            .await
            .unwrap(),
    );

    assert_eq!(rig.facts.asked_about(&reviewer), (1, 1));
    // The offerer was asked about its own seat, once, and about no apply.
    assert_eq!(rig.facts.asked_about(&member("liaison")), (1, 0));
    assert_eq!(rig.facts.asks(), 3);
}

// ---------------------------------------------------------------------
// The offerer's own checks come first
// ---------------------------------------------------------------------

/// Assert that `offer` is refused as `expected` without one question asked
/// about the acceptor and without anything written beyond `written`.
async fn refused_before_the_acceptor(
    rig: &Rig,
    service: &WorkGraphService,
    acceptor: &str,
    offer: OfferWorkOrderRequest,
    expected: &str,
    written: Written,
) -> WorkOrderRefusal {
    let before = rig.facts.asked_about(&member(acceptor));
    let refused = refusal(service.offer_order(offer, key("refused")).await);
    assert_eq!(refused.code(), expected);
    assert_eq!(
        rig.facts.asked_about(&member(acceptor)),
        before,
        "{expected}: the acceptor was asked about"
    );
    assert_eq!(rig.written().await, written, "{expected}");
    refused
}

#[tokio::test]
async fn the_offerers_own_failures_are_answered_before_the_acceptor_is_asked() {
    let rig = Rig::new();
    let liaison = rig.liaison();

    // The item is held by somebody else.
    let theirs = rig.held_item(&member("analyst"), "their item").await;
    let refused = refused_before_the_acceptor(
        &rig,
        &liaison,
        "reviewer",
        transfer("reviewer", &theirs),
        "old_owner_mismatch",
        NOTHING,
    )
    .await;
    assert_eq!(
        refused,
        WorkOrderRefusal::OldOwnerMismatch {
            item_id: theirs.id.clone()
        }
    );

    // The item is held by nobody.
    let open = rig.open_item("an open item").await;
    let refused = refused_before_the_acceptor(
        &rig,
        &liaison,
        "reviewer",
        transfer("reviewer", &open),
        "item_not_transferable",
        NOTHING,
    )
    .await;
    assert_eq!(
        refused,
        WorkOrderRefusal::ItemNotTransferable {
            item_id: open.id.clone(),
            status: WorkStatus::Open
        }
    );

    // The item moved after the offerer read it.
    let mine = rig.held_item(&member("liaison"), "my item").await;
    let mut stale = transfer("reviewer", &mine);
    stale.subject = WorkOrderSubject::item(mine.id.clone(), mine.revision - 1);
    let refused = refused_before_the_acceptor(
        &rig,
        &liaison,
        "reviewer",
        stale,
        "item_revision_moved",
        NOTHING,
    )
    .await;
    assert_eq!(
        refused,
        WorkOrderRefusal::ItemRevisionMoved {
            item_id: mine.id.clone(),
            pinned: mine.revision - 1,
            current: mine.revision
        }
    );

    // The offerer's lease on the item ran out.
    let leased = rig
        .leased_item(
            &member("liaison"),
            "a leased item",
            Some(Utc::now() + Duration::milliseconds(40)),
        )
        .await;
    tokio::time::sleep(StdDuration::from_millis(80)).await;
    refused_before_the_acceptor(
        &rig,
        &liaison,
        "reviewer",
        transfer("reviewer", &leased),
        "old_owner_lease_expired",
        NOTHING,
    )
    .await;

    // A delegated child whose parent the offerer does not hold.
    for parent in [&theirs, &open] {
        let refused = refused_before_the_acceptor(
            &rig,
            &liaison,
            "reviewer",
            assign("reviewer", "a child").with_parent(WorkOrderParent::new(parent.id.clone())),
            "parent_not_held",
            NOTHING,
        )
        .await;
        assert_eq!(
            refused,
            WorkOrderRefusal::ParentNotHeld {
                item_id: parent.id.clone()
            }
        );
    }
    // Nor one held under an order that is not the offerer's accepted one.
    refused_before_the_acceptor(
        &rig,
        &liaison,
        "reviewer",
        assign("reviewer", "a child").with_parent(
            WorkOrderParent::new(mine.id.clone()).with_order(WorkOrderId::generated()),
        ),
        "parent_not_held",
        NOTHING,
    )
    .await;

    // A replacement of an order that does not exist.
    refused_before_the_acceptor(
        &rig,
        &liaison,
        "reviewer",
        assign("reviewer", "a task").with_supersedes(WorkOrderId::generated()),
        "order_not_found",
        NOTHING,
    )
    .await;

    // An item that does not exist is a WorkGraph error, before the acceptor.
    let before = rig.facts.asked_about(&member("reviewer"));
    let missing = OfferWorkOrderRequest::transfer(to("reviewer"), WorkItemId::generated(), 1);
    let error = graph_error(liaison.offer_order(missing, key("refused")).await);
    assert!(
        matches!(error, WorkGraphError::NotFound { .. }),
        "{error:?}"
    );
    // An offer to oneself is no order.
    let error = graph_error(
        liaison
            .offer_order(assign("liaison", "a task"), key("refused"))
            .await,
    );
    assert!(
        matches!(error, WorkGraphError::InvalidInput(_)),
        "{error:?}"
    );
    assert_eq!(rig.facts.asked_about(&member("reviewer")), before);
    assert_eq!(rig.written().await, NOTHING);

    // A whole item never goes to the other side of an exchange: refused
    // with the request's shape, before any host answer.
    let asks = rig.facts.asks();
    let across = OfferWorkOrderRequest::transfer(
        WorkOrderDesignation::counterpart(exchange(), other_side()),
        mine.id.clone(),
        mine.revision,
    );
    let refused = refusal(liaison.offer_order(across, key("refused")).await);
    assert_eq!(refused.code(), "custody_stays_local");
    assert_eq!(rig.facts.asks(), asks);
}

#[tokio::test]
async fn a_member_that_lost_its_seat_cannot_offer_and_the_acceptor_is_not_asked() {
    let rig = Rig::new();
    // The host now seats the liaison in a later generation than the actor's.
    rig.facts.seat(&member("liaison"), Some(seat(4)));

    let refused = refused_before_the_acceptor(
        &rig,
        &rig.liaison(),
        "reviewer",
        assign("reviewer", "a task"),
        "authority_not_live",
        NOTHING,
    )
    .await;

    assert_eq!(refused, WorkOrderRefusal::AuthorityNotLive);
    assert_eq!(rig.facts.asked_about(&member("liaison")), (1, 0));
}

#[tokio::test]
async fn a_host_principals_own_failure_asks_the_host_nothing() {
    let rig = Rig::new();
    let ops = rig.bound(ops_actor());
    let theirs = rig.held_item(&member("analyst"), "their item").await;

    let refused = refusal(
        ops.offer_order(transfer("reviewer", &theirs), key("k-1"))
            .await,
    );

    assert_eq!(refused.code(), "old_owner_mismatch");
    assert_eq!(rig.facts.asks(), 0);
    assert_eq!(rig.written().await, NOTHING);
}

#[tokio::test]
async fn a_second_offer_on_the_same_item_is_order_pending() {
    let rig = Rig::new();
    let item = rig.held_item(&member("liaison"), "the report").await;
    let first = committed(
        rig.liaison()
            .offer_order(transfer("reviewer", &item), key("k-1"))
            .await
            .unwrap(),
    );
    let written = rig.written().await;

    let refused = refused_before_the_acceptor(
        &rig,
        &rig.liaison(),
        "analyst",
        transfer("analyst", &item),
        "order_pending",
        written,
    )
    .await;

    assert_eq!(
        refused,
        WorkOrderRefusal::OrderPending {
            item_id: item.id.clone(),
            order_id: first.order_id.clone()
        }
    );
    // Once the first offer is decided the slot is free again.
    committed(
        rig.reviewer()
            .order_input(
                input(
                    &first,
                    WorkOrderInput::decline(WorkOrderReason::new(WorkOrderReasonCode::Unspecified)),
                ),
                key("k-2"),
            )
            .await
            .unwrap(),
    );
    committed(
        rig.liaison()
            .offer_order(transfer("analyst", &item), key("k-3"))
            .await
            .unwrap(),
    );
}

#[tokio::test]
async fn a_replacement_supersedes_a_still_offered_order_in_the_same_commit() {
    let rig = Rig::new();
    let item = rig.held_item(&member("liaison"), "the report").await;
    let first = committed(
        rig.liaison()
            .offer_order(transfer("reviewer", &item), key("k-1"))
            .await
            .unwrap(),
    );

    // Only its offerer may replace it; the acceptor is told so, a stranger
    // learns nothing, and neither asks about the new acceptor.
    refused_before_the_acceptor(
        &rig,
        &rig.reviewer(),
        "analyst",
        assign("analyst", "a task").with_supersedes(first.order_id.clone()),
        "not_offerer",
        rig.written().await,
    )
    .await;
    refused_before_the_acceptor(
        &rig,
        &rig.outsider(),
        "analyst",
        assign("analyst", "a task").with_supersedes(first.order_id.clone()),
        "order_not_found",
        rig.written().await,
    )
    .await;

    // The replacement takes the item's offered slot from the order it
    // replaces.
    let second = committed(
        rig.liaison()
            .offer_order(
                transfer("analyst", &item).with_supersedes(first.order_id.clone()),
                key("k-2"),
            )
            .await
            .unwrap(),
    );
    assert_eq!(second.supersedes, Some(first.order_id.clone()));

    let replaced = rig.stored(&first.order_id).await;
    assert_eq!(replaced.state, WorkOrderState::Superseded);
    assert_eq!(replaced.version, 2);
    assert_eq!(replaced.superseded_by, Some(second.order_id.clone()));
    assert!(replaced.terminal_at.is_some());
    // One keyed input on two orders: the new order owns the key.
    let decision = replaced.decision(WorkOrderStep::Decision).unwrap();
    assert_eq!(decision.input, WorkOrderInputKind::Supersede);
    assert_eq!(decision.identity.as_ref().unwrap().key, key("k-2"));
    assert!(replaced.receipt(WorkOrderStep::Decision).is_none());
    let replacement = rig.stored(&second.order_id).await;
    assert_eq!(replacement.supersedes, Some(first.order_id.clone()));
    assert_eq!(&replacement.acceptor, analyst_actor().party());
    assert_eq!(
        rig.ledger_kinds().await,
        vec![
            WorkOrderEventKind::Offered,
            WorkOrderEventKind::Superseded,
            WorkOrderEventKind::Offered
        ]
    );

    // The replaced order takes no further input.
    let late = refusal(
        rig.reviewer()
            .order_input(input(&first, WorkOrderInput::accept()), key("k-3"))
            .await,
    );
    assert_eq!(late.code(), "stale_order_version");
    let late = refusal(
        rig.reviewer()
            .order_input(
                WorkOrderInputRequest::new(first.order_id.clone(), 2, WorkOrderInput::accept()),
                key("k-3"),
            )
            .await,
    );
    assert_eq!(
        late,
        WorkOrderRefusal::OrderStateMismatch {
            order_id: first.order_id.clone(),
            state: WorkOrderState::Superseded,
            version: 2,
            holder: None
        }
    );
    // And it cannot be replaced twice.
    let twice = refusal(
        rig.liaison()
            .offer_order(
                assign("reviewer", "a task").with_supersedes(first.order_id.clone()),
                key("k-4"),
            )
            .await,
    );
    assert_eq!(twice.code(), "order_state_mismatch");
}

// ---------------------------------------------------------------------
// Accept
// ---------------------------------------------------------------------

#[tokio::test]
async fn accepting_a_transfer_moves_the_item_to_the_acceptor_in_one_commit() {
    let rig = Rig::new();
    let item = rig.held_item(&member("liaison"), "the report").await;
    let offer = transfer("reviewer", &item).with_terms(
        WorkOrderTerms::default()
            .with_holder_lease_seconds(600)
            .with_offer_expires_at(
                DateTime::from_timestamp_millis(
                    (Utc::now() + Duration::hours(1)).timestamp_millis(),
                )
                .unwrap(),
            ),
    );
    let offered = committed(rig.liaison().offer_order(offer, key("k-1")).await.unwrap());

    let accepted = committed(
        rig.reviewer()
            .order_input(input(&offered, WorkOrderInput::accept()), key("k-2"))
            .await
            .unwrap(),
    );

    // The item is the reviewer's now, under the offer's lease.
    let moved = rig.item(&item.id).await;
    let claim = moved.claim.as_ref().unwrap();
    assert_eq!(claim.owner.key, member("reviewer"));
    assert!(claim.lease_expires_at.is_some());
    assert_eq!(moved.status, WorkStatus::InProgress);
    assert!(moved.revision > item.revision);

    assert_eq!(accepted.step, WorkOrderStep::Decision);
    assert_eq!(accepted.input, WorkOrderInputKind::Accept);
    assert_eq!(accepted.state, WorkOrderState::Accepted);
    assert_eq!(accepted.order_version, 2);
    assert_eq!(
        accepted.item,
        Some(WorkOrderItemChange {
            item_id: item.id.clone(),
            revision_before: Some(item.revision),
            revision_after: moved.revision,
        })
    );

    let order = rig.stored(&offered.order_id).await;
    assert_eq!(order.state, WorkOrderState::Accepted);
    assert_eq!(order.version, 2);
    assert_eq!(order.holder(), Some(reviewer_actor().party()));
    assert_eq!(
        order.subject,
        WorkOrderSubject::item(item.id.clone(), moved.revision)
    );
    assert!(order.terminal_at.is_none());
    assert_eq!(
        order.receipt(WorkOrderStep::Decision),
        Some(accepted.clone())
    );
    // The offer's receipt is still what it was.
    assert_eq!(order.receipt(WorkOrderStep::Offer), Some(offered.clone()));

    // The order ledger holds the transfer record.
    let ledger = rig.ledger().await;
    assert_eq!(
        rig.ledger_kinds().await,
        vec![WorkOrderEventKind::Offered, WorkOrderEventKind::Accepted]
    );
    let record = ledger[1].transfer.as_ref().unwrap();
    assert_eq!(record.item_id, item.id);
    assert_eq!(record.from_owner, member("liaison"));
    assert_eq!(record.to_owner, member("reviewer"));
    assert_eq!(record.item_revision_before, item.revision);
    assert_eq!(record.item_revision_after, moved.revision);
    assert_eq!(
        (record.order_version_before, record.order_version_after),
        (1, 2)
    );
    assert_eq!(ledger[1].order, order);

    // The item ledger gained one entry, a claim that names the transfer;
    // no release was written.
    let item_ledger = rig
        .store
        .list_events(WorkGraphEventFilter::default())
        .await
        .unwrap();
    assert_eq!(
        rig.item_ledger_kinds().await,
        vec![
            WorkGraphEventKind::Created,
            WorkGraphEventKind::Claimed,
            WorkGraphEventKind::Claimed
        ]
    );
    let note = &item_ledger.last().unwrap().payload["transfer"];
    assert_eq!(note["order_id"], order.id.as_str());

    // A replay of the accept answers its first receipt, whatever happened
    // since; a second accept under a new key names the holder.
    let again = rig
        .reviewer()
        .order_input(input(&offered, WorkOrderInput::accept()), key("k-2"))
        .await
        .unwrap();
    assert_eq!(again, WorkOrderOutcome::Replayed { receipt: accepted });
    let twice = refusal(
        rig.reviewer()
            .order_input(
                WorkOrderInputRequest::new(order.id.clone(), 2, WorkOrderInput::accept()),
                key("k-3"),
            )
            .await,
    );
    assert_eq!(
        twice,
        WorkOrderRefusal::OrderStateMismatch {
            order_id: order.id.clone(),
            state: WorkOrderState::Accepted,
            version: 2,
            holder: Some(reviewer_actor().party().clone())
        }
    );
}

/// One item of one mob, from its first holder to a result: a member comes
/// to hold an item by its own claim, hands it to one colleague by a
/// transfer, and reads the result the colleague states when it completes
/// the work. On the first read of the item after the accept the colleague
/// is the claim's one owner and the first member's key stands nowhere in
/// the item. The order as its offerer reads it is closed, completed, with
/// the result as stated. A member that is no party of the order reads
/// nothing of it.
#[tokio::test]
async fn a_held_item_handed_to_a_colleague_ends_as_a_result_its_first_holder_reads() {
    const RESULT: &str = "The report is filed under the March numbers.";
    let rig = Rig::new();
    let first_holder = member("liaison");

    // The first member holds the item by its own claim, made through its
    // own service.
    let open = rig.open_item("the report").await;
    let held = rig
        .liaison()
        .claim(ClaimWorkItemRequest {
            id: open.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: open.revision,
            owner: WorkOwner::new(first_holder.clone()),
            lease_seconds: None,
            lease_expires_at: None,
        })
        .await
        .unwrap();
    assert_eq!(
        held.claim.as_ref().map(|claim| &claim.owner.key),
        Some(&first_holder)
    );
    // The search the read after the accept makes: while the first member
    // holds the item, it finds that member's key in the item as written.
    assert!(
        serde_json::to_string(&held)
            .unwrap()
            .contains(first_holder.id.as_str()),
        "the first holder's key stands in the item it holds"
    );

    // It offers the item to one colleague, and the colleague accepts.
    let offered = committed(
        rig.liaison()
            .offer_order(transfer("reviewer", &held), key("k-1"))
            .await
            .unwrap(),
    );
    let accepted = committed(
        rig.reviewer()
            .order_input(input(&offered, WorkOrderInput::accept()), key("k-2"))
            .await
            .unwrap(),
    );

    // The first read of the item after the accept: its one claim is the
    // colleague's, and the first member's key stands nowhere in the item.
    let moved = rig
        .reviewer()
        .get(None, None, held.id.clone())
        .await
        .unwrap();
    assert_eq!(
        moved.claim.as_ref().map(|claim| &claim.owner.key),
        Some(&member("reviewer"))
    );
    let as_written = serde_json::to_string(&moved).unwrap();
    assert!(
        !as_written.contains(first_holder.id.as_str()),
        "the first holder's key is nowhere in the item: {as_written}"
    );

    // The colleague records its evidence on the item and closes the order
    // completed, with a result for the member that handed the item over.
    rig.reviewer()
        .add_evidence(AddEvidenceRequest {
            id: moved.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: moved.revision,
            evidence: WorkEvidenceRef::new("report", "ev-1"),
        })
        .await
        .unwrap();
    let closed = committed(
        rig.reviewer()
            .order_input(
                input(
                    &accepted,
                    WorkOrderInput::close_with(
                        WorkOrderCloseOutcome::Completed,
                        vec![WorkOrderEvidenceRef::item("ev-1")],
                        None,
                        Some(RESULT.to_string()),
                    ),
                ),
                key("k-3"),
            )
            .await
            .unwrap(),
    );
    assert_eq!(closed.state, WorkOrderState::Closed);

    // The first member's own read of its order: closed, completed, and the
    // result as the colleague stated it.
    let read = rig.liaison().get_order(&offered.order_id).await.unwrap();
    assert_eq!(read.state, WorkOrderState::Closed);
    let closure = read
        .closure
        .as_ref()
        .expect("the offerer reads the closure");
    assert_eq!(closure.outcome, WorkOrderCloseOutcome::Completed);
    assert_eq!(closure.result.as_deref(), Some(RESULT));

    // A member that is no party of the order reads nothing of it.
    assert!(matches!(
        refusal(rig.analyst().get_order(&offered.order_id).await),
        WorkOrderRefusal::OrderNotFound { .. }
    ));
}

#[tokio::test]
async fn only_the_intended_acceptor_in_its_pinned_seat_accepts() {
    let rig = Rig::new();
    let item = rig.held_item(&member("liaison"), "the report").await;
    let offered = committed(
        rig.liaison()
            .offer_order(transfer("reviewer", &item), key("k-1"))
            .await
            .unwrap(),
    );
    let written = rig.written().await;
    let accept = || input(&offered, WorkOrderInput::accept());

    // The offerer is a party, on the wrong side.
    let by_offerer = refusal(rig.liaison().order_input(accept(), key("k-2")).await);
    assert_eq!(by_offerer, WorkOrderRefusal::NotIntendedAcceptor);
    // Anybody else learns nothing of the order.
    for service in [rig.outsider(), rig.analyst(), rig.bound(ops_actor())] {
        let refused = refusal(service.order_input(accept(), key("k-2")).await);
        assert_eq!(
            refused,
            WorkOrderRefusal::OrderNotFound {
                order_id: offered.order_id.clone()
            }
        );
    }
    // The reviewer's name in another seat is another party.
    let respawned = rig.bound(WorkActor::mob_member(member("reviewer"), seat(2)).unwrap());
    let refused = refusal(respawned.order_input(accept(), key("k-2")).await);
    assert_eq!(refused.code(), "order_not_found");
    assert_eq!(
        refusal(respawned.get_order(&offered.order_id).await).code(),
        "order_not_found"
    );
    let (page, _) = respawned
        .orders_page(WorkOrderFilter {
            mine: Some(WorkOrderRole::Acceptor),
            ..WorkOrderFilter::default()
        })
        .await
        .unwrap();
    assert!(page.is_empty());

    // The acceptor itself at a version it did not read.
    let stale = refusal(
        rig.reviewer()
            .order_input(
                WorkOrderInputRequest::new(offered.order_id.clone(), 7, WorkOrderInput::accept()),
                key("k-2"),
            )
            .await,
    );
    assert_eq!(
        stale,
        WorkOrderRefusal::StaleOrderVersion {
            order_id: offered.order_id.clone(),
            expected: 7,
            current: 1
        }
    );
    // An order that does not exist.
    let missing = WorkOrderId::generated();
    let refused = refusal(
        rig.reviewer()
            .order_input(
                WorkOrderInputRequest::new(missing.clone(), 1, WorkOrderInput::accept()),
                key("k-2"),
            )
            .await,
    );
    assert_eq!(
        refused,
        WorkOrderRefusal::OrderNotFound { order_id: missing }
    );

    // Nothing above wrote anything, the key included.
    assert_eq!(rig.written().await, written);
    assert_eq!(rig.item(&item.id).await, item);
    committed(
        rig.reviewer()
            .order_input(accept(), key("k-2"))
            .await
            .unwrap(),
    );
}

#[tokio::test]
async fn a_transfer_is_not_accepted_once_the_item_moved_or_changed_hands() {
    let rig = Rig::new();
    let item = rig.held_item(&member("liaison"), "the report").await;
    let offered = committed(
        rig.liaison()
            .offer_order(transfer("reviewer", &item), key("k-1"))
            .await
            .unwrap(),
    );
    let written = rig.written().await;

    // The offerer writes the item after offering it.
    let revised = rig
        .unbound()
        .update(UpdateWorkItemRequest {
            id: item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: item.revision,
            title: Some("the report, revised".to_string()),
            description: None,
            priority: None,
            completion_policy: None,
            labels: None,
            due_at: None,
            not_before: None,
            snoozed_until: None,
            external_refs: Vec::new(),
        })
        .await
        .unwrap();
    let refused = refusal(
        rig.reviewer()
            .order_input(input(&offered, WorkOrderInput::accept()), key("k-2"))
            .await,
    );
    assert_eq!(
        refused,
        WorkOrderRefusal::ItemRevisionMoved {
            item_id: item.id.clone(),
            pinned: item.revision,
            current: revised.revision
        }
    );

    // The offerer lets the item go.
    let released = rig
        .unbound()
        .release(ReleaseWorkItemRequest {
            id: item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: revised.revision,
        })
        .await
        .unwrap();
    let refused = refusal(
        rig.reviewer()
            .order_input(input(&offered, WorkOrderInput::accept()), key("k-2"))
            .await,
    );
    assert_eq!(refused.code(), "item_not_transferable");

    // Nothing was written: the order is still offered at version 1.
    assert_eq!(rig.written().await, written);
    assert_eq!(
        rig.stored(&offered.order_id).await.state,
        WorkOrderState::Offered
    );
    assert_eq!(rig.item(&item.id).await, released);
}

#[tokio::test]
async fn an_item_the_claim_would_not_admit_cannot_change_hands_yet() {
    // The item machine has no transfer of its own yet, so the move is its
    // release followed by its claim, and the claim's eligibility rules
    // decide: a snoozed item is not handed over. This row pins that limit;
    // it is expected to change when the machine gains its transfer.
    let rig = Rig::new();
    let item = rig.held_item(&member("liaison"), "the report").await;
    let snoozed = rig
        .unbound()
        .update(UpdateWorkItemRequest {
            id: item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: item.revision,
            title: None,
            description: None,
            priority: None,
            completion_policy: None,
            labels: None,
            due_at: None,
            not_before: None,
            snoozed_until: Some(Utc::now() + Duration::hours(1)),
            external_refs: Vec::new(),
        })
        .await
        .unwrap();
    let offered = committed(
        rig.liaison()
            .offer_order(transfer("reviewer", &snoozed), key("k-1"))
            .await
            .unwrap(),
    );
    let written = rig.written().await;

    let error = graph_error(
        rig.reviewer()
            .order_input(input(&offered, WorkOrderInput::accept()), key("k-2"))
            .await,
    );

    assert!(
        matches!(error, WorkGraphError::InvalidTransition(_)),
        "{error:?}"
    );
    assert_eq!(rig.written().await, written);
    assert_eq!(rig.item(&item.id).await, snoozed);
    assert_eq!(
        rig.stored(&offered.order_id).await.state,
        WorkOrderState::Offered
    );
}

#[tokio::test]
async fn accepting_an_assign_creates_the_item_claimed_by_the_acceptor() {
    let rig = Rig::new();
    let request = OfferWorkOrderRequest::assign(
        to("reviewer"),
        ProposedWorkItem::new("review the design").with_description("sections 2 to 4"),
    )
    .with_terms(WorkOrderTerms::default().with_holder_lease_seconds(900));
    let offered = committed(
        rig.liaison()
            .offer_order(request, key("k-1"))
            .await
            .unwrap(),
    );
    assert!(rig.items().await.is_empty());

    let accepted = committed(
        rig.reviewer()
            .order_input(input(&offered, WorkOrderInput::accept()), key("k-2"))
            .await
            .unwrap(),
    );

    let items = rig.items().await;
    assert_eq!(items.len(), 1);
    let item = &items[0];
    assert_eq!(item.title, "review the design");
    assert_eq!(item.description.as_deref(), Some("sections 2 to 4"));
    assert_eq!(item.status, WorkStatus::InProgress);
    let claim = item.claim.as_ref().unwrap();
    assert_eq!(claim.owner.key, member("reviewer"));
    assert!(claim.lease_expires_at.is_some());
    assert_eq!(
        rig.item_ledger_kinds().await,
        vec![WorkGraphEventKind::Created, WorkGraphEventKind::Claimed]
    );

    // The created item is the order's subject from now on.
    let order = rig.stored(&offered.order_id).await;
    assert_eq!(order.state, WorkOrderState::Accepted);
    assert_eq!(
        order.subject,
        WorkOrderSubject::item(item.id.clone(), item.revision)
    );
    assert_eq!(
        accepted.item,
        Some(WorkOrderItemChange {
            item_id: item.id.clone(),
            revision_before: None,
            revision_after: item.revision,
        })
    );
    assert!(rig.ledger().await[1].transfer.is_none());
}

#[tokio::test]
async fn an_accepted_child_is_linked_under_the_parent_its_offerer_holds() {
    let rig = Rig::new();
    let parent = rig.held_item(&member("liaison"), "the release").await;
    let request =
        assign("reviewer", "review the notes").with_parent(WorkOrderParent::new(parent.id.clone()));
    let offered = committed(
        rig.liaison()
            .offer_order(request, key("k-1"))
            .await
            .unwrap(),
    );
    assert_eq!(
        rig.stored(&offered.order_id).await.parent,
        Some(WorkOrderParent::new(parent.id.clone()))
    );

    let accepted = committed(
        rig.reviewer()
            .order_input(input(&offered, WorkOrderInput::accept()), key("k-2"))
            .await
            .unwrap(),
    );

    let child = accepted.item.unwrap().item_id;
    let edges = rig.store.list_edges(REALM, &namespace()).await.unwrap();
    assert_eq!(edges.len(), 1);
    assert_eq!(edges[0].kind, WorkEdgeKind::Parent);
    assert_eq!((&edges[0].from_id, &edges[0].to_id), (&child, &parent.id));
    // The parent itself is untouched.
    assert_eq!(rig.item(&parent.id).await, parent);
    let (children, _) = rig
        .liaison()
        .orders_page(WorkOrderFilter {
            parent_item_id: Some(parent.id.clone()),
            ..WorkOrderFilter::default()
        })
        .await
        .unwrap();
    assert_eq!(children.len(), 1);
}

#[tokio::test]
async fn a_child_is_not_accepted_once_its_offerer_let_the_parent_go() {
    let rig = Rig::new();
    let parent = rig.held_item(&member("liaison"), "the release").await;
    let request =
        assign("reviewer", "review the notes").with_parent(WorkOrderParent::new(parent.id.clone()));
    let offered = committed(
        rig.liaison()
            .offer_order(request, key("k-1"))
            .await
            .unwrap(),
    );
    rig.unbound()
        .release(ReleaseWorkItemRequest {
            id: parent.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: parent.revision,
        })
        .await
        .unwrap();
    let written = rig.written().await;

    let refused = refusal(
        rig.reviewer()
            .order_input(input(&offered, WorkOrderInput::accept()), key("k-2"))
            .await,
    );

    assert_eq!(
        refused,
        WorkOrderRefusal::ParentNotHeld {
            item_id: parent.id.clone()
        }
    );
    assert_eq!(rig.written().await, written);
    assert_eq!(rig.items().await.len(), 1);
}

#[tokio::test]
async fn an_accept_after_the_offers_time_records_the_expiry_and_is_refused() {
    let rig = Rig::new();
    let expires_at = DateTime::from_timestamp_millis(
        (Utc::now() + Duration::milliseconds(40)).timestamp_millis(),
    )
    .unwrap();
    let request = assign("reviewer", "a task")
        .with_terms(WorkOrderTerms::default().with_offer_expires_at(expires_at));
    let offered = committed(
        rig.liaison()
            .offer_order(request, key("k-1"))
            .await
            .unwrap(),
    );
    tokio::time::sleep(StdDuration::from_millis(80)).await;

    // A caller that is no party observes nothing and causes no commit.
    let stranger = refusal(
        rig.outsider()
            .order_input(input(&offered, WorkOrderInput::accept()), key("k-0"))
            .await,
    );
    assert_eq!(stranger.code(), "order_not_found");
    assert_eq!(
        rig.stored(&offered.order_id).await.state,
        WorkOrderState::Offered
    );

    let refused = refusal(
        rig.reviewer()
            .order_input(input(&offered, WorkOrderInput::accept()), key("k-2"))
            .await,
    );
    assert_eq!(
        refused,
        WorkOrderRefusal::OfferExpired {
            order_id: offered.order_id.clone(),
            expired_at: expires_at
        }
    );

    // The commit recorded the expiry as an act of no party.
    let order = rig.stored(&offered.order_id).await;
    assert_eq!(order.state, WorkOrderState::Expired);
    assert_eq!(order.version, 2);
    let decision = order.decision(WorkOrderStep::Decision).unwrap();
    assert_eq!(decision.input, WorkOrderInputKind::Expire);
    assert!(decision.actor.is_none() && decision.identity.is_none());
    assert!(order.receipt(WorkOrderStep::Decision).is_none());
    assert_eq!(
        rig.ledger_kinds().await,
        vec![WorkOrderEventKind::Offered, WorkOrderEventKind::Expired]
    );
    // The refused key was not recorded: the same key again is answered
    // from the order as it now is. No item was ever created.
    assert_eq!(rig.written().await.keys, 1);
    let again = refusal(
        rig.reviewer()
            .order_input(
                WorkOrderInputRequest::new(order.id.clone(), 2, WorkOrderInput::accept()),
                key("k-2"),
            )
            .await,
    );
    assert_eq!(again.code(), "order_state_mismatch");
    assert!(rig.items().await.is_empty());
}

// ---------------------------------------------------------------------
// Decline and withdraw
// ---------------------------------------------------------------------

#[tokio::test]
async fn the_acceptor_declines_and_the_order_takes_no_further_input() {
    let rig = Rig::new();
    let offered = committed(
        rig.liaison()
            .offer_order(assign("reviewer", "a task"), key("k-1"))
            .await
            .unwrap(),
    );
    let reason = WorkOrderReason::new(WorkOrderReasonCode::Unspecified).with_note("no capacity");
    let decline = || input(&offered, WorkOrderInput::decline(reason.clone()));

    // Only the acceptor declines.
    assert_eq!(
        refusal(rig.liaison().order_input(decline(), key("k-2")).await),
        WorkOrderRefusal::NotIntendedAcceptor
    );
    assert_eq!(
        refusal(rig.outsider().order_input(decline(), key("k-2")).await).code(),
        "order_not_found"
    );

    let declined = committed(
        rig.reviewer()
            .order_input(decline(), key("k-2"))
            .await
            .unwrap(),
    );
    assert_eq!(declined.step, WorkOrderStep::Decision);
    assert_eq!(declined.input, WorkOrderInputKind::Decline);
    assert_eq!(declined.state, WorkOrderState::Declined);
    assert_eq!(declined.order_version, 2);
    assert!(declined.item.is_none());

    let order = rig.stored(&offered.order_id).await;
    assert_eq!(order.state, WorkOrderState::Declined);
    assert!(order.terminal_at.is_some());
    let decision = order.decision(WorkOrderStep::Decision).unwrap();
    assert_eq!(decision.reason, Some(reason.clone()));
    assert_eq!(
        &decision.actor.as_ref().unwrap().party,
        reviewer_actor().party()
    );
    // A declined assign leaves nothing behind in the graph.
    assert!(rig.items().await.is_empty());

    // A replay answers the first receipt; other content under the key is
    // a conflict that names the order and the step.
    assert_eq!(
        rig.reviewer()
            .order_input(decline(), key("k-2"))
            .await
            .unwrap(),
        WorkOrderOutcome::Replayed {
            receipt: declined.clone()
        }
    );
    let other = input(
        &offered,
        WorkOrderInput::decline(WorkOrderReason::new(
            WorkOrderReasonCode::ProtocolUnsupported,
        )),
    );
    assert_eq!(
        rig.reviewer().order_input(other, key("k-2")).await.unwrap(),
        WorkOrderOutcome::Conflict {
            input_key: key("k-2"),
            order_id: offered.order_id.clone(),
            step: WorkOrderStep::Decision
        }
    );

    // A new key at the old version is stale; at the new version the state
    // refuses, for either party.
    let stale = refusal(
        rig.reviewer()
            .order_input(input(&offered, WorkOrderInput::accept()), key("k-3"))
            .await,
    );
    assert_eq!(stale.code(), "stale_order_version");
    for (service, late) in [
        (rig.reviewer(), WorkOrderInput::accept()),
        (rig.liaison(), WorkOrderInput::withdraw()),
    ] {
        let refused = refusal(
            service
                .order_input(input(&declined, late), key("k-3"))
                .await,
        );
        assert_eq!(
            refused,
            WorkOrderRefusal::OrderStateMismatch {
                order_id: offered.order_id.clone(),
                state: WorkOrderState::Declined,
                version: 2,
                holder: None
            }
        );
    }
    assert_eq!(rig.written().await.keys, 2);
}

#[tokio::test]
async fn the_offerer_withdraws_an_undecided_offer() {
    let rig = Rig::new();
    let item = rig.held_item(&member("liaison"), "the report").await;
    let offered = committed(
        rig.liaison()
            .offer_order(transfer("reviewer", &item), key("k-1"))
            .await
            .unwrap(),
    );

    // The acceptor cannot withdraw; a stranger learns nothing.
    assert_eq!(
        refusal(
            rig.reviewer()
                .order_input(input(&offered, WorkOrderInput::withdraw()), key("k-2"))
                .await
        ),
        WorkOrderRefusal::NotOfferer
    );
    assert_eq!(
        refusal(
            rig.outsider()
                .order_input(input(&offered, WorkOrderInput::withdraw()), key("k-2"))
                .await
        )
        .code(),
        "order_not_found"
    );

    let withdrawn = committed(
        rig.liaison()
            .order_input(input(&offered, WorkOrderInput::withdraw()), key("k-2"))
            .await
            .unwrap(),
    );
    assert_eq!(withdrawn.state, WorkOrderState::Withdrawn);
    assert_eq!(withdrawn.input, WorkOrderInputKind::Withdraw);

    let order = rig.stored(&offered.order_id).await;
    assert_eq!(order.state, WorkOrderState::Withdrawn);
    // A reason that says nothing is recorded as none.
    assert!(
        order
            .decision(WorkOrderStep::Decision)
            .unwrap()
            .reason
            .is_none()
    );
    // The item never moved, and its offered slot is free again.
    assert_eq!(rig.item(&item.id).await, item);
    committed(
        rig.liaison()
            .offer_order(transfer("analyst", &item), key("k-3"))
            .await
            .unwrap(),
    );
    // The withdrawn offer cannot be accepted.
    let late = refusal(
        rig.reviewer()
            .order_input(input(&withdrawn, WorkOrderInput::accept()), key("k-4"))
            .await,
    );
    assert_eq!(late.code(), "order_state_mismatch");
}

// ---------------------------------------------------------------------
// Close
// ---------------------------------------------------------------------

/// An accepted assign from the liaison to the reviewer: the accept's receipt
/// and the item it created.
async fn accepted_assign(rig: &Rig) -> (WorkOrderReceipt, WorkItem) {
    let offered = committed(
        rig.liaison()
            .offer_order(assign("reviewer", "review the design"), key("offer"))
            .await
            .unwrap(),
    );
    let accepted = committed(
        rig.reviewer()
            .order_input(input(&offered, WorkOrderInput::accept()), key("accept"))
            .await
            .unwrap(),
    );
    let item = rig.item(&accepted.item.as_ref().unwrap().item_id).await;
    (accepted, item)
}

async fn add_evidence(rig: &Rig, item: &WorkItem, evidence: WorkEvidenceRef) -> WorkItem {
    rig.unbound()
        .add_evidence(AddEvidenceRequest {
            id: item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: item.revision,
            evidence,
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn the_holder_closes_with_evidence_and_the_item_closes_with_the_order() {
    let rig = Rig::new();
    let (accepted, item) = accepted_assign(&rig).await;
    let close = |evidence: Vec<WorkOrderEvidenceRef>| {
        input(
            &accepted,
            WorkOrderInput::close(WorkOrderCloseOutcome::Completed, evidence),
        )
    };
    let written = rig.written().await;

    // Completed needs evidence, and evidence the item holds.
    let none = refusal(
        rig.reviewer()
            .order_input(close(Vec::new()), key("k-3"))
            .await,
    );
    assert_eq!(none, WorkOrderRefusal::EvidenceRequired);
    let unknown = refusal(
        rig.reviewer()
            .order_input(close(vec![WorkOrderEvidenceRef::item("ev-9")]), key("k-3"))
            .await,
    );
    assert_eq!(
        unknown,
        WorkOrderRefusal::EvidenceUnknown {
            evidence_id: "ev-9".to_string()
        }
    );
    // A digest is the other side's form of evidence, not a local holder's.
    let digest = refusal(
        rig.reviewer()
            .order_input(
                close(vec![WorkOrderEvidenceRef::counterpart_digest(
                    "report", "abc",
                )]),
                key("k-3"),
            )
            .await,
    );
    assert_eq!(digest.code(), "evidence_unknown");
    // Only the holder closes.
    let item = add_evidence(&rig, &item, WorkEvidenceRef::new("report", "ev-1")).await;
    let good = || close(vec![WorkOrderEvidenceRef::item("ev-1")]);
    assert_eq!(
        refusal(rig.liaison().order_input(good(), key("k-3")).await),
        WorkOrderRefusal::NotIntendedAcceptor
    );
    assert_eq!(rig.written().await, written);
    assert_eq!(rig.item(&item.id).await, item);

    let closed = committed(
        rig.reviewer()
            .order_input(good(), key("k-3"))
            .await
            .unwrap(),
    );

    assert_eq!(closed.step, WorkOrderStep::Closure);
    assert_eq!(closed.input, WorkOrderInputKind::Close);
    assert_eq!(closed.state, WorkOrderState::Closed);
    assert_eq!(closed.order_version, 3);
    let done = rig.item(&item.id).await;
    assert_eq!(done.status, WorkStatus::Completed);
    assert!(done.claim.is_none());
    assert_eq!(
        closed.item,
        Some(WorkOrderItemChange {
            item_id: item.id.clone(),
            revision_before: Some(item.revision),
            revision_after: done.revision,
        })
    );

    let order = rig.stored(&accepted.order_id).await;
    assert_eq!(order.state, WorkOrderState::Closed);
    assert!(order.holder().is_none() && order.terminal_at.is_some());
    let closure = order.closure.as_ref().unwrap();
    assert_eq!(closure.outcome, WorkOrderCloseOutcome::Completed);
    assert_eq!(closure.evidence, vec![WorkOrderEvidenceRef::item("ev-1")]);
    assert!(closure.successor.is_none());
    // Three keyed steps, three receipts, each still its own.
    assert_eq!(order.decisions.len(), 3);
    assert_eq!(
        order.receipt(WorkOrderStep::Decision),
        Some(accepted.clone())
    );
    assert_eq!(order.receipt(WorkOrderStep::Closure), Some(closed.clone()));
    assert_eq!(
        rig.ledger_kinds().await,
        vec![
            WorkOrderEventKind::Offered,
            WorkOrderEventKind::Accepted,
            WorkOrderEventKind::Closed
        ]
    );
    assert_eq!(
        rig.item_ledger_kinds().await.last(),
        Some(&WorkGraphEventKind::Closed)
    );

    // A lost reply to the accept is still answered with the accept's
    // receipt after the order closed.
    let replayed = rig
        .reviewer()
        .order_input(
            WorkOrderInputRequest::new(order.id.clone(), 1, WorkOrderInput::accept()),
            key("accept"),
        )
        .await
        .unwrap();
    assert_eq!(replayed, WorkOrderOutcome::Replayed { receipt: accepted });
    // A closed order takes no second closure.
    let twice = refusal(
        rig.reviewer()
            .order_input(
                WorkOrderInputRequest::new(
                    order.id.clone(),
                    3,
                    WorkOrderInput::close(WorkOrderCloseOutcome::Failed, Vec::new()),
                ),
                key("k-4"),
            )
            .await,
    );
    assert_eq!(twice.code(), "order_state_mismatch");
}

#[tokio::test]
async fn withdrawn_evidence_does_not_close_and_an_unsuccessful_closure_needs_none() {
    let rig = Rig::new();
    let (accepted, item) = accepted_assign(&rig).await;
    let item = add_evidence(&rig, &item, WorkEvidenceRef::new("report", "ev-1")).await;
    let mut withdrawal = WorkEvidenceRef::new("report", "ev-2");
    withdrawal.withdraws = BTreeSet::from(["ev-1".to_string()]);
    add_evidence(&rig, &item, withdrawal).await;

    let refused = refusal(
        rig.reviewer()
            .order_input(
                input(
                    &accepted,
                    WorkOrderInput::close(
                        WorkOrderCloseOutcome::Completed,
                        vec![WorkOrderEvidenceRef::item("ev-1")],
                    ),
                ),
                key("k-3"),
            )
            .await,
    );
    assert_eq!(
        refused,
        WorkOrderRefusal::EvidenceUnknown {
            evidence_id: "ev-1".to_string()
        }
    );

    let reason =
        WorkOrderReason::new(WorkOrderReasonCode::Unspecified).with_note("blocked upstream");
    let failed = committed(
        rig.reviewer()
            .order_input(
                input(
                    &accepted,
                    WorkOrderInput::close_because(
                        WorkOrderCloseOutcome::Failed,
                        Vec::new(),
                        reason.clone(),
                    ),
                ),
                key("k-3"),
            )
            .await
            .unwrap(),
    );
    assert_eq!(failed.state, WorkOrderState::Closed);
    let order = rig.stored(&accepted.order_id).await;
    assert_eq!(
        order.closure.as_ref().unwrap().outcome,
        WorkOrderCloseOutcome::Failed
    );
    assert_eq!(
        order.decision(WorkOrderStep::Closure).unwrap().reason,
        Some(reason)
    );
    assert_eq!(rig.item(&item.id).await.status, WorkStatus::Failed);
}

#[tokio::test]
async fn an_order_is_not_closed_before_it_is_accepted() {
    let rig = Rig::new();
    let offered = committed(
        rig.liaison()
            .offer_order(assign("reviewer", "a task"), key("k-1"))
            .await
            .unwrap(),
    );

    let refused = refusal(
        rig.reviewer()
            .order_input(
                input(
                    &offered,
                    WorkOrderInput::close(WorkOrderCloseOutcome::Cancelled, Vec::new()),
                ),
                key("k-2"),
            )
            .await,
    );

    assert_eq!(
        refused,
        WorkOrderRefusal::OrderStateMismatch {
            order_id: offered.order_id.clone(),
            state: WorkOrderState::Offered,
            version: 1,
            holder: None
        }
    );
}

#[tokio::test]
async fn a_holder_that_let_the_item_go_cannot_close_and_the_order_lapses() {
    let rig = Rig::new();
    let (accepted, item) = accepted_assign(&rig).await;
    rig.unbound()
        .release(ReleaseWorkItemRequest {
            id: item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: item.revision,
        })
        .await
        .unwrap();
    let close = input(
        &accepted,
        WorkOrderInput::close(WorkOrderCloseOutcome::Cancelled, Vec::new()),
    );

    let refused = refusal(rig.reviewer().order_input(close.clone(), key("k-3")).await);

    let lapsed = WorkOrderRefusal::OrderStateMismatch {
        order_id: accepted.order_id.clone(),
        state: WorkOrderState::Lapsed,
        version: 3,
        holder: None,
    };
    assert_eq!(refused, lapsed);
    let order = rig.stored(&accepted.order_id).await;
    assert_eq!(order.state, WorkOrderState::Lapsed);
    assert_eq!(order.version, 3);
    let decision = order.decision(WorkOrderStep::Closure).unwrap();
    assert_eq!(decision.input, WorkOrderInputKind::Lapse);
    assert_eq!(
        decision.lapse_cause,
        Some(WorkOrderLapseCause::HolderClaimEnded)
    );
    assert!(decision.actor.is_none() && decision.identity.is_none());
    assert!(order.closure.is_none());
    assert_eq!(
        rig.ledger_kinds().await.last(),
        Some(&WorkOrderEventKind::Lapsed)
    );
    // The refused key was not recorded, and the item was not closed.
    assert_eq!(rig.written().await.keys, 2);
    assert_eq!(rig.item(&item.id).await.status, WorkStatus::Open);
    let again = refusal(rig.reviewer().order_input(close, key("k-3")).await);
    assert_eq!(again.code(), "stale_order_version");
}

// ---------------------------------------------------------------------
// One item, two orders
// ---------------------------------------------------------------------

#[tokio::test]
async fn a_holder_that_transfers_the_item_on_closes_its_order_as_handed_over() {
    let rig = Rig::new();
    let item = rig.held_item(&member("liaison"), "the report").await;
    let first = committed(
        rig.liaison()
            .offer_order(transfer("reviewer", &item), key("k-1"))
            .await
            .unwrap(),
    );
    committed(
        rig.reviewer()
            .order_input(input(&first, WorkOrderInput::accept()), key("k-2"))
            .await
            .unwrap(),
    );
    let held = rig.item(&item.id).await;

    // The former owner can no longer offer the item: it is not its.
    let former = refusal(
        rig.liaison()
            .offer_order(transfer("analyst", &held), key("k-3"))
            .await,
    );
    assert_eq!(former.code(), "old_owner_mismatch");

    // The holder offers it on, and the analyst accepts.
    let second = committed(
        rig.reviewer()
            .offer_order(transfer("analyst", &held), key("k-3"))
            .await
            .unwrap(),
    );
    committed(
        rig.analyst()
            .order_input(input(&second, WorkOrderInput::accept()), key("k-4"))
            .await
            .unwrap(),
    );

    assert_eq!(
        rig.item(&item.id).await.claim.unwrap().owner.key,
        member("analyst")
    );
    // The first order ended in the same commit, by no party.
    let ended = rig.stored(&first.order_id).await;
    assert_eq!(ended.state, WorkOrderState::Closed);
    assert_eq!(ended.version, 3);
    let closure = ended.closure.as_ref().unwrap();
    assert_eq!(closure.outcome, WorkOrderCloseOutcome::HandedOver);
    assert_eq!(closure.successor, Some(second.order_id.clone()));
    let decision = ended.decision(WorkOrderStep::Closure).unwrap();
    assert_eq!(decision.input, WorkOrderInputKind::HandOver);
    assert!(decision.actor.is_none() && decision.identity.is_none());
    assert!(ended.receipt(WorkOrderStep::Closure).is_none());
    let successor = rig.stored(&second.order_id).await;
    assert_eq!(successor.holder(), Some(analyst_actor().party()));
    assert_eq!(
        rig.ledger_kinds().await,
        vec![
            WorkOrderEventKind::Offered,
            WorkOrderEventKind::Accepted,
            WorkOrderEventKind::Offered,
            WorkOrderEventKind::Closed,
            WorkOrderEventKind::Accepted
        ]
    );
    // The former holder cannot close what it handed on.
    let late = refusal(
        rig.reviewer()
            .order_input(
                WorkOrderInputRequest::new(
                    first.order_id.clone(),
                    3,
                    WorkOrderInput::close(WorkOrderCloseOutcome::Cancelled, Vec::new()),
                ),
                key("k-5"),
            )
            .await,
    );
    assert_eq!(late.code(), "order_state_mismatch");
}

// ---------------------------------------------------------------------
// The other side of an exchange
// ---------------------------------------------------------------------

#[tokio::test]
async fn an_offer_to_a_counterpart_pins_its_declarations_generation() {
    let rig = Rig::new();
    let designation = WorkOrderDesignation::counterpart(exchange(), other_side());
    let request =
        || OfferWorkOrderRequest::assign(designation.clone(), ProposedWorkItem::new("a study"));

    // No declaration stands: refused like every other acceptor.
    let refused = refusal(rig.liaison().offer_order(request(), key("k-1")).await);
    assert_eq!(refused, WorkOrderRefusal::AuthorityNotLive);
    assert_eq!(rig.facts.exchange_asks(), 1);
    assert_eq!(rig.written().await, NOTHING);

    rig.facts.declare_exchange(&exchange(), Some(4));
    let offered = committed(
        rig.liaison()
            .offer_order(request(), key("k-1"))
            .await
            .unwrap(),
    );
    let order = rig.stored(&offered.order_id).await;
    assert_eq!(
        order.acceptor,
        WorkOrderParty::counterpart(exchange(), 4, other_side())
    );
    let (by_exchange, _) = rig
        .liaison()
        .orders_page(WorkOrderFilter {
            exchange: Some(exchange()),
            ..WorkOrderFilter::default()
        })
        .await
        .unwrap();
    // The offerer of an order sent to the other side is told what the host
    // answers about that side having it yet; this host says nothing of it.
    let mut as_read = as_read_by(&rig.liaison(), &order);
    as_read.carried = Some(crate::WorkOrderCarried::NotKnown);
    assert_eq!(by_exchange, vec![as_read]);

    // The other side decides it: its offerer cannot end it here. The
    // offerer's withdraw asks the other side to take the offer back, once,
    // and ends nothing.
    let asked = committed(
        rig.liaison()
            .order_input(input(&offered, WorkOrderInput::withdraw()), key("k-2"))
            .await
            .unwrap(),
    );
    assert_eq!(
        (asked.step, asked.state, asked.order_version),
        (WorkOrderStep::TakeBack, WorkOrderState::Offered, 2)
    );
    let again = refusal(
        rig.liaison()
            .order_input(input(&asked, WorkOrderInput::withdraw()), key("k-2b"))
            .await,
    );
    assert_eq!(
        again,
        WorkOrderRefusal::CounterpartDecides {
            order_id: order.id.clone()
        }
    );

    // The other side's mirrored accept moves the order and creates no item
    // in this graph.
    let counterpart = rig.bound(WorkActor::counterpart(exchange(), 4, other_side()));
    let accepted = committed(
        counterpart
            .order_input(input(&asked, WorkOrderInput::accept()), key("k-3"))
            .await
            .unwrap(),
    );
    assert_eq!(accepted.state, WorkOrderState::Accepted);
    assert!(accepted.item.is_none());
    assert!(rig.items().await.is_empty());
    // A later generation of the same exchange is another party.
    let later = rig.bound(WorkActor::counterpart(exchange(), 5, other_side()));
    assert_eq!(
        refusal(later.get_order(&order.id).await).code(),
        "order_not_found"
    );
}

#[tokio::test]
async fn a_counterparts_offer_needs_its_declaration_and_a_declared_applied_member() {
    let rig = Rig::new();
    let counterpart = rig.bound(WorkActor::counterpart(exchange(), 4, other_side()));
    let request = || {
        assign("reviewer", "a study")
            .with_counterpart_order(crate::WorkCounterpartOrderRef::new("their-order-1").unwrap())
    };

    // Its own declaration does not stand (or stands at another generation):
    // refused before the acceptor is asked about.
    for generation in [None, Some(5)] {
        rig.facts.declare_exchange(&exchange(), generation);
        refused_before_the_acceptor(
            &rig,
            &counterpart,
            "reviewer",
            request(),
            "authority_not_live",
            NOTHING,
        )
        .await;
    }

    rig.facts.declare_exchange(&exchange(), Some(4));
    // A member no declaration names takes no offer of an exchange.
    rig.facts
        .apply(&member("reviewer"), WorkOfferApplyFact::NotDeclared);
    let refused = refusal(counterpart.offer_order(request(), key("k-1")).await);
    assert_eq!(refused.code(), "authority_not_live");
    assert_eq!(rig.written().await, NOTHING);

    rig.facts.eligible(&member("reviewer"), seat(1));
    let offered = committed(
        counterpart
            .offer_order(request(), key("k-1"))
            .await
            .unwrap(),
    );
    let order = rig.stored(&offered.order_id).await;
    assert_eq!(
        order.offerer,
        WorkOrderParty::counterpart(exchange(), 4, other_side())
    );
    assert_eq!(
        order.counterpart_order.as_ref().map(|order| order.as_str()),
        Some("their-order-1")
    );
    // Only the other side may say that an offer is the half of its order.
    let error = graph_error(rig.liaison().offer_order(request(), key("k-2")).await);
    assert!(
        matches!(error, WorkGraphError::InvalidInput(_)),
        "{error:?}"
    );
}

// ---------------------------------------------------------------------
// Reads
// ---------------------------------------------------------------------

#[tokio::test]
async fn a_page_lists_the_actors_own_orders_newest_first_with_a_cursor() {
    let rig = Rig::new();
    let mut made = Vec::new();
    for index in 0..3 {
        let receipt = committed(
            rig.liaison()
                .offer_order(
                    assign("reviewer", &format!("task {index}")),
                    key(&format!("liaison-{index}")),
                )
                .await
                .unwrap(),
        );
        made.push(receipt);
    }
    let back = committed(
        rig.reviewer()
            .offer_order(assign("liaison", "a favour"), key("reviewer-0"))
            .await
            .unwrap(),
    );
    // An order the liaison and the reviewer are no party of.
    let foreign = committed(
        rig.analyst()
            .offer_order(
                OfferWorkOrderRequest::assign(
                    WorkOrderDesignation::local(WorkOwnerKey::principal("user-17").unwrap()),
                    ProposedWorkItem::new("not theirs"),
                ),
                key("analyst-0"),
            )
            .await
            .unwrap(),
    );
    let ids = |orders: &[WorkOrderRead]| {
        orders
            .iter()
            .map(|read| read.id.clone())
            .collect::<Vec<_>>()
    };
    let newest_first = vec![
        back.order_id.clone(),
        made[2].order_id.clone(),
        made[1].order_id.clone(),
        made[0].order_id.clone(),
    ];

    // Everything the liaison is a party of, newest first, and nothing else.
    let (all, cursor) = rig
        .liaison()
        .orders_page(WorkOrderFilter::default())
        .await
        .unwrap();
    assert_eq!(ids(&all), newest_first);
    assert!(cursor.is_none());
    assert!(!ids(&all).contains(&foreign.order_id));

    // The part the actor plays is resolved from the bound actor.
    let mine = |role| WorkOrderFilter {
        mine: Some(role),
        ..WorkOrderFilter::default()
    };
    let (offered_by_liaison, _) = rig
        .liaison()
        .orders_page(mine(WorkOrderRole::Offerer))
        .await
        .unwrap();
    assert_eq!(ids(&offered_by_liaison), newest_first[1..].to_vec());
    let (for_liaison, _) = rig
        .liaison()
        .orders_page(mine(WorkOrderRole::Acceptor))
        .await
        .unwrap();
    assert_eq!(ids(&for_liaison), vec![back.order_id.clone()]);
    let (held, _) = rig
        .liaison()
        .orders_page(mine(WorkOrderRole::Holder))
        .await
        .unwrap();
    assert!(held.is_empty());

    // "What is pending for me", then "what I hold" after an accept.
    let pending = WorkOrderFilter {
        mine: Some(WorkOrderRole::Acceptor),
        states: BTreeSet::from([WorkOrderState::Offered]),
        ..WorkOrderFilter::default()
    };
    let (for_reviewer, _) = rig.reviewer().orders_page(pending.clone()).await.unwrap();
    assert_eq!(for_reviewer.len(), 3);
    committed(
        rig.reviewer()
            .order_input(input(&made[1], WorkOrderInput::accept()), key("accept"))
            .await
            .unwrap(),
    );
    let (for_reviewer, _) = rig.reviewer().orders_page(pending).await.unwrap();
    assert_eq!(for_reviewer.len(), 2);
    let (held, _) = rig
        .reviewer()
        .orders_page(mine(WorkOrderRole::Holder))
        .await
        .unwrap();
    assert_eq!(ids(&held), vec![made[1].order_id.clone()]);
    // Held orders are accepted ones: asking for held and offered is empty.
    let (none, _) = rig
        .reviewer()
        .orders_page(WorkOrderFilter {
            mine: Some(WorkOrderRole::Holder),
            states: BTreeSet::from([WorkOrderState::Offered]),
            ..WorkOrderFilter::default()
        })
        .await
        .unwrap();
    assert!(none.is_empty());

    // A filter that names another party selects nothing for a stranger.
    let (stranger, _) = rig
        .outsider()
        .orders_page(WorkOrderFilter {
            acceptor: Some(to("reviewer")),
            offerer: Some(to("liaison")),
            ..WorkOrderFilter::default()
        })
        .await
        .unwrap();
    assert!(stranger.is_empty());

    // Pages of two: the cursor continues after the last order, and the
    // last page hands out none.
    let page = |cursor: Option<String>| WorkOrderFilter {
        limit: Some(2),
        cursor,
        ..WorkOrderFilter::default()
    };
    let (first, cursor) = rig.liaison().orders_page(page(None)).await.unwrap();
    assert_eq!(ids(&first), newest_first[..2].to_vec());
    let cursor = cursor.unwrap();
    let (second, end) = rig
        .liaison()
        .orders_page(page(Some(cursor.clone())))
        .await
        .unwrap();
    assert_eq!(ids(&second), newest_first[2..].to_vec());
    assert!(end.is_none());
    // A cursor grants nothing: another actor's page with it is still its own.
    let (theirs, _) = rig
        .outsider()
        .orders_page(page(Some(cursor)))
        .await
        .unwrap();
    assert!(theirs.is_empty());

    // The limit is bounded and a cursor is one this read handed out.
    let too_many = rig
        .liaison()
        .orders_page(WorkOrderFilter {
            limit: Some(1001),
            ..WorkOrderFilter::default()
        })
        .await;
    assert!(matches!(
        graph_error(too_many),
        WorkGraphError::InvalidInput(_)
    ));
    let garbage = rig
        .liaison()
        .orders_page(page(Some("not-a-cursor".to_string())))
        .await;
    assert!(matches!(
        graph_error(garbage),
        WorkGraphError::InvalidInput(_)
    ));
    // A scope outside the namespace grant is refused.
    let elsewhere = rig
        .liaison()
        .orders_page(WorkOrderFilter {
            realm_id: Some("realm-b".to_string()),
            ..WorkOrderFilter::default()
        })
        .await;
    assert!(matches!(
        graph_error(elsewhere),
        WorkGraphError::InvalidInput(_)
    ));
}

#[tokio::test]
async fn orders_are_selected_by_item_through_the_service_and_the_store_alike() {
    let rig = Rig::new();
    let item = rig.held_item(&member("liaison"), "the report").await;
    let on_item = committed(
        rig.liaison()
            .offer_order(transfer("reviewer", &item), key("k-1"))
            .await
            .unwrap(),
    );
    committed(
        rig.liaison()
            .offer_order(assign("reviewer", "another task"), key("k-2"))
            .await
            .unwrap(),
    );

    let (page, _) = rig
        .reviewer()
        .orders_page(WorkOrderFilter {
            item_id: Some(item.id.clone()),
            ..WorkOrderFilter::default()
        })
        .await
        .unwrap();
    assert_eq!(page.len(), 1);
    assert_eq!(page[0].id, on_item.order_id);
    let mut query = WorkOrderQuery::new(REALM, namespace());
    query.item_id = Some(item.id.clone());
    let stored = rig.store.list_orders(query).await.unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(page, vec![as_read_by(&rig.reviewer(), &stored[0])]);
}

// ---------------------------------------------------------------------
// The lifecycle table
// ---------------------------------------------------------------------

#[test]
fn the_lifecycle_table_is_exactly_these_rows() {
    use WorkOrderBy::{Acceptor, NoParty, Offerer, OffererOrOperator};
    use WorkOrderInputKind as Input;
    use WorkOrderState as State;

    let rows: Vec<_> = WORK_ORDER_TRANSITIONS
        .iter()
        .map(|row| (row.input, row.from, row.by))
        .collect();
    assert_eq!(
        rows,
        vec![
            (Input::Accept, State::Offered, Acceptor),
            (Input::Decline, State::Offered, Acceptor),
            (Input::Withdraw, State::Offered, Offerer),
            (Input::Supersede, State::Offered, Offerer),
            (Input::Close, State::Accepted, Acceptor),
            (Input::Sever, State::Accepted, OffererOrOperator),
            (Input::Expire, State::Offered, NoParty),
            (Input::HandOver, State::Accepted, NoParty),
            (Input::Lapse, State::Accepted, NoParty),
        ]
    );
}

#[test]
fn the_lifecycle_admits_an_input_only_where_a_row_says_so() {
    let inputs = [
        WorkOrderInputKind::Offer,
        WorkOrderInputKind::Accept,
        WorkOrderInputKind::Decline,
        WorkOrderInputKind::Withdraw,
        WorkOrderInputKind::Supersede,
        WorkOrderInputKind::Close,
        WorkOrderInputKind::HandOver,
        WorkOrderInputKind::Expire,
        WorkOrderInputKind::Lapse,
        WorkOrderInputKind::Sever,
    ];
    let states = [
        WorkOrderState::Offered,
        WorkOrderState::Accepted,
        WorkOrderState::Declined,
        WorkOrderState::Withdrawn,
        WorkOrderState::Superseded,
        WorkOrderState::Expired,
        WorkOrderState::Closed,
        WorkOrderState::Lapsed,
        WorkOrderState::Severed,
    ];
    let offerer = party("ops");
    let acceptor = party("dev");
    let stranger = party("nobody");
    let now = Utc::now();
    let mut admitted = 0;

    for input in inputs {
        for state in states {
            let mut order = offered("order-1", "key-1", proposed(), 1);
            order.state = state;
            for (by, actor) in [
                (WorkOrderBy::Offerer, Some(&offerer)),
                (WorkOrderBy::Acceptor, Some(&acceptor)),
                (WorkOrderBy::NoParty, None),
            ] {
                let attempt = WorkOrderAttempt {
                    input,
                    actor,
                    operator: false,
                    expected_version: actor.map(|_| order.version),
                    now,
                };
                let verdict = order_lifecycle::decide(&order, &attempt);
                // The offerer is on the side of its own rows and of the
                // row that admits "the offerer, or a host principal".
                let side = |row_by: WorkOrderBy| {
                    row_by == by
                        || (row_by == WorkOrderBy::OffererOrOperator && by == WorkOrderBy::Offerer)
                };
                let expected = WORK_ORDER_TRANSITIONS
                    .iter()
                    .any(|row| row.input == input && row.from == state && side(row.by));
                match verdict {
                    Ok(WorkOrderVerdict::Admitted(transition)) => {
                        assert!(expected, "{input:?} in {state:?} by {by:?} was admitted");
                        assert_eq!(transition.to, input.resulting_state());
                        assert_eq!(
                            Some(transition.step),
                            input.step().or_else(|| state.ending_step())
                        );
                        admitted += 1;
                    }
                    other => assert!(!expected, "{input:?} in {state:?} by {by:?}: {other:?}"),
                }
            }
            // Whoever is no party of the order learns nothing of it,
            // whatever its state, for every input a party makes.
            let attempt = WorkOrderAttempt {
                input,
                actor: Some(&stranger),
                operator: false,
                expected_version: Some(order.version),
                now,
            };
            let party_input = WORK_ORDER_TRANSITIONS
                .iter()
                .any(|row| row.input == input && row.by != WorkOrderBy::NoParty);
            match order_lifecycle::decide(&order, &attempt) {
                Err(WorkOrderError::Refused(refused)) => {
                    assert!(party_input, "{input:?}");
                    assert_eq!(refused.code(), "order_not_found", "{input:?} in {state:?}");
                }
                Err(WorkOrderError::Graph(WorkGraphError::InvalidTransition(_))) => {
                    assert!(!party_input, "{input:?}");
                }
                other => panic!("{input:?} in {state:?} by a stranger: {other:?}"),
            }
            // An operator the host marked, no party of the order, is
            // admitted by the one row that names it, in that row's state,
            // and is a stranger to every other input.
            let as_host = WorkOrderAttempt {
                operator: true,
                ..attempt
            };
            let host_row = WORK_ORDER_TRANSITIONS.iter().any(|row| {
                row.input == input && row.from == state && row.by == WorkOrderBy::OffererOrOperator
            });
            let host_input = WORK_ORDER_TRANSITIONS
                .iter()
                .any(|row| row.input == input && row.by == WorkOrderBy::OffererOrOperator);
            match order_lifecycle::decide(&order, &as_host) {
                Ok(WorkOrderVerdict::Admitted(_)) => {
                    assert!(host_row, "{input:?} in {state:?} by a host principal");
                }
                Err(WorkOrderError::Refused(refused)) => {
                    assert!(!host_row, "{input:?} in {state:?}: {refused:?}");
                    let expected = if host_input {
                        "order_state_mismatch"
                    } else {
                        "order_not_found"
                    };
                    assert_eq!(refused.code(), expected, "{input:?} in {state:?}");
                }
                Err(WorkOrderError::Graph(WorkGraphError::InvalidTransition(_))) => {
                    assert!(!party_input, "{input:?}");
                }
                other => panic!("{input:?} in {state:?} by a host principal: {other:?}"),
            }
        }
    }
    assert_eq!(admitted, WORK_ORDER_TRANSITIONS.len());
}

#[test]
fn the_lifecycle_answers_the_party_before_the_version_and_the_version_before_the_state() {
    let offerer = party("ops");
    let acceptor = party("dev");
    let mut order = offered("order-1", "key-1", proposed(), 1);
    order.state = WorkOrderState::Declined;
    order.version = 2;
    let attempt = |actor, expected_version| WorkOrderAttempt {
        input: WorkOrderInputKind::Accept,
        actor: Some(actor),
        operator: false,
        expected_version: Some(expected_version),
        now: Utc::now(),
    };
    let code =
        |attempt: WorkOrderAttempt<'_>| refusal(order_lifecycle::decide(&order, &attempt)).code();

    // The wrong side, at a stale version, of a decided order: the side.
    assert_eq!(code(attempt(&offerer, 1)), "not_intended_acceptor");
    // The right side at a stale version of a decided order: the version.
    assert_eq!(code(attempt(&acceptor, 1)), "stale_order_version");
    // The right side at the current version: the state.
    assert_eq!(code(attempt(&acceptor, 2)), "order_state_mismatch");
    // A party's input with no actor at all.
    let unbound = WorkOrderAttempt {
        input: WorkOrderInputKind::Accept,
        actor: None,
        operator: false,
        expected_version: Some(2),
        now: Utc::now(),
    };
    assert_eq!(code(unbound), "actor_required");
}

#[test]
fn an_expired_offer_is_observed_by_whichever_party_s_input_finds_it() {
    let offerer = party("ops");
    let acceptor = party("dev");
    let now = Utc::now();
    let mut order = offered("order-1", "key-1", proposed(), 1);
    order.terms.offer_expires_at = Some(now);
    let attempt = |input, actor| WorkOrderAttempt {
        input,
        actor: Some(actor),
        operator: false,
        expected_version: Some(1),
        now,
    };

    // At the instant itself the offer has run out.
    assert_eq!(
        order_lifecycle::decide(&order, &attempt(WorkOrderInputKind::Accept, &acceptor)).unwrap(),
        WorkOrderVerdict::OfferExpired { expired_at: now }
    );
    // A decline and a withdrawal observe it too, and the other party on
    // the wrong side is told its side before anything of the offer's time.
    for (input, actor, other) in [
        (WorkOrderInputKind::Decline, &acceptor, &offerer),
        (WorkOrderInputKind::Withdraw, &offerer, &acceptor),
    ] {
        assert_eq!(
            order_lifecycle::decide(&order, &attempt(input, actor)).unwrap(),
            WorkOrderVerdict::OfferExpired { expired_at: now }
        );
        assert!(order_lifecycle::decide(&order, &attempt(input, other)).is_err());
    }
    // One instant earlier each of the three is admitted.
    order.terms.offer_expires_at = Some(now + Duration::milliseconds(1));
    for (input, actor) in [
        (WorkOrderInputKind::Accept, &acceptor),
        (WorkOrderInputKind::Decline, &acceptor),
        (WorkOrderInputKind::Withdraw, &offerer),
    ] {
        assert!(matches!(
            order_lifecycle::decide(&order, &attempt(input, actor)).unwrap(),
            WorkOrderVerdict::Admitted(_)
        ));
    }
}

// ---------------------------------------------------------------------
// What stands on the host is held across the commit
// ---------------------------------------------------------------------

/// A host that answers as the rig's host does and holds nothing.
struct AnswersOnly(Arc<CountingFacts>);

#[async_trait]
impl WorkOrderHostFacts for AnswersOnly {
    async fn member_seat(&self, key: &WorkOwnerKey) -> crate::WorkMemberSeatFact {
        self.0.member_seat(key).await
    }

    async fn offer_apply(&self, key: &WorkOwnerKey) -> WorkOfferApplyFact {
        self.0.offer_apply(key).await
    }

    async fn exchange_generation(
        &self,
        exchange: &WorkExchangeId,
        usage: crate::WorkExchangeUse<'_>,
    ) -> crate::WorkExchangeAnswer {
        self.0.exchange_generation(exchange, usage).await
    }

    async fn seat_end(&self, key: &WorkOwnerKey, seat: WorkMemberSeat) -> WorkSeatEndFact {
        self.0.seat_end(key, seat).await
    }

    // By name: this host holds no answer across a commit.
    fn commit_while_current(
        &self,
        _answers: &[WorkOrderHostAnswer],
        _commit: &mut dyn FnMut(),
    ) -> crate::WorkOrderHoldAnswer {
        crate::WorkOrderHoldAnswer::NotCurrent
    }
}

fn member_answer(
    name: &str,
    seat: Option<WorkMemberSeat>,
    apply: WorkOfferApplyFact,
) -> WorkOrderHostAnswer {
    WorkOrderHostAnswer::Member {
        key: member(name),
        seat,
        apply,
    }
}

fn seat_ended_answer(name: &str, seat: WorkMemberSeat) -> WorkOrderHostAnswer {
    WorkOrderHostAnswer::SeatEnded {
        key: member(name),
        seat,
    }
}

fn seat_answer(name: &str, seat: Option<WorkMemberSeat>) -> WorkOrderHostAnswer {
    WorkOrderHostAnswer::Seat {
        key: member(name),
        seat,
    }
}

/// The held answer about the rows' exchange, asked for `local` (the party
/// of this graph that uses it; none at the other side's own offer). Both
/// uses are of a receiving half: the party of this graph is the acceptor,
/// and the half carries the rows' one reference to the other side's order.
fn exchange_answer(generation: Option<u64>, local: Option<&WorkActor>) -> WorkOrderHostAnswer {
    WorkOrderHostAnswer::Exchange {
        exchange: exchange(),
        generation,
        local: local.map(|actor| actor.party().clone()),
        local_side: crate::WorkExchangeLocalSide::Acceptor,
        counterpart: other_side(),
        counterpart_order: Some(crate::WorkCounterpartOrderRef::new("their-order-1").unwrap()),
        sending: None,
    }
}

fn applied(generation: u64) -> WorkOfferApplyFact {
    WorkOfferApplyFact::AppliedInThisLoad(seat(generation))
}

#[tokio::test]
async fn an_offer_is_committed_inside_one_hold_of_the_offerers_and_the_acceptors_answers() {
    let rig = Rig::new();
    let holds = rig.facts.holds();

    committed(
        rig.liaison()
            .offer_order(assign("reviewer", "a task"), key("k-1"))
            .await
            .unwrap(),
    );

    // One hold, both answers: the offerer's seat and the acceptor's seat
    // and apply, as each was answered.
    assert_eq!(rig.facts.holds(), holds + 1);
    assert_eq!(
        rig.facts.last_held(),
        vec![
            seat_answer("liaison", Some(seat(3))),
            member_answer("reviewer", Some(seat(1)), applied(1)),
        ]
    );

    // The offerer is placed again after it was asked and before the
    // commit: the answer that admitted it no longer stands, and nothing is
    // written.
    let written = rig.written().await;
    rig.facts
        .before_hold(|facts| facts.seat(&member("liaison"), Some(seat(4))));
    let refused = refusal(
        rig.liaison()
            .offer_order(assign("reviewer", "another task"), key("k-2"))
            .await,
    );
    assert_eq!(refused, WorkOrderRefusal::AuthorityNotLive);
    assert_eq!(rig.written().await, written);
    rig.facts.seat(&member("liaison"), Some(seat(3)));

    // A host principal stands on no answer of its own: its offer to a
    // member holds the acceptor's answers alone, and its offer to another
    // owner that is no member is held on nothing.
    let ops = rig.bound(ops_actor());
    committed(
        ops.offer_order(assign("reviewer", "from ops"), key("ops-1"))
            .await
            .unwrap(),
    );
    assert_eq!(
        rig.facts.last_held(),
        vec![member_answer("reviewer", Some(seat(1)), applied(1))]
    );
    let holds = rig.facts.holds();
    let asks = rig.facts.asks();
    let user = WorkOwnerKey::principal("user-17").unwrap();
    let to_user = committed(
        ops.offer_order(
            OfferWorkOrderRequest::assign(
                WorkOrderDesignation::local(user.clone()),
                ProposedWorkItem::new("sign the form"),
            ),
            key("ops-2"),
        )
        .await
        .unwrap(),
    );
    assert_eq!(rig.facts.holds(), holds);

    // Nor does that owner's accept, or its closure, stand on one. And
    // nothing was asked about that owner at the offer: the fold reads no
    // answer for an owner that is no mob member.
    assert_eq!(rig.facts.asks(), asks);
    let user = rig.bound(WorkActor::host_principal(user).unwrap());
    let accepted = committed(
        user.order_input(input(&to_user, WorkOrderInput::accept()), key("user-1"))
            .await
            .unwrap(),
    );
    committed(
        user.order_input(
            input(
                &accepted,
                WorkOrderInput::close(WorkOrderCloseOutcome::Cancelled, Vec::new()),
            ),
            key("user-2"),
        )
        .await
        .unwrap(),
    );
    assert_eq!(rig.facts.holds(), holds);
    assert_eq!(rig.facts.asks(), asks);
}

#[tokio::test]
async fn an_accept_stands_on_the_acceptors_own_seat_held_and_asks_no_apply() {
    let rig = Rig::new();
    let item = rig.held_item(&member("liaison"), "the report").await;
    let offered = committed(
        rig.liaison()
            .offer_order(transfer("reviewer", &item), key("k-1"))
            .await
            .unwrap(),
    );
    let written = rig.written().await;
    let accept = || input(&offered, WorkOrderInput::accept());
    let reviewer = member("reviewer");

    // The seat the order pinned has ended since the offer: the member was
    // placed again, or is gone. The acting party no longer stands.
    for (what, seat_now) in [
        ("the member was placed again", Some(seat(2))),
        ("the member is gone", None),
    ] {
        rig.facts.seat(&reviewer, seat_now);
        let asked = rig.facts.asked_about(&reviewer);
        let holds = rig.facts.holds();

        let refused = refusal(rig.reviewer().order_input(accept(), key("k-2")).await);

        assert_eq!(refused, WorkOrderRefusal::AuthorityNotLive, "{what}");
        // The seat was asked, once; the apply was not.
        let after = rig.facts.asked_about(&reviewer);
        assert_eq!((after.0 - asked.0, after.1 - asked.1), (1, 0), "{what}");
        // Refused before any commit was tried, and nothing written.
        assert_eq!(rig.facts.holds(), holds, "{what}");
        assert_eq!(rig.written().await, written, "{what}");
        assert_eq!(rig.item(&item.id).await, item, "{what}");
    }
    rig.facts.seat(&reviewer, Some(seat(1)));

    // The member is placed again between the host's answer and the commit:
    // the answer admitted, the hold does not, and nothing is written.
    rig.facts
        .before_hold(|facts| facts.seat(&member("reviewer"), Some(seat(2))));
    let refused = refusal(rig.reviewer().order_input(accept(), key("k-2")).await);
    assert_eq!(refused, WorkOrderRefusal::AuthorityNotLive);
    assert_eq!(rig.written().await, written);
    assert_eq!(rig.item(&item.id).await, item);
    rig.facts.seat(&reviewer, Some(seat(1)));

    // A host that answers and holds nothing admits no accept of a member,
    // though its answer admits; and without host answers nothing stands
    // behind a member.
    let answers_only: Arc<dyn WorkOrderHostFacts> = Arc::new(AnswersOnly(rig.facts.clone()));
    let unheld = rig
        .unbound()
        .with_order_host_facts(answers_only)
        .bound_to(reviewer_actor());
    assert_eq!(
        refusal(unheld.order_input(accept(), key("k-2")).await),
        WorkOrderRefusal::AuthorityNotLive
    );
    let no_host = rig.unbound().bound_to(reviewer_actor());
    assert_eq!(
        refusal(no_host.order_input(accept(), key("k-2")).await),
        WorkOrderRefusal::AuthorityNotLive
    );
    assert_eq!(rig.written().await, written);

    // The apply is the rule of a NEW offer, checked and held at the offer.
    // It is not asked again at the accept: an apply withdrawn since, one
    // that reached another seat, and the "not applied" of a host that was
    // started again all leave the standing offer the acceptor's to take.
    // The refused key was never recorded: this is a first commit, held on
    // the acceptor's own seat.
    for apply_now in [WorkOfferApplyFact::NotApplied, applied(2)] {
        rig.facts.apply(&reviewer, apply_now);
        let again = rig.held_item(&member("liaison"), "another report").await;
        let offered_before = committed({
            rig.facts.apply(&reviewer, applied(1));
            rig.liaison()
                .offer_order(
                    transfer("reviewer", &again),
                    key(&format!("k-o-{apply_now:?}")),
                )
                .await
                .unwrap()
        });
        rig.facts.apply(&reviewer, apply_now);
        let asked = rig.facts.asked_about(&reviewer);
        committed(
            rig.reviewer()
                .order_input(
                    input(&offered_before, WorkOrderInput::accept()),
                    key(&format!("k-a-{apply_now:?}")),
                )
                .await
                .unwrap(),
        );
        let after = rig.facts.asked_about(&reviewer);
        assert_eq!((after.0 - asked.0, after.1 - asked.1), (1, 0));
        assert_eq!(
            rig.facts.last_held(),
            vec![seat_answer("reviewer", Some(seat(1)))]
        );
        assert_eq!(
            rig.item(&again.id).await.claim.unwrap().owner.key,
            member("reviewer")
        );
    }
    committed(
        rig.reviewer()
            .order_input(accept(), key("k-2"))
            .await
            .unwrap(),
    );
    assert_eq!(
        rig.item(&item.id).await.claim.unwrap().owner.key,
        member("reviewer")
    );
}

#[tokio::test]
async fn an_accept_of_an_exchanges_offer_also_stands_on_its_declaration() {
    let rig = Rig::new();
    rig.facts.declare_exchange(&exchange(), Some(4));
    let counterpart = rig.bound(WorkActor::counterpart(exchange(), 4, other_side()));
    let offered = committed(
        counterpart
            .offer_order(
                assign("reviewer", "a study").with_counterpart_order(
                    crate::WorkCounterpartOrderRef::new("their-order-1").unwrap(),
                ),
                key("k-1"),
            )
            .await
            .unwrap(),
    );
    // The offer held the other side's declaration with the member's
    // answers, in one hold.
    assert_eq!(
        rig.facts.last_held(),
        vec![
            exchange_answer(Some(4), None),
            member_answer("reviewer", Some(seat(1)), applied(1)),
        ]
    );
    let written = rig.written().await;
    let accept = || input(&offered, WorkOrderInput::accept());

    // The declaration was withdrawn, or declared again, since the offer:
    // the pair no longer stands as the order pinned it.
    for generation in [None, Some(5)] {
        rig.facts.declare_exchange(&exchange(), generation);
        let refused = refusal(rig.reviewer().order_input(accept(), key("k-2")).await);
        assert_eq!(
            refused,
            WorkOrderRefusal::AuthorityNotLive,
            "{generation:?}"
        );
        assert_eq!(rig.written().await, written);
    }
    rig.facts.declare_exchange(&exchange(), Some(4));
    // The apply is the rule of the offer, which this order passed: it is
    // not asked again at the accept, whatever it says now.
    rig.facts
        .apply(&member("reviewer"), WorkOfferApplyFact::NotDeclared);
    // The declaration changes between the answers and the commit.
    rig.facts
        .before_hold(|facts| facts.declare_exchange(&exchange(), Some(5)));
    let refused = refusal(rig.reviewer().order_input(accept(), key("k-2")).await);
    assert_eq!(refused, WorkOrderRefusal::AuthorityNotLive);
    assert_eq!(rig.written().await, written);
    assert!(rig.items().await.is_empty());

    rig.facts.declare_exchange(&exchange(), Some(4));
    committed(
        rig.reviewer()
            .order_input(accept(), key("k-2"))
            .await
            .unwrap(),
    );
    assert_eq!(
        rig.facts.last_held(),
        vec![
            seat_answer("reviewer", Some(seat(1))),
            // The exchange as the accepting member uses it.
            exchange_answer(Some(4), Some(&reviewer_actor())),
        ]
    );
}

#[tokio::test]
async fn a_closure_stands_on_the_holders_seat_as_it_is_then_and_holds_it() {
    let rig = Rig::new();
    let (accepted, item) = accepted_assign(&rig).await;
    let close = || {
        input(
            &accepted,
            WorkOrderInput::close(WorkOrderCloseOutcome::Cancelled, Vec::new()),
        )
    };
    let written = rig.written().await;
    let reviewer = member("reviewer");

    // The holder was placed again: the actor of the seat the order pinned
    // closes nothing.
    rig.facts.seat(&reviewer, Some(seat(2)));
    let holds = rig.facts.holds();
    let refused = refusal(rig.reviewer().order_input(close(), key("k-3")).await);
    assert_eq!(refused, WorkOrderRefusal::AuthorityNotLive);
    assert_eq!(rig.facts.holds(), holds);
    assert_eq!(rig.written().await, written);
    assert_eq!(rig.item(&item.id).await, item);
    rig.facts.seat(&reviewer, Some(seat(1)));

    // The holder is placed again between the host's answer and the commit.
    rig.facts
        .before_hold(|facts| facts.seat(&member("reviewer"), Some(seat(2))));
    let refused = refusal(rig.reviewer().order_input(close(), key("k-3")).await);
    assert_eq!(refused, WorkOrderRefusal::AuthorityNotLive);
    assert_eq!(rig.written().await, written);
    assert_eq!(rig.item(&item.id).await, item);
    rig.facts.seat(&reviewer, Some(seat(1)));

    // A closure asks the seat and no apply: a holder whose apply was
    // withdrawn still closes what it holds.
    rig.facts.apply(&reviewer, WorkOfferApplyFact::NotApplied);
    let asked = rig.facts.asked_about(&reviewer);
    committed(
        rig.reviewer()
            .order_input(close(), key("k-3"))
            .await
            .unwrap(),
    );
    let after = rig.facts.asked_about(&reviewer);
    assert_eq!((after.0 - asked.0, after.1 - asked.1), (1, 0));
    assert_eq!(
        rig.facts.last_held(),
        vec![seat_answer("reviewer", Some(seat(1)))]
    );
    assert_eq!(rig.item(&item.id).await.status, WorkStatus::Cancelled);
}

#[tokio::test]
async fn a_decline_and_a_withdrawal_ask_the_host_nothing_and_are_held_on_nothing() {
    let rig = Rig::new();
    let first = committed(
        rig.liaison()
            .offer_order(assign("reviewer", "a task"), key("k-1"))
            .await
            .unwrap(),
    );
    let second = committed(
        rig.liaison()
            .offer_order(assign("reviewer", "another task"), key("k-2"))
            .await
            .unwrap(),
    );
    // Both parties were placed again since the offers: an input that only
    // releases an offer needs no standing.
    rig.facts.seat(&member("reviewer"), Some(seat(2)));
    rig.facts.seat(&member("liaison"), Some(seat(4)));
    let asks = rig.facts.asks();
    let holds = rig.facts.holds();

    committed(
        rig.reviewer()
            .order_input(
                input(
                    &first,
                    WorkOrderInput::decline(WorkOrderReason::new(WorkOrderReasonCode::Unspecified)),
                ),
                key("k-3"),
            )
            .await
            .unwrap(),
    );
    committed(
        rig.liaison()
            .order_input(input(&second, WorkOrderInput::withdraw()), key("k-4"))
            .await
            .unwrap(),
    );

    assert_eq!(rig.facts.asks(), asks);
    assert_eq!(rig.facts.holds(), holds);
}

// ---------------------------------------------------------------------
// A commit carries what it read as its condition
// ---------------------------------------------------------------------

#[tokio::test]
async fn a_lapse_is_recorded_only_against_the_item_as_it_was_read() {
    let rig = Rig::new();
    let (accepted, item) = accepted_assign(&rig).await;
    // The holder lets the item go, and takes it back before the lapse that
    // was seen is committed.
    let released = rig
        .unbound()
        .release(ReleaseWorkItemRequest {
            id: item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: item.revision,
        })
        .await
        .unwrap();
    let reclaimed = rig
        .unbound()
        .claim(ClaimWorkItemRequest {
            id: item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: released.revision,
            owner: WorkOwner::new(member("reviewer")),
            lease_seconds: None,
            lease_expires_at: None,
        })
        .await
        .unwrap();
    let order = rig.stored(&accepted.order_id).await;
    let written = rig.written().await;

    // The lapse as the holder's close would record it, from the item as it
    // was read while it was let go.
    let outcome = rig
        .reviewer()
        .record_lapse(
            &order,
            &released,
            WorkOrderLapseCause::HolderClaimEnded,
            &WorkOrderScope::new(REALM, namespace()),
            Utc::now(),
        )
        .await
        .unwrap();

    // The item was written in between: nothing ended.
    assert_eq!(
        outcome,
        WorkOrderStepOutcome::ItemMoved {
            item_id: item.id.clone(),
            expected: released.revision,
            current: Some(reclaimed.revision),
        }
    );
    assert_eq!(rig.written().await, written);
    assert_eq!(rig.stored(&accepted.order_id).await, order);
    // A fresh attempt pins the new revision and records the lapse.
    // Even the same holder cannot close its new claim via the old order.
    let refused = refusal(
        rig.reviewer()
            .order_input(
                input(
                    &accepted,
                    WorkOrderInput::close(WorkOrderCloseOutcome::Cancelled, Vec::new()),
                ),
                key("k-3"),
            )
            .await,
    );
    assert_eq!(
        refused,
        WorkOrderRefusal::OrderStateMismatch {
            order_id: accepted.order_id.clone(),
            state: WorkOrderState::Lapsed,
            version: accepted.order_version + 1,
            holder: None,
        }
    );
    assert_eq!(rig.item(&reclaimed.id).await, reclaimed);
}

#[tokio::test]
async fn a_parent_written_between_its_read_and_the_commit_admits_no_child() {
    let rig = Rig::new();
    let parent = rig.held_item(&member("liaison"), "the release").await;
    let child = |parent: &WorkItem| {
        assign("reviewer", "review the notes").with_parent(WorkOrderParent::new(parent.id.clone()))
    };

    // At the offer. The offerer's hold on the parent is read before the
    // host is asked about the acceptor; the offerer lets the parent go
    // right after that question.
    let service = rig.unbound();
    let held = parent.clone();
    rig.facts.after_apply_answered(Box::pin(async move {
        service
            .release(ReleaseWorkItemRequest {
                id: held.id,
                realm_id: None,
                namespace: None,
                expected_revision: held.revision,
            })
            .await
            .unwrap();
    }));
    let refused = refusal(rig.liaison().offer_order(child(&parent), key("k-1")).await);
    assert_eq!(
        refused,
        WorkOrderRefusal::ItemRevisionMoved {
            item_id: parent.id.clone(),
            pinned: parent.revision,
            current: parent.revision + 1,
        }
    );
    assert_eq!(rig.written().await, NOTHING);

    // The liaison takes the parent again and offers the child.
    let parent = rig
        .unbound()
        .claim(ClaimWorkItemRequest {
            id: parent.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: parent.revision + 1,
            owner: WorkOwner::new(member("liaison")),
            lease_seconds: None,
            lease_expires_at: None,
        })
        .await
        .unwrap();
    let offered = committed(
        rig.liaison()
            .offer_order(child(&parent), key("k-1"))
            .await
            .unwrap(),
    );
    let written = rig.written().await;

    // At the accept. The parent is read with the rest of what the store
    // can say, before the host is asked; it is written right after the
    // host's last answer.
    let service = rig.unbound();
    let held = parent.clone();
    rig.facts.after_seat_answered(Box::pin(async move {
        service
            .update(UpdateWorkItemRequest {
                id: held.id,
                realm_id: None,
                namespace: None,
                expected_revision: held.revision,
                title: Some("the release, renamed".to_string()),
                description: None,
                priority: None,
                completion_policy: None,
                labels: None,
                due_at: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
            })
            .await
            .unwrap();
    }));
    let refused = refusal(
        rig.reviewer()
            .order_input(input(&offered, WorkOrderInput::accept()), key("k-2"))
            .await,
    );
    assert_eq!(
        refused,
        WorkOrderRefusal::ItemRevisionMoved {
            item_id: parent.id.clone(),
            pinned: parent.revision,
            current: parent.revision + 1,
        }
    );
    // Nothing was written: no child item, no edge, the order still offered.
    assert_eq!(rig.written().await, written);
    assert_eq!(rig.items().await.len(), 1);
    assert!(
        rig.store
            .list_edges(REALM, &namespace())
            .await
            .unwrap()
            .is_empty()
    );

    // Read again, the parent as it now is admits the child.
    committed(
        rig.reviewer()
            .order_input(input(&offered, WorkOrderInput::accept()), key("k-2"))
            .await
            .unwrap(),
    );
    assert_eq!(rig.items().await.len(), 2);
}

#[tokio::test]
async fn accepting_a_transfer_stops_the_items_attention_in_the_same_commit() {
    let rig = Rig::new();
    let session_id =
        meerkat_core::SessionId::parse("019e63c2-0000-7000-8000-000000000065").unwrap();
    let goal = rig
        .unbound()
        .create_goal(crate::types::GoalCreateRequest {
            realm_id: None,
            namespace: None,
            title: "the report".to_string(),
            description: None,
            target: crate::types::GoalAttentionTarget::Session { session_id },
            mode: crate::types::WorkAttentionMode::Pursue,
            completion_policy: crate::types::WorkCompletionPolicy::SelfAttest,
            failed_child_join_policy: Default::default(),
            cancelled_child_join_policy: Default::default(),
            priority: Default::default(),
            labels: Default::default(),
            due_at: None,
            not_before: None,
            snoozed_until: None,
            external_refs: Vec::new(),
            evidence_refs: Vec::new(),
            status: None,
            delegated_authority: crate::types::AttentionDelegatedAuthority::AddEvidence,
            projection_policy: crate::types::AttentionProjectionPolicy::default(),
        })
        .await
        .unwrap();
    assert_eq!(
        goal.attention.status,
        crate::types::WorkAttentionStatus::Active
    );
    let held = rig
        .unbound()
        .claim(ClaimWorkItemRequest {
            id: goal.item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: goal.item.revision,
            owner: WorkOwner::new(member("liaison")),
            lease_seconds: None,
            lease_expires_at: None,
        })
        .await
        .unwrap();
    let offered = committed(
        rig.liaison()
            .offer_order(transfer("reviewer", &held), key("k-1"))
            .await
            .unwrap(),
    );
    let binding = |rig: &Rig| {
        let store = rig.store.clone();
        let binding_id = goal.attention.binding_id.clone();
        async move {
            store
                .get_attention(REALM, &namespace(), &binding_id)
                .await
                .unwrap()
                .unwrap()
        }
    };
    // The offer leaves the former holder's attention as it is.
    assert_eq!(
        binding(&rig).await.status,
        crate::types::WorkAttentionStatus::Active
    );

    committed(
        rig.reviewer()
            .order_input(input(&offered, WorkOrderInput::accept()), key("k-2"))
            .await
            .unwrap(),
    );

    // The acceptor holds the item, and the binding that drove its former
    // holder's target no longer runs.
    assert_eq!(
        rig.item(&held.id).await.claim.unwrap().owner.key,
        member("reviewer")
    );
    assert_eq!(
        binding(&rig).await.status,
        crate::types::WorkAttentionStatus::Stopped
    );
    let item_ledger = rig.item_ledger_kinds().await;
    assert_eq!(
        item_ledger[item_ledger.len() - 2..],
        [
            WorkGraphEventKind::Claimed,
            WorkGraphEventKind::AttentionUpdated
        ]
    );
}

// ---------------------------------------------------------------------
// No accepted order is stranded
// ---------------------------------------------------------------------

#[tokio::test]
async fn the_offerer_severs_an_accepted_order_whose_holders_seat_has_ended() {
    let rig = Rig::new();
    let (accepted, item) = accepted_assign(&rig).await;
    let sever = || input(&accepted, WorkOrderInput::sever());
    let written = rig.written().await;
    let reviewer = member("reviewer");
    let live_holder = WorkOrderRefusal::OrderStateMismatch {
        order_id: accepted.order_id.clone(),
        state: WorkOrderState::Accepted,
        version: 2,
        holder: Some(reviewer_actor().party().clone()),
    };

    // Never against a live holder: it sits in its seat and holds the item.
    let holds = rig.facts.holds();
    assert_eq!(
        refusal(rig.liaison().order_input(sever(), key("k-3")).await),
        live_holder
    );
    assert_eq!(rig.facts.holds(), holds);
    // Only the offerer or a principal of the host ends it: the holder is
    // told so, and a stranger learns nothing of the order.
    assert_eq!(
        refusal(rig.reviewer().order_input(sever(), key("k-3")).await),
        WorkOrderRefusal::NotOfferer
    );
    assert_eq!(
        refusal(rig.outsider().order_input(sever(), key("k-3")).await).code(),
        "order_not_found"
    );
    // The holder was placed again, and the host's record says that the
    // seat the order pinned has ended.
    rig.facts.seat(&reviewer, Some(seat(2)));
    rig.facts.end_seat(&reviewer, seat(1));
    // The host loses that record between its answer and the commit: the
    // answer that admitted the sever is not held.
    rig.facts
        .before_hold(|facts| facts.forget_seat_end(&member("reviewer"), seat(1)));
    assert_eq!(
        refusal(rig.liaison().order_input(sever(), key("k-3")).await),
        WorkOrderRefusal::AuthorityNotLive
    );
    assert_eq!(rig.written().await, written);
    assert_eq!(rig.item(&item.id).await, item);
    rig.facts.end_seat(&reviewer, seat(1));
    // The asker stands on an answer of its own: an offerer that was placed
    // again severs nothing from the seat it no longer sits in.
    rig.facts.seat(&member("liaison"), Some(seat(4)));
    assert_eq!(
        refusal(rig.liaison().order_input(sever(), key("k-3")).await),
        WorkOrderRefusal::AuthorityNotLive
    );
    assert_eq!(rig.written().await, written);
    rig.facts.seat(&member("liaison"), Some(seat(3)));

    // The member of the new seat is no party and can close nothing, and
    // the actor of the ended seat no longer stands.
    let placed_again = rig.bound(WorkActor::mob_member(reviewer.clone(), seat(2)).unwrap());
    let close = WorkOrderInput::close(WorkOrderCloseOutcome::Cancelled, Vec::new());
    assert_eq!(
        refusal(
            placed_again
                .order_input(input(&accepted, close.clone()), key("k-0"))
                .await
        )
        .code(),
        "order_not_found"
    );
    assert_eq!(
        refusal(
            rig.reviewer()
                .order_input(input(&accepted, close), key("k-0"))
                .await
        ),
        WorkOrderRefusal::AuthorityNotLive
    );

    let asked = rig.facts.asked_about(&reviewer);
    let end_asked = rig.facts.seat_end_asks(&reviewer);
    let reason = WorkOrderReason::new(WorkOrderReasonCode::Unspecified).with_note("reviewer reset");
    let request = input(&accepted, WorkOrderInput::sever_because(reason.clone()));
    let severed = committed(
        rig.liaison()
            .order_input(request.clone(), key("k-3"))
            .await
            .unwrap(),
    );

    // The host was asked whether the pinned seat has ended, once, and for
    // nothing else about the holder. That answer was held across the
    // commit, with the asker's own seat.
    assert_eq!(rig.facts.seat_end_asks(&reviewer), end_asked + 1);
    assert_eq!(rig.facts.asked_about(&reviewer), asked);
    assert_eq!(
        rig.facts.last_held(),
        vec![
            seat_answer("liaison", Some(seat(3))),
            seat_ended_answer("reviewer", seat(1)),
        ]
    );

    // The item's claim was released through the item's own lifecycle.
    let freed = rig.item(&item.id).await;
    assert_eq!(freed.status, WorkStatus::Open);
    assert!(freed.claim.is_none());
    let item_ledger = rig
        .store
        .list_events(WorkGraphEventFilter::default())
        .await
        .unwrap();
    let last = item_ledger.last().unwrap();
    assert_eq!(last.kind, WorkGraphEventKind::Released);
    assert_eq!(
        last.payload["order_severed"]["order_id"],
        accepted.order_id.as_str()
    );

    // The receipt and the record: a sever, named.
    assert_eq!(severed.step, WorkOrderStep::Closure);
    assert_eq!(severed.input, WorkOrderInputKind::Sever);
    assert_eq!(severed.state, WorkOrderState::Severed);
    assert_eq!(severed.order_version, 3);
    assert_eq!(
        severed.item,
        Some(WorkOrderItemChange {
            item_id: item.id.clone(),
            revision_before: Some(item.revision),
            revision_after: freed.revision,
        })
    );
    let order = rig.stored(&accepted.order_id).await;
    assert_eq!(order.state, WorkOrderState::Severed);
    assert!(order.holder().is_none() && order.terminal_at.is_some());
    assert!(order.closure.is_none());
    let decision = order.decision(WorkOrderStep::Closure).unwrap();
    assert_eq!(decision.input, WorkOrderInputKind::Sever);
    assert_eq!(
        decision.sever_cause,
        Some(crate::WorkOrderSeverCause::PartySeatEnded)
    );
    assert!(decision.lapse_cause.is_none());
    assert_eq!(decision.reason, Some(reason));
    assert_eq!(
        &decision.actor.as_ref().unwrap().party,
        liaison_actor().party()
    );
    assert_eq!(decision.identity.as_ref().unwrap().key, key("k-3"));
    assert_eq!(order.receipt(WorkOrderStep::Closure), Some(severed.clone()));
    assert_eq!(
        rig.ledger_kinds().await.last(),
        Some(&WorkOrderEventKind::Severed)
    );

    // Nothing is replayed: the same key and request again is answered
    // from the first receipt, asks the host nothing, and releases nothing
    // a second time.
    let written = rig.written().await;
    let asks = rig.facts.asks();
    assert_eq!(
        rig.liaison()
            .order_input(request, key("k-3"))
            .await
            .unwrap(),
        WorkOrderOutcome::Replayed { receipt: severed }
    );
    assert_eq!(rig.written().await, written);
    assert_eq!(rig.facts.asks(), asks);
    assert_eq!(rig.item(&item.id).await, freed);
    // A severed order takes no further input.
    let again = refusal(
        rig.liaison()
            .order_input(
                WorkOrderInputRequest::new(order.id.clone(), 3, WorkOrderInput::sever()),
                key("k-4"),
            )
            .await,
    );
    assert_eq!(again.code(), "order_state_mismatch");
}

#[tokio::test]
async fn an_operator_the_host_marked_reads_one_order_by_id_severs_it_and_does_nothing_else() {
    let rig = Rig::new();
    let (accepted, item) = accepted_assign(&rig).await;
    let ops = rig.bound(ops_actor()).as_order_operator();
    assert!(ops.is_order_operator());
    let written = rig.written().await;

    // It is no party. The mark gives it the read of ONE order by its id,
    // the order as a party reads it, with the key and digest of no input
    // (it made none), and nothing else: it lists no order, reads no order
    // that does not exist, and makes no party's input.
    let read = ops.get_order(&accepted.order_id).await.unwrap();
    assert_eq!(read.id, accepted.order_id);
    assert_eq!(read.state, WorkOrderState::Accepted);
    assert_eq!(read.version, accepted.order_version);
    assert_eq!(&read.offerer, liaison_actor().party());
    assert_eq!(&read.acceptor, reviewer_actor().party());
    assert!(!read.decisions.is_empty());
    assert!(
        read.decisions
            .iter()
            .all(|decision| decision.identity.is_none())
    );
    let (listed, cursor) = ops.orders_page(WorkOrderFilter::default()).await.unwrap();
    assert!(listed.is_empty() && cursor.is_none());
    assert_eq!(
        refusal(ops.get_order(&WorkOrderId::generated()).await).code(),
        "order_not_found"
    );
    for other in [
        WorkOrderInput::accept(),
        WorkOrderInput::withdraw(),
        WorkOrderInput::close(WorkOrderCloseOutcome::Cancelled, Vec::new()),
    ] {
        let refused = refusal(ops.order_input(input(&accepted, other), key("ops-0")).await);
        assert_eq!(refused.code(), "order_not_found");
    }
    // Against a live holder it ends nothing.
    let refused = refusal(
        ops.order_input(input(&accepted, WorkOrderInput::sever()), key("ops-1"))
            .await,
    );
    assert_eq!(refused.code(), "order_state_mismatch");
    assert_eq!(rig.written().await, written);

    // The member was retired: no seat stands for the holder, and the
    // host's record says that the seat the order pinned has ended.
    rig.facts.seat(&member("reviewer"), None);
    rig.facts.end_seat(&member("reviewer"), seat(1));
    // The sever names the version the operator read. Another version is
    // refused as stale, and nothing is written.
    let sever_at =
        |version| WorkOrderInputRequest::new(read.id.clone(), version, WorkOrderInput::sever());
    let stale = refusal(
        ops.order_input(sever_at(read.version - 1), key("ops-stale"))
            .await,
    );
    assert_eq!(stale.code(), "stale_order_version");
    assert_eq!(rig.written().await, written);
    let severed = committed(
        ops.order_input(sever_at(read.version), key("ops-1"))
            .await
            .unwrap(),
    );
    assert_eq!(severed.input, WorkOrderInputKind::Sever);
    // An operator stands on no answer of its own: the ended seat alone.
    assert_eq!(
        rig.facts.last_held(),
        vec![seat_ended_answer("reviewer", seat(1))]
    );
    assert_eq!(rig.item(&item.id).await.status, WorkStatus::Open);

    // The decision names the principal that asked; the order's parties
    // read that, and not the key or digest of its input.
    let order = rig.stored(&accepted.order_id).await;
    let actor = order
        .decision(WorkOrderStep::Closure)
        .unwrap()
        .actor
        .clone()
        .unwrap();
    assert_eq!(&actor.party, ops_actor().party());
    assert_eq!(actor.source, WorkActorSource::HostPrincipal);
    let read = rig.liaison().get_order(&order.id).await.unwrap();
    assert_eq!(read.state, WorkOrderState::Severed);
    let read_decision = read.decision(WorkOrderStep::Closure).unwrap();
    assert_eq!(read_decision.actor, Some(actor));
    assert!(read_decision.identity.is_none());
    // The operator reads the order it ended, with the key of its own
    // input and of no other; its own key answers its own input.
    let ended = ops.get_order(&order.id).await.unwrap();
    assert_eq!(ended.state, WorkOrderState::Severed);
    for decision in &ended.decisions {
        assert_eq!(
            decision.identity.is_some(),
            decision.step == WorkOrderStep::Closure
        );
    }
    assert_eq!(
        ops.order_input(input(&accepted, WorkOrderInput::sever()), key("ops-1"))
            .await
            .unwrap(),
        WorkOrderOutcome::Replayed { receipt: severed }
    );
}

#[tokio::test]
async fn a_holder_with_no_seat_to_end_and_an_order_not_yet_accepted_are_not_severed() {
    let rig = Rig::new();

    // A holder that is no mob member has no seat that can end.
    let user_key = WorkOwnerKey::principal("user-17").unwrap();
    let to_user = committed(
        rig.liaison()
            .offer_order(
                OfferWorkOrderRequest::assign(
                    WorkOrderDesignation::local(user_key.clone()),
                    ProposedWorkItem::new("sign the form"),
                ),
                key("k-1"),
            )
            .await
            .unwrap(),
    );
    let user = rig.bound(WorkActor::host_principal(user_key).unwrap());
    let held = committed(
        user.order_input(input(&to_user, WorkOrderInput::accept()), key("user-1"))
            .await
            .unwrap(),
    );
    let asks = rig.facts.asks();
    let refused = refusal(
        rig.liaison()
            .order_input(input(&held, WorkOrderInput::sever()), key("k-2"))
            .await,
    );
    assert_eq!(
        refused,
        WorkOrderRefusal::OrderStateMismatch {
            order_id: held.order_id.clone(),
            state: WorkOrderState::Accepted,
            version: 2,
            holder: Some(user.bound_actor().unwrap().party().clone()),
        }
    );
    assert_eq!(rig.facts.asks(), asks);
    // The holder itself, marked as an operator: the mark counts only for
    // a principal that is no party of the order, so the holder stays on
    // the acceptor's side and is told that it is not the offerer.
    let marked_holder = user.clone().as_order_operator();
    assert!(marked_holder.is_order_operator());
    assert_eq!(
        refusal(
            marked_holder
                .order_input(input(&held, WorkOrderInput::sever()), key("user-2"))
                .await
        ),
        WorkOrderRefusal::NotOfferer
    );
    assert_eq!(rig.facts.asks(), asks);

    // An offer is taken back by a withdrawal; it is not severed.
    let pending = committed(
        rig.liaison()
            .offer_order(assign("reviewer", "a task"), key("k-3"))
            .await
            .unwrap(),
    );
    let refused = refusal(
        rig.liaison()
            .order_input(input(&pending, WorkOrderInput::sever()), key("k-4"))
            .await,
    );
    assert_eq!(
        refused,
        WorkOrderRefusal::OrderStateMismatch {
            order_id: pending.order_id.clone(),
            state: WorkOrderState::Offered,
            version: 1,
            holder: None,
        }
    );

    // Without host answers nobody says that a seat has ended.
    let (accepted, _) = accepted_assign(&rig).await;
    let no_host = rig.unbound().bound_to(liaison_actor());
    let refused = refusal(
        no_host
            .order_input(input(&accepted, WorkOrderInput::sever()), key("k-5"))
            .await,
    );
    assert_eq!(refused, WorkOrderRefusal::AuthorityNotLive);
    assert_eq!(
        rig.stored(&accepted.order_id).await.state,
        WorkOrderState::Accepted
    );
}

#[tokio::test]
async fn an_accepted_order_whose_holder_holds_no_longer_reads_so_and_its_offerer_ends_it() {
    let rig = Rig::new();
    let (accepted, item) = accepted_assign(&rig).await;
    for service in [rig.liaison(), rig.reviewer()] {
        let read = service.get_order(&accepted.order_id).await.unwrap();
        assert_eq!(read.standing, crate::WorkOrderStanding::Current);
    }

    // The holder lets the item go, outside the order.
    let released = rig
        .unbound()
        .release(ReleaseWorkItemRequest {
            id: item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: item.revision,
        })
        .await
        .unwrap();
    let written = rig.written().await;

    // The record still says "accepted, held by the reviewer"; the read
    // says that it no longer stands so, to both parties, by id and in a
    // page. A read records nothing.
    for service in [rig.liaison(), rig.reviewer()] {
        let read = service.get_order(&accepted.order_id).await.unwrap();
        assert_eq!(read.state, WorkOrderState::Accepted);
        assert_eq!(
            read.standing,
            crate::WorkOrderStanding::HolderLapsedUnobserved
        );
        let (page, _) = service
            .orders_page(WorkOrderFilter::default())
            .await
            .unwrap();
        assert_eq!(
            page[0].standing,
            crate::WorkOrderStanding::HolderLapsedUnobserved
        );
    }
    assert_eq!(rig.written().await, written);

    // The offerer ends it: a lapse, named, on no answer of the host.
    let asks = rig.facts.asks();
    let holds = rig.facts.holds();
    let ended = committed(
        rig.liaison()
            .order_input(input(&accepted, WorkOrderInput::sever()), key("k-3"))
            .await
            .unwrap(),
    );
    assert_eq!(rig.facts.asks(), asks);
    assert_eq!(rig.facts.holds(), holds);
    assert_eq!(ended.step, WorkOrderStep::Closure);
    assert_eq!(ended.input, WorkOrderInputKind::Lapse);
    assert_eq!(ended.state, WorkOrderState::Lapsed);
    assert_eq!(ended.order_version, 3);
    assert!(ended.item.is_none());

    let order = rig.stored(&accepted.order_id).await;
    assert_eq!(order.state, WorkOrderState::Lapsed);
    let decision = order.decision(WorkOrderStep::Closure).unwrap();
    assert_eq!(decision.input, WorkOrderInputKind::Lapse);
    assert_eq!(
        decision.lapse_cause,
        Some(WorkOrderLapseCause::HolderClaimEnded)
    );
    assert!(decision.sever_cause.is_none());
    assert_eq!(
        &decision.actor.as_ref().unwrap().party,
        liaison_actor().party()
    );
    assert_eq!(decision.identity.as_ref().unwrap().key, key("k-3"));
    // The item was not written by the lapse.
    assert_eq!(rig.item(&item.id).await, released);
    assert_eq!(
        rig.ledger_kinds().await.last(),
        Some(&WorkOrderEventKind::Lapsed)
    );

    // Recorded, it reads as what it is; and the key answers its receipt.
    let read = rig.reviewer().get_order(&order.id).await.unwrap();
    assert_eq!(read.state, WorkOrderState::Lapsed);
    assert_eq!(read.standing, crate::WorkOrderStanding::Current);
    assert_eq!(
        rig.liaison()
            .order_input(input(&accepted, WorkOrderInput::sever()), key("k-3"))
            .await
            .unwrap(),
        WorkOrderOutcome::Replayed { receipt: ended }
    );
}

#[tokio::test]
async fn an_item_ended_outside_its_order_reads_so_and_an_operator_ends_the_order() {
    let rig = Rig::new();
    let (accepted, item) = accepted_assign(&rig).await;
    rig.unbound()
        .close(crate::types::CloseWorkItemRequest {
            id: item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: item.revision,
            status: WorkStatus::Cancelled,
        })
        .await
        .unwrap();

    let read = rig.liaison().get_order(&accepted.order_id).await.unwrap();
    assert_eq!(read.state, WorkOrderState::Accepted);
    assert_eq!(read.standing, crate::WorkOrderStanding::ItemEndedUnobserved);

    let ended = committed(
        rig.bound(ops_actor())
            .as_order_operator()
            .order_input(input(&accepted, WorkOrderInput::sever()), key("ops-1"))
            .await
            .unwrap(),
    );
    assert_eq!(ended.input, WorkOrderInputKind::Lapse);
    let order = rig.stored(&accepted.order_id).await;
    let decision = order.decision(WorkOrderStep::Closure).unwrap();
    assert_eq!(
        decision.lapse_cause,
        Some(WorkOrderLapseCause::ItemEndedOutsideOrder)
    );
    assert_eq!(&decision.actor.as_ref().unwrap().party, ops_actor().party());
}

#[tokio::test]
async fn an_item_written_between_a_closures_read_and_its_commit_closes_nothing() {
    let rig = Rig::new();
    let (accepted, item) = accepted_assign(&rig).await;
    let written = rig.written().await;
    let close = || {
        input(
            &accepted,
            WorkOrderInput::close(WorkOrderCloseOutcome::Cancelled, Vec::new()),
        )
    };

    // The closure reads the item, then asks the host for the holder's
    // seat; the item is written right after that answer.
    let service = rig.unbound();
    let held = item.clone();
    rig.facts.after_seat_answered(Box::pin(async move {
        service
            .update(UpdateWorkItemRequest {
                id: held.id,
                realm_id: None,
                namespace: None,
                expected_revision: held.revision,
                title: Some("review the design, again".to_string()),
                description: None,
                priority: None,
                completion_policy: None,
                labels: None,
                due_at: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
            })
            .await
            .unwrap();
    }));
    let refused = refusal(rig.reviewer().order_input(close(), key("k-3")).await);

    assert_eq!(
        refused,
        WorkOrderRefusal::ItemRevisionMoved {
            item_id: item.id.clone(),
            pinned: item.revision,
            current: item.revision + 1,
        }
    );
    assert_eq!(rig.written().await, written);
    assert_eq!(rig.item(&item.id).await.status, WorkStatus::InProgress);
    assert_eq!(
        rig.stored(&accepted.order_id).await.state,
        WorkOrderState::Accepted
    );
    // Read again, the item as it now is closes with its order.
    committed(
        rig.reviewer()
            .order_input(close(), key("k-3"))
            .await
            .unwrap(),
    );
    assert_eq!(rig.item(&item.id).await.status, WorkStatus::Cancelled);
}

/// A host that answers every question the rig's host answers and holds
/// what it holds, and whose record says nothing of the end of any seat: it
/// answers "cannot tell" for every one, by name.
struct NoSeatEnd(Arc<CountingFacts>);

#[async_trait]
impl WorkOrderHostFacts for NoSeatEnd {
    async fn member_seat(&self, key: &WorkOwnerKey) -> crate::WorkMemberSeatFact {
        self.0.member_seat(key).await
    }

    async fn offer_apply(&self, key: &WorkOwnerKey) -> WorkOfferApplyFact {
        self.0.offer_apply(key).await
    }

    async fn exchange_generation(
        &self,
        exchange: &WorkExchangeId,
        usage: crate::WorkExchangeUse<'_>,
    ) -> crate::WorkExchangeAnswer {
        self.0.exchange_generation(exchange, usage).await
    }

    async fn seat_end(&self, _key: &WorkOwnerKey, _seat: WorkMemberSeat) -> WorkSeatEndFact {
        WorkSeatEndFact::CannotTell
    }

    fn commit_while_current(
        &self,
        answers: &[WorkOrderHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> crate::WorkOrderHoldAnswer {
        self.0.commit_while_current(answers, commit)
    }
}

#[tokio::test]
async fn a_host_that_cannot_tell_whether_a_seat_ended_severs_nothing() {
    let rig = Rig::new();
    let (accepted, item) = accepted_assign(&rig).await;
    let sever = || input(&accepted, WorkOrderInput::sever());
    let written = rig.written().await;
    let reviewer = member("reviewer");
    let holds = rig.facts.holds();

    // The host seats no such member now, or seats it elsewhere, and has no
    // record that the seat the order pinned has ended. A mob that is not
    // loaded answers exactly so about a holder whose seat stands: nothing
    // is ended on the absence of a member.
    for seat_now in [None, Some(seat(2))] {
        rig.facts.seat(&reviewer, seat_now);
        for service in [rig.liaison(), rig.bound(ops_actor()).as_order_operator()] {
            assert_eq!(
                refusal(service.order_input(sever(), key("k-3")).await),
                WorkOrderRefusal::AuthorityNotLive,
                "{seat_now:?}"
            );
        }
        assert_eq!(rig.written().await, written, "{seat_now:?}");
        assert_eq!(rig.item(&item.id).await, item, "{seat_now:?}");
    }
    // No commit was tried: there was no answer to hold.
    assert_eq!(rig.facts.holds(), holds);

    // A host that does not answer the question at all cannot tell either,
    // whatever another host's record says.
    rig.facts.end_seat(&reviewer, seat(1));
    let cannot_tell: Arc<dyn WorkOrderHostFacts> = Arc::new(NoSeatEnd(rig.facts.clone()));
    let liaison = rig
        .unbound()
        .with_order_host_facts(cannot_tell)
        .bound_to(liaison_actor());
    assert_eq!(
        refusal(liaison.order_input(sever(), key("k-3")).await),
        WorkOrderRefusal::AuthorityNotLive
    );
    assert_eq!(rig.written().await, written);
    assert_eq!(
        rig.stored(&accepted.order_id).await.state,
        WorkOrderState::Accepted
    );

    // The host that knows the seat to have ended severs, under the same
    // key: no refusal above recorded it.
    let severed = committed(
        rig.liaison()
            .order_input(sever(), key("k-3"))
            .await
            .unwrap(),
    );
    assert_eq!(severed.input, WorkOrderInputKind::Sever);
}

#[tokio::test]
async fn a_principal_the_host_did_not_mark_as_an_operator_is_a_party_or_nobody() {
    let rig = Rig::new();
    let (accepted, item) = accepted_assign(&rig).await;
    // The holder's seat has ended: the order is one an operator may end.
    rig.facts.seat(&member("reviewer"), None);
    rig.facts.end_seat(&member("reviewer"), seat(1));
    let written = rig.written().await;
    let asks = rig.facts.asks();

    // A principal the host authenticated and did not mark: whatever it
    // sends, it is answered exactly as for an order that does not exist.
    // It learns no version, no state and no holder.
    let ops = rig.bound(ops_actor());
    assert!(!ops.is_order_operator());
    // It reads nothing of an order it is no party of.
    assert_eq!(
        refusal(ops.get_order(&accepted.order_id).await).code(),
        "order_not_found"
    );
    let missing = WorkOrderId::generated();
    for (order_id, version) in [
        (accepted.order_id.clone(), 2),
        (accepted.order_id.clone(), 7),
        (missing.clone(), 2),
    ] {
        let refused = refusal(
            ops.order_input(
                WorkOrderInputRequest::new(order_id.clone(), version, WorkOrderInput::sever()),
                key("ops-1"),
            )
            .await,
        );
        assert_eq!(refused, WorkOrderRefusal::OrderNotFound { order_id });
    }
    // The mark counts for a host principal only: a member that is no party
    // stays nobody, marked or not.
    let marked_member = rig.outsider().as_order_operator();
    assert!(!marked_member.is_order_operator());
    assert_eq!(
        refusal(marked_member.get_order(&accepted.order_id).await).code(),
        "order_not_found"
    );
    assert_eq!(
        refusal(
            marked_member
                .order_input(input(&accepted, WorkOrderInput::sever()), key("out-1"))
                .await
        )
        .code(),
        "order_not_found"
    );
    // The mark is of one binding: a marked copy that is bound again, to
    // another principal, carries no mark and is nobody to this order.
    let other_principal =
        WorkActor::host_principal(WorkOwnerKey::principal("night-shift").unwrap()).unwrap();
    let rebound = rig
        .bound(ops_actor())
        .as_order_operator()
        .bound_to(other_principal);
    assert!(!rebound.is_order_operator());
    assert_eq!(
        refusal(rebound.get_order(&accepted.order_id).await).code(),
        "order_not_found"
    );
    assert_eq!(
        refusal(
            rebound
                .order_input(input(&accepted, WorkOrderInput::sever()), key("night-1"))
                .await
        )
        .code(),
        "order_not_found"
    );
    assert_eq!(rig.written().await, written);
    assert_eq!(rig.facts.asks(), asks);
    assert_eq!(rig.item(&item.id).await, item);

    // An operator is told what stands in its way, as a party is.
    let operator = rig.bound(ops_actor()).as_order_operator();
    let stale = refusal(
        operator
            .order_input(
                WorkOrderInputRequest::new(accepted.order_id.clone(), 7, WorkOrderInput::sever()),
                key("ops-2"),
            )
            .await,
    );
    assert_eq!(stale.code(), "stale_order_version");

    // A principal that is the order's own offerer needs no mark: it asks
    // as a party.
    let offered = committed(
        ops.offer_order(assign("analyst", "from ops"), key("ops-3"))
            .await
            .unwrap(),
    );
    let held = committed(
        rig.analyst()
            .order_input(input(&offered, WorkOrderInput::accept()), key("an-1"))
            .await
            .unwrap(),
    );
    rig.facts.seat(&member("analyst"), Some(seat(8)));
    rig.facts.end_seat(&member("analyst"), seat(7));
    let severed = committed(
        ops.order_input(input(&held, WorkOrderInput::sever()), key("ops-4"))
            .await
            .unwrap(),
    );
    assert_eq!(severed.input, WorkOrderInputKind::Sever);
    assert_eq!(severed.state, WorkOrderState::Severed);
}

#[tokio::test]
async fn a_sever_stops_the_attention_of_the_item_it_releases() {
    let rig = Rig::new();
    let (accepted, item) = accepted_assign(&rig).await;
    // The holder's work on the item is driven by an attention binding.
    let session_id =
        meerkat_core::SessionId::parse("019e63c2-0000-7000-8000-000000000066").unwrap();
    let bound = rig
        .unbound()
        .bind_goal_attention(crate::types::GoalBindExistingRequest {
            item_id: item.id.clone(),
            expected_item_revision: item.revision,
            realm_id: None,
            namespace: None,
            target: crate::types::GoalAttentionTarget::Session { session_id },
            mode: crate::types::WorkAttentionMode::Pursue,
            delegated_authority: crate::types::AttentionDelegatedAuthority::AddEvidence,
            projection_policy: crate::types::AttentionProjectionPolicy::default(),
        })
        .await
        .unwrap();
    assert_eq!(
        bound.attention.status,
        crate::types::WorkAttentionStatus::Active
    );

    rig.facts.seat(&member("reviewer"), Some(seat(2)));
    rig.facts.end_seat(&member("reviewer"), seat(1));
    committed(
        rig.liaison()
            .order_input(input(&accepted, WorkOrderInput::sever()), key("k-3"))
            .await
            .unwrap(),
    );

    // The item is free, and the binding that drove the gone holder's
    // target on it no longer runs: a member placed again under the same
    // name is not driven by it.
    let freed = rig.item(&item.id).await;
    assert_eq!(freed.status, WorkStatus::Open);
    assert!(freed.claim.is_none());
    let binding = rig
        .store
        .get_attention(REALM, &namespace(), &bound.attention.binding_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(binding.status, crate::types::WorkAttentionStatus::Stopped);
    let item_ledger = rig.item_ledger_kinds().await;
    assert_eq!(
        item_ledger[item_ledger.len() - 2..],
        [
            WorkGraphEventKind::Released,
            WorkGraphEventKind::AttentionUpdated
        ]
    );
}

/// A member the host seats nowhere as an order party (one whose WorkGraph
/// service it does not bind, whatever the reason) is handed nothing: a
/// holder that offers its item on to it is refused with the one value an
/// offer to a name no member holds gets, so the holder cannot tell the two
/// apart, and nothing is written. The order the holder holds stays accepted
/// and the item stays its. The seat answer decides alone: it is the same
/// where the host has applied nothing to the member and where it declares
/// no member at all, the case in which a seated member would be offered
/// work.
#[tokio::test]
async fn a_member_the_host_seats_nowhere_is_handed_nothing_and_reads_as_a_name_no_member_holds() {
    for apply in [
        WorkOfferApplyFact::NotApplied,
        WorkOfferApplyFact::NotDeclared,
    ] {
        let rig = Rig::new();
        let item = rig.held_item(&member("liaison"), "the report").await;
        let first = committed(
            rig.liaison()
                .offer_order(transfer("reviewer", &item), key("k-1"))
                .await
                .unwrap(),
        );
        committed(
            rig.reviewer()
                .order_input(input(&first, WorkOrderInput::accept()), key("k-2"))
                .await
                .unwrap(),
        );
        let held = rig.item(&item.id).await;
        let written = rig.written().await;

        // The host seats the analyst nowhere.
        rig.facts.seat(&member("analyst"), None);
        rig.facts.apply(&member("analyst"), apply);
        let to_unseated = refusal(
            rig.reviewer()
                .offer_order(transfer("analyst", &held), key("k-3"))
                .await,
        );
        // A name no member of the mob holds.
        let to_nobody = refusal(
            rig.reviewer()
                .offer_order(transfer("nobody", &held), key("k-4"))
                .await,
        );
        assert_eq!(to_unseated, WorkOrderRefusal::AuthorityNotLive, "{apply:?}");
        assert_eq!(
            serde_json::to_value(&to_unseated).unwrap(),
            serde_json::to_value(&to_nobody).unwrap(),
            "{apply:?}: an unseated member and a name no member holds are one value on the wire"
        );
        // Both questions were asked about the member, whatever the first
        // said.
        assert_eq!(
            rig.facts.asked_about(&member("analyst")),
            (1, 1),
            "{apply:?}"
        );

        // Nothing was written, and what the holder holds is as it was.
        assert_eq!(rig.written().await, written, "{apply:?}");
        let still = rig.stored(&first.order_id).await;
        assert_eq!(
            (still.state, still.version),
            (WorkOrderState::Accepted, 2),
            "{apply:?}"
        );
        assert_eq!(
            rig.item(&item.id).await.claim.unwrap().owner.key,
            member("reviewer"),
            "{apply:?}"
        );
        // The same key again is answered the same: it was not recorded.
        let again = refusal(
            rig.reviewer()
                .offer_order(transfer("analyst", &held), key("k-3"))
                .await,
        );
        assert_eq!(again, to_unseated, "{apply:?}");
    }
}

// ---------------------------------------------------------------------
// A step that rewrites an item owes the attention weighing ledger
// ---------------------------------------------------------------------

/// A store an opted-in host writes through: its handle holds the host's
/// continuity witness, and its attention weighing ledger was created before
/// anything was written to it.
enum LedgerStore {
    Sqlite {
        dir: tempfile::TempDir,
        store: Arc<crate::SqliteWorkGraphStore>,
    },
    Memory(Arc<MemoryWorkGraphStore>),
}

/// Where a binding's record in the ledger stands.
type WeighingRecord = crate::machines::work_attention_lifecycle::AttentionWeighingRecord;

/// What a binding's record in the ledger says: where it stands and at
/// which item revision, its turn starts, another's write it is marked for,
/// and the started turn's own writes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RecordMark {
    /// Where the record stands.
    record: WeighingRecord,
    /// The item revision it stands at; 0 for a record never weighed.
    weighed_item_revision: u64,
    /// The turn starts recorded for the binding.
    starts: u64,
    /// The item revision of the write the record is marked for; 0: none.
    marked_item_revision: u64,
    /// Who made that write.
    marked_by: Option<crate::store::AttentionWriter>,
    /// The item revision through which the started turn's own writes are
    /// recorded; 0: none.
    own_writes_through_item_revision: u64,
}

impl RecordMark {
    /// What a mark leaves of a STANDING record (baselined or weighed) of
    /// another's binding: the record is taken back to never weighed, at no
    /// revision, and holds no marked revision and no name. Its starts are
    /// as they were.
    fn never_weighed(starts: u64) -> Self {
        Self {
            record: WeighingRecord::NeverWeighed,
            weighed_item_revision: 0,
            starts,
            marked_item_revision: 0,
            marked_by: None,
            own_writes_through_item_revision: 0,
        }
    }

    /// This record with the mark of `writer`'s write of the item at
    /// `item_revision`: what a mark leaves of a STARTED record of another's
    /// binding, which keeps its state and stores the marked revision with
    /// the name.
    fn marked_by(self, writer: &str, item_revision: u64) -> Self {
        Self {
            marked_item_revision: item_revision,
            marked_by: Some(crate::store::AttentionWriter::Member(member(writer))),
            ..self
        }
    }

    /// This record with the started turn's own writes recorded through
    /// `item_revision`: what the caller's own write leaves of the caller's
    /// own STARTED record.
    fn own_writes_through(self, item_revision: u64) -> Self {
        Self {
            own_writes_through_item_revision: item_revision,
            ..self
        }
    }

    /// Whether the record stands at a revision with no start outstanding.
    fn stands(&self) -> bool {
        matches!(
            self.record,
            WeighingRecord::Baselined | WeighingRecord::Weighed
        )
    }
}

impl LedgerStore {
    fn sqlite() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite")).unwrap();
        store
            .hold_attention_continuity_witness(Arc::new(crate::store::KeptWitness::default()))
            .unwrap();
        store.ensure_attention_weighing_ledger().unwrap();
        Self::Sqlite {
            dir,
            store: Arc::new(store),
        }
    }

    async fn memory() -> Self {
        let store = MemoryWorkGraphStore::new();
        store
            .hold_attention_continuity_witness(Arc::new(crate::store::KeptWitness::default()))
            .await;
        let _created = store.ensure_attention_weighing_ledger().await;
        Self::Memory(Arc::new(store))
    }

    fn store(&self) -> Arc<dyn WorkGraphStore> {
        match self {
            Self::Sqlite { store, .. } => {
                let store: Arc<dyn WorkGraphStore> = store.clone();
                store
            }
            Self::Memory(store) => {
                let store: Arc<dyn WorkGraphStore> = store.clone();
                store
            }
        }
    }

    /// A plain connection to the durable file, for what no store method
    /// does.
    fn raw(&self) -> rusqlite::Connection {
        match self {
            Self::Sqlite { dir, .. } => {
                rusqlite::Connection::open(dir.path().join("workgraph.sqlite")).unwrap()
            }
            Self::Memory(_) => panic!("the Memory store has no file"),
        }
    }

    /// The binding's record in the ledger.
    async fn record(&self, binding: &crate::types::WorkAttentionBinding) -> RecordMark {
        let realm_id = &binding.work_ref.realm_id;
        let namespace = &binding.work_ref.namespace;
        let row = match self {
            Self::Sqlite { store, .. } => store
                .attention_ledger_row(realm_id, namespace, &binding.binding_id)
                .unwrap()
                .unwrap(),
            Self::Memory(store) => store
                .attention_ledger_row(realm_id, namespace, &binding.binding_id)
                .await
                .unwrap(),
        };
        RecordMark {
            record: row.weighing.record,
            weighed_item_revision: row.weighing.weighed_item_revision,
            starts: row.weighing.starts,
            marked_item_revision: row.weighing.marked_item_revision,
            marked_by: row.marked_by,
            own_writes_through_item_revision: row.weighing.own_writes_through_item_revision,
        }
    }

    /// Start a turn for `binding` over the item at `item_revision`. The
    /// item moved since the binding's record was made, so the record is
    /// marked as behind it and the start is decided: the record is then
    /// "started", and stays so until that turn's completion.
    async fn start_a_turn(&self, binding: &crate::types::WorkAttentionBinding, item_revision: u64) {
        use crate::store::{
            AttentionTurnStartDecision, AttentionTurnStartOffer, AttentionWriteAttribution,
        };
        let realm_id = &binding.work_ref.realm_id;
        let namespace = &binding.work_ref.namespace;
        let revision = binding.machine_state.revision;
        let offer = AttentionTurnStartOffer {
            expected_binding_revision: revision,
            projected_item_revision: item_revision,
            offered_starts: 0,
            handover_target: "the binding's session".to_string(),
            turn_starts_enabled: true,
        };
        let decision = match self {
            Self::Sqlite { store, .. } => {
                store
                    .mark_attention_unweighed_at(
                        realm_id,
                        namespace,
                        &binding.binding_id,
                        revision,
                        AttentionWriteAttribution::NotStated,
                        Utc::now(),
                    )
                    .unwrap();
                store
                    .decide_attention_turn_start_at(
                        realm_id,
                        namespace,
                        &binding.binding_id,
                        offer,
                        Utc::now(),
                    )
                    .unwrap()
            }
            Self::Memory(store) => {
                store
                    .mark_attention_unweighed(
                        realm_id,
                        namespace,
                        &binding.binding_id,
                        revision,
                        AttentionWriteAttribution::NotStated,
                    )
                    .await
                    .unwrap();
                store
                    .decide_attention_turn_start(realm_id, namespace, &binding.binding_id, offer)
                    .await
                    .unwrap()
            }
        };
        assert_eq!(decision, AttentionTurnStartDecision::Started { starts: 1 });
    }
}

/// An opted-in host's store, the host's answers, and the services of
/// members' own calls.
struct MarkRig {
    ledger: LedgerStore,
    facts: Arc<CountingFacts>,
}

impl MarkRig {
    /// The liaison and the reviewer are seated, declared and applied.
    fn over(ledger: LedgerStore) -> Self {
        let facts = CountingFacts::default();
        facts.eligible(&member("liaison"), seat(3));
        facts.eligible(&member("reviewer"), seat(1));
        Self {
            ledger,
            facts: Arc::new(facts),
        }
    }

    /// The service as an ordinary caller the host bound to nobody has it:
    /// its item writes carry no mark.
    fn unbound(&self) -> WorkGraphService {
        WorkGraphService::with_scope(self.ledger.store(), REALM, namespace())
    }

    /// The service of a member's own call: the order party the host bound,
    /// and the caller every item write of the call is made for.
    async fn member(&self, actor: WorkActor, name: &str) -> WorkGraphService {
        let facts: Arc<dyn WorkOrderHostFacts> = self.facts.clone();
        self.unbound()
            .with_order_host_facts(facts)
            .bound_to(actor)
            .for_caller(member(name))
            .await
            .unwrap()
    }

    async fn liaison(&self) -> WorkGraphService {
        self.member(liaison_actor(), "liaison").await
    }

    /// The service as a step the host makes itself has it: the order party
    /// the host bound, and no caller. Its item writes name nobody and
    /// carry no mark.
    fn host_made(&self, actor: WorkActor) -> WorkGraphService {
        let facts: Arc<dyn WorkOrderHostFacts> = self.facts.clone();
        self.unbound().with_order_host_facts(facts).bound_to(actor)
    }

    /// The service of a call the host ties to the session `session_id`: the
    /// order party the host bound, and a caller for which a binding that
    /// names that session is its own.
    async fn in_session(
        &self,
        actor: WorkActor,
        session_id: &meerkat_core::SessionId,
    ) -> WorkGraphService {
        let facts: Arc<dyn WorkOrderHostFacts> = self.facts.clone();
        self.unbound()
            .with_order_host_facts(facts)
            .bound_to(actor)
            .for_session_caller(session_id)
            .await
            .unwrap()
    }

    async fn reviewer(&self) -> WorkGraphService {
        self.member(reviewer_actor(), "reviewer").await
    }

    async fn item(&self, id: &WorkItemId) -> WorkItem {
        self.ledger
            .store()
            .get_item(REALM, &namespace(), id)
            .await
            .unwrap()
            .unwrap()
    }

    /// The binding as stored now.
    async fn binding(
        &self,
        binding: &crate::types::WorkAttentionBinding,
    ) -> crate::types::WorkAttentionBinding {
        self.ledger
            .store()
            .get_attention(REALM, &namespace(), &binding.binding_id)
            .await
            .unwrap()
            .unwrap()
    }

    async fn orders(&self) -> Vec<WorkOrder> {
        self.ledger
            .store()
            .list_orders(WorkOrderQuery::new(REALM, namespace()))
            .await
            .unwrap()
    }

    async fn ledger_kinds(&self) -> Vec<WorkOrderEventKind> {
        self.ledger
            .store()
            .list_order_events(WorkOrderEventQuery::new(REALM, namespace()))
            .await
            .unwrap()
            .iter()
            .map(|entry| entry.kind)
            .collect()
    }

    async fn item_ledger_kinds(&self) -> Vec<WorkGraphEventKind> {
        self.ledger
            .store()
            .list_events(WorkGraphEventFilter::default())
            .await
            .unwrap()
            .iter()
            .map(|entry| entry.kind)
            .collect()
    }

    /// An item nobody holds, with a binding of a session that pursues it.
    async fn pursued_item(&self, title: &str) -> crate::types::GoalCreateResult {
        self.unbound()
            .create_goal(crate::types::GoalCreateRequest {
                realm_id: None,
                namespace: None,
                title: title.to_string(),
                description: None,
                target: crate::types::GoalAttentionTarget::Session {
                    session_id: meerkat_core::SessionId::new(),
                },
                mode: crate::types::WorkAttentionMode::Pursue,
                completion_policy: crate::types::WorkCompletionPolicy::SelfAttest,
                failed_child_join_policy: Default::default(),
                cancelled_child_join_policy: Default::default(),
                priority: Default::default(),
                labels: Default::default(),
                due_at: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
                evidence_refs: Vec::new(),
                status: None,
                delegated_authority: crate::types::AttentionDelegatedAuthority::AddEvidence,
                projection_policy: crate::types::AttentionProjectionPolicy::default(),
            })
            .await
            .unwrap()
    }

    /// Another session's binding of an item that exists.
    async fn bound_session(&self, item: &WorkItem) -> crate::types::WorkAttentionBinding {
        self.unbound()
            .bind_goal_attention(crate::types::GoalBindExistingRequest {
                item_id: item.id.clone(),
                expected_item_revision: item.revision,
                realm_id: None,
                namespace: None,
                target: crate::types::GoalAttentionTarget::Session {
                    session_id: meerkat_core::SessionId::new(),
                },
                mode: crate::types::WorkAttentionMode::Pursue,
                delegated_authority: crate::types::AttentionDelegatedAuthority::AddEvidence,
                projection_policy: crate::types::AttentionProjectionPolicy::default(),
            })
            .await
            .unwrap()
            .attention
    }

    /// The item held by the liaison, by a claim that carries no mark.
    async fn claimed_by_the_liaison(&self, item: &WorkItem) -> WorkItem {
        self.unbound()
            .claim(ClaimWorkItemRequest {
                id: item.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: item.revision,
                owner: WorkOwner::new(member("liaison")),
                lease_seconds: None,
                lease_expires_at: None,
            })
            .await
            .unwrap()
    }

    /// An accepted assign from the liaison to the reviewer: the accept's
    /// receipt and the item it created, which the reviewer holds.
    async fn accepted_assign(&self, name: &str) -> (WorkOrderReceipt, WorkItem) {
        let offered = committed(
            self.liaison()
                .await
                .offer_order(assign("reviewer", name), key(&format!("{name}: offer")))
                .await
                .unwrap(),
        );
        let accepted = committed(
            self.reviewer()
                .await
                .order_input(
                    input(&offered, WorkOrderInput::accept()),
                    key(&format!("{name}: accept")),
                )
                .await
                .unwrap(),
        );
        let item = self.item(&accepted.item.as_ref().unwrap().item_id).await;
        (accepted, item)
    }
}

/// An order step that rewrites an existing item is an item write of its
/// caller, and the store makes that write's mark in the step's own commit,
/// IN FRONT OF the step's stops of the item's bindings: the record of
/// another holder takes the mark of the step's write, though the same step
/// stops its binding. What the mark leaves depends on the record. A STARTED
/// record keeps its state and stores the marked revision with the writer's
/// name (read after a transfer's accept). A STANDING record is taken back
/// to never weighed, at no revision and with no name (read after a holder's
/// closure and after a sever at a seat's end).
///
/// A step that only moves the order (the offer of a transfer, which pins the
/// item) and one that creates its item (the accept of an assign) change no
/// existing item and mark nothing.
async fn another_holders_record_takes_the_mark_of_a_step_in_front_of_its_stop(ledger: LedgerStore) {
    use crate::types::WorkAttentionStatus;

    let rig = MarkRig::over(ledger);

    // A transfer's accept. A session pursues the item and its turn is
    // started while nobody holds the item; then the liaison takes it.
    let goal = rig.pursued_item("the report").await;
    let moved = rig
        .unbound()
        .update(UpdateWorkItemRequest {
            id: goal.item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: goal.item.revision,
            title: Some("the report, second draft".to_string()),
            description: None,
            priority: None,
            completion_policy: None,
            labels: None,
            due_at: None,
            not_before: None,
            snoozed_until: None,
            external_refs: Vec::new(),
        })
        .await
        .unwrap();
    rig.ledger
        .start_a_turn(&goal.attention, moved.revision)
        .await;
    let started = rig.ledger.record(&goal.attention).await;
    assert_eq!(started.record, WeighingRecord::Started);
    assert_eq!(started.starts, 1);
    assert_eq!(
        (started.marked_item_revision, &started.marked_by),
        (0, &None)
    );
    let held = rig.claimed_by_the_liaison(&moved).await;
    let offered = committed(
        rig.liaison()
            .await
            .offer_order(transfer("reviewer", &held), key("k-1"))
            .await
            .unwrap(),
    );
    // The offer pins the item and writes nothing of it: nothing is marked.
    assert_eq!(rig.ledger.record(&goal.attention).await, started);
    committed(
        rig.reviewer()
            .await
            .order_input(input(&offered, WorkOrderInput::accept()), key("k-2"))
            .await
            .unwrap(),
    );
    let taken = rig.item(&held.id).await;
    assert_eq!(taken.claim.as_ref().unwrap().owner.key, member("reviewer"));
    assert_eq!(
        rig.binding(&goal.attention).await.status,
        WorkAttentionStatus::Stopped
    );
    assert_eq!(
        rig.ledger.record(&goal.attention).await,
        started.marked_by("reviewer", taken.revision),
        "the started record of the session keeps its state and holds the mark of the acceptor's write"
    );

    // A holder's closure. The accept of the assign created the item and
    // marked nothing; a session bound afterwards has a standing record of
    // its own.
    let (accepted, item) = rig.accepted_assign("review the design").await;
    let bound = rig.bound_session(&item).await;
    let standing = rig.ledger.record(&bound).await;
    assert!(standing.stands(), "{standing:?}");
    assert_eq!(standing.starts, 0);
    committed(
        rig.reviewer()
            .await
            .order_input(
                input(
                    &accepted,
                    WorkOrderInput::close(WorkOrderCloseOutcome::Failed, Vec::new()),
                ),
                key("close"),
            )
            .await
            .unwrap(),
    );
    let closed = rig.item(&item.id).await;
    assert_eq!(closed.status, WorkStatus::Failed);
    assert_eq!(
        rig.binding(&bound).await.status,
        WorkAttentionStatus::Stopped
    );
    assert_eq!(
        rig.ledger.record(&bound).await,
        RecordMark::never_weighed(0),
        "the holder's closing write takes the session's standing record back to never weighed"
    );

    // A sever at a seat's end, by the offerer: the item is released.
    let (accepted, item) = rig.accepted_assign("audit the numbers").await;
    let bound = rig.bound_session(&item).await;
    let standing = rig.ledger.record(&bound).await;
    assert!(standing.stands(), "{standing:?}");
    rig.facts.seat(&member("reviewer"), Some(seat(2)));
    rig.facts.end_seat(&member("reviewer"), seat(1));
    committed(
        rig.liaison()
            .await
            .order_input(input(&accepted, WorkOrderInput::sever()), key("sever"))
            .await
            .unwrap(),
    );
    let freed = rig.item(&item.id).await;
    assert!(freed.claim.is_none());
    assert_eq!(
        rig.binding(&bound).await.status,
        WorkAttentionStatus::Stopped
    );
    assert_eq!(
        rig.ledger.record(&bound).await,
        RecordMark::never_weighed(0),
        "the offerer's releasing write takes the session's standing record back to never weighed"
    );
}

#[tokio::test]
async fn another_holders_record_takes_the_mark_of_a_step_in_front_of_its_stop_on_the_sqlite_store()
{
    another_holders_record_takes_the_mark_of_a_step_in_front_of_its_stop(LedgerStore::sqlite())
        .await;
}

#[tokio::test]
async fn another_holders_record_takes_the_mark_of_a_step_in_front_of_its_stop_on_the_memory_store()
{
    another_holders_record_takes_the_mark_of_a_step_in_front_of_its_stop(
        LedgerStore::memory().await,
    )
    .await;
}

/// A step whose mark cannot be made is refused whole. With a ledger head
/// that does not read, the accept of a transfer answers that its attention
/// mark could not be made, naming no binding; the item, its binding, the
/// orders and both ledgers are as they were, and the step's key is not
/// recorded: once the head reads again the same input under the same key
/// commits.
#[tokio::test]
async fn a_step_whose_attention_mark_cannot_be_made_is_refused_and_writes_nothing() {
    let rig = MarkRig::over(LedgerStore::sqlite());
    let goal = rig.pursued_item("the report").await;
    let held = rig.claimed_by_the_liaison(&goal.item).await;
    let offered = committed(
        rig.liaison()
            .await
            .offer_order(transfer("reviewer", &held), key("k-1"))
            .await
            .unwrap(),
    );

    let raw = rig.ledger.raw();
    let epoch: i64 = raw
        .query_row(
            "SELECT epoch FROM workgraph_attention_weighing_head",
            [],
            |row| row.get(0),
        )
        .unwrap();
    raw.execute(
        "UPDATE workgraph_attention_weighing_head SET epoch = 'not a number'",
        [],
    )
    .unwrap();

    let binding = rig.binding(&goal.attention).await;
    let orders = rig.orders().await;
    let ledger = rig.ledger_kinds().await;
    let item_ledger = rig.item_ledger_kinds().await;
    let accept = || async {
        rig.reviewer()
            .await
            .order_input(input(&offered, WorkOrderInput::accept()), key("k-2"))
            .await
    };

    let refused = accept().await;
    assert!(
        matches!(
            refused,
            Err(WorkOrderError::Graph(
                WorkGraphError::AttentionMarkNotMade {
                    binding_id: None,
                    ..
                }
            ))
        ),
        "{refused:?}"
    );
    assert_eq!(rig.item(&held.id).await, held, "the item was not written");
    assert_eq!(rig.binding(&goal.attention).await, binding);
    assert_eq!(rig.orders().await, orders);
    assert_eq!(rig.ledger_kinds().await, ledger);
    assert_eq!(rig.item_ledger_kinds().await, item_ledger);

    // The head reads again: the same input under the same key commits.
    raw.execute(
        "UPDATE workgraph_attention_weighing_head SET epoch = ?1",
        [epoch],
    )
    .unwrap();
    committed(accept().await.unwrap());
    assert_eq!(
        rig.item(&held.id).await.claim.unwrap().owner.key,
        member("reviewer")
    );
    assert_eq!(
        rig.binding(&goal.attention).await.status,
        crate::types::WorkAttentionStatus::Stopped
    );
}

/// The answer of a step whose attention mark could not be made, to a caller
/// that is not the owner of the binding the store named: the typed refusal,
/// naming no binding.
fn assert_mark_not_made(refused: Result<WorkOrderOutcome, WorkOrderError>) {
    assert!(
        matches!(
            refused,
            Err(WorkOrderError::Graph(
                WorkGraphError::AttentionMarkNotMade {
                    binding_id: None,
                    ..
                }
            ))
        ),
        "{refused:?}"
    );
}

/// Nothing that does not read is permission. A record of another holder
/// that does not read refuses the step of a member that would rewrite the
/// item: the accept of a transfer, a holder's closure and a member's sever
/// at a seat's end alike. The store names that binding; the member, who is
/// not its owner, is told that the mark could not be made and no binding.
/// Nothing of the step is written and its key is not recorded: once the
/// record reads again the same input under the same key commits.
#[tokio::test]
async fn a_record_of_another_holder_that_does_not_read_refuses_a_members_step() {
    let rig = MarkRig::over(LedgerStore::sqlite());
    let raw = rig.ledger.raw();
    // The stored record of `binding`, exchanged for `text`: the text that
    // stood there.
    let exchange_record = |binding: &crate::types::WorkAttentionBinding, text: &str| -> String {
        let stood: String = raw
            .query_row(
                "SELECT weighing_json FROM workgraph_attention_weighing WHERE binding_id = ?1",
                [binding.binding_id.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        let changed = raw
            .execute(
                "UPDATE workgraph_attention_weighing SET weighing_json = ?1 WHERE binding_id = ?2",
                [text, binding.binding_id.as_str()],
            )
            .unwrap();
        assert_eq!(changed, 1, "the binding has one record");
        stood
    };

    // The accept of a transfer.
    let goal = rig.pursued_item("the report").await;
    let held = rig.claimed_by_the_liaison(&goal.item).await;
    let offered = committed(
        rig.liaison()
            .await
            .offer_order(transfer("reviewer", &held), key("k-1"))
            .await
            .unwrap(),
    );
    let accept = || async {
        rig.reviewer()
            .await
            .order_input(input(&offered, WorkOrderInput::accept()), key("k-2"))
            .await
    };
    let stood = exchange_record(&goal.attention, "not a record");
    let binding = rig.binding(&goal.attention).await;
    let orders = rig.orders().await;
    let ledger = rig.ledger_kinds().await;
    let item_ledger = rig.item_ledger_kinds().await;
    assert_mark_not_made(accept().await);
    assert_eq!(rig.item(&held.id).await, held, "the item was not written");
    assert_eq!(rig.binding(&goal.attention).await, binding);
    assert_eq!(rig.orders().await, orders);
    assert_eq!(rig.ledger_kinds().await, ledger);
    assert_eq!(rig.item_ledger_kinds().await, item_ledger);
    exchange_record(&goal.attention, &stood);
    committed(accept().await.unwrap());

    // A holder's closure.
    let (accepted, item) = rig.accepted_assign("review the design").await;
    let bound = rig.bound_session(&item).await;
    let item = rig.item(&item.id).await;
    let close = || async {
        rig.reviewer()
            .await
            .order_input(
                input(
                    &accepted,
                    WorkOrderInput::close(WorkOrderCloseOutcome::Failed, Vec::new()),
                ),
                key("close"),
            )
            .await
    };
    let stood = exchange_record(&bound, "not a record");
    let orders = rig.orders().await;
    assert_mark_not_made(close().await);
    assert_eq!(rig.item(&item.id).await, item, "the item was not written");
    assert_eq!(rig.orders().await, orders);
    exchange_record(&bound, &stood);
    committed(close().await.unwrap());
    assert_eq!(rig.item(&item.id).await.status, WorkStatus::Failed);

    // A member's sever at a seat's end.
    let (accepted, item) = rig.accepted_assign("audit the numbers").await;
    let bound = rig.bound_session(&item).await;
    let item = rig.item(&item.id).await;
    rig.facts.seat(&member("reviewer"), Some(seat(2)));
    rig.facts.end_seat(&member("reviewer"), seat(1));
    let sever = || async {
        rig.liaison()
            .await
            .order_input(input(&accepted, WorkOrderInput::sever()), key("sever"))
            .await
    };
    let stood = exchange_record(&bound, "not a record");
    let orders = rig.orders().await;
    assert_mark_not_made(sever().await);
    assert_eq!(rig.item(&item.id).await, item, "the item was not written");
    assert_eq!(rig.orders().await, orders);
    exchange_record(&bound, &stood);
    committed(sever().await.unwrap());
    assert!(rig.item(&item.id).await.claim.is_none());
}

/// The caller's own started record is moved by the caller's step, not
/// marked: the step's write is recorded as the started turn's own write.
/// A session pursues an item and its turn is started; inside that session
/// the liaison takes the item and the reviewer accepts its transfer. The
/// record stays started, holds no mark and no name, and its own writes
/// reach the revision each write left the item at.
async fn the_callers_own_started_record_is_moved_by_its_step(ledger: LedgerStore) {
    let rig = MarkRig::over(ledger);
    let goal = rig.pursued_item("the report").await;
    let crate::types::WorkAttentionTarget::Session { session_id } = &goal.attention.target else {
        panic!("the goal's binding names a session");
    };
    // The item moves, and the session's turn is started over it while
    // nobody holds the item.
    let moved = rig
        .unbound()
        .update(UpdateWorkItemRequest {
            id: goal.item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: goal.item.revision,
            title: Some("the report, second draft".to_string()),
            description: None,
            priority: None,
            completion_policy: None,
            labels: None,
            due_at: None,
            not_before: None,
            snoozed_until: None,
            external_refs: Vec::new(),
        })
        .await
        .unwrap();
    rig.ledger
        .start_a_turn(&goal.attention, moved.revision)
        .await;
    let started = rig.ledger.record(&goal.attention).await;
    assert_eq!(started.record, WeighingRecord::Started);
    assert_eq!(started.own_writes_through_item_revision, 0);

    // The liaison's claim, made inside the session: the turn's own write.
    let held = rig
        .in_session(liaison_actor(), session_id)
        .await
        .claim(ClaimWorkItemRequest {
            id: moved.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: moved.revision,
            owner: WorkOwner::new(member("liaison")),
            lease_seconds: None,
            lease_expires_at: None,
        })
        .await
        .unwrap();
    let after_the_claim = started.own_writes_through(held.revision);
    assert_eq!(
        rig.ledger.record(&goal.attention).await,
        after_the_claim,
        "the claim made inside the session is the started turn's own write"
    );

    // The offer pins the item and writes nothing of it.
    let offered = committed(
        rig.in_session(liaison_actor(), session_id)
            .await
            .offer_order(transfer("reviewer", &held), key("k-1"))
            .await
            .unwrap(),
    );
    assert_eq!(rig.ledger.record(&goal.attention).await, after_the_claim);

    // The accept, made inside the session, rewrites the item and stops the
    // binding: the record is moved in front of the stop.
    committed(
        rig.in_session(reviewer_actor(), session_id)
            .await
            .order_input(input(&offered, WorkOrderInput::accept()), key("k-2"))
            .await
            .unwrap(),
    );
    let taken = rig.item(&held.id).await;
    assert_eq!(taken.claim.as_ref().unwrap().owner.key, member("reviewer"));
    assert_eq!(
        rig.binding(&goal.attention).await.status,
        crate::types::WorkAttentionStatus::Stopped
    );
    assert_eq!(
        rig.ledger.record(&goal.attention).await,
        after_the_claim.own_writes_through(taken.revision),
        "the step's write is recorded as the started turn's own write, and nothing is marked"
    );
}

#[tokio::test]
async fn the_callers_own_started_record_is_moved_by_its_step_on_the_sqlite_store() {
    the_callers_own_started_record_is_moved_by_its_step(LedgerStore::sqlite()).await;
}

#[tokio::test]
async fn the_callers_own_started_record_is_moved_by_its_step_on_the_memory_store() {
    the_callers_own_started_record_is_moved_by_its_step(LedgerStore::memory().await).await;
}

/// A step the host makes itself binds no caller: it names nobody and takes
/// no mark, on an opted-in host too. Over a ledger head that does not read,
/// where a member's own step is refused because its mark cannot be made,
/// the same step made through a value bound to no caller commits: the item
/// is rewritten, the binding is stopped, and the record of the item's
/// pursuer is as it was.
#[tokio::test]
async fn a_host_made_step_binds_no_caller_and_commits_where_a_members_step_is_refused() {
    let rig = MarkRig::over(LedgerStore::sqlite());
    let goal = rig.pursued_item("the report").await;
    let held = rig.claimed_by_the_liaison(&goal.item).await;
    let offered = committed(
        rig.liaison()
            .await
            .offer_order(transfer("reviewer", &held), key("k-1"))
            .await
            .unwrap(),
    );
    let standing = rig.ledger.record(&goal.attention).await;
    assert!(standing.stands(), "{standing:?}");

    let raw = rig.ledger.raw();
    let epoch: i64 = raw
        .query_row(
            "SELECT epoch FROM workgraph_attention_weighing_head",
            [],
            |row| row.get(0),
        )
        .unwrap();
    raw.execute(
        "UPDATE workgraph_attention_weighing_head SET epoch = 'not a number'",
        [],
    )
    .unwrap();

    // A member's own accept: a value bound to a caller. Its mark cannot be
    // made, and it is refused whole.
    assert_mark_not_made(
        rig.reviewer()
            .await
            .order_input(input(&offered, WorkOrderInput::accept()), key("k-2"))
            .await,
    );
    assert_eq!(rig.item(&held.id).await, held, "the item was not written");

    // The same accept made by the host for that party: a value bound to
    // no caller. It carries no mark, so nothing of the ledger is read, and
    // it commits under the key the refused step did not record.
    committed(
        rig.host_made(reviewer_actor())
            .order_input(input(&offered, WorkOrderInput::accept()), key("k-2"))
            .await
            .unwrap(),
    );
    let taken = rig.item(&held.id).await;
    assert_eq!(taken.claim.as_ref().unwrap().owner.key, member("reviewer"));
    assert_eq!(
        rig.binding(&goal.attention).await.status,
        crate::types::WorkAttentionStatus::Stopped
    );
    // With the head put back, the record reads as it stood before the step.
    raw.execute(
        "UPDATE workgraph_attention_weighing_head SET epoch = ?1",
        [epoch],
    )
    .unwrap();
    assert_eq!(
        rig.ledger.record(&goal.attention).await,
        standing,
        "a step that names nobody leaves the pursuer's record as it was"
    );
}

/// The failed commit call of a step is answered by what the step carried.
/// A step that rewrote an item with a mark, through a handle that holds the
/// continuity witness, is a marked write: whether it and its mark were
/// committed is not known. Every other step is answered the store's
/// failure, with the storage engine's text.
#[test]
fn a_marked_steps_failed_commit_call_is_commit_not_known() {
    use crate::store::order_step_commit_call_failed;

    let failed = |holds_witness, carried_a_mark| {
        order_step_commit_call_failed(holds_witness, carried_a_mark, "disk I/O error".to_string())
    };
    assert!(matches!(
        failed(true, true),
        WorkGraphError::CommitNotKnown { detail } if detail == "disk I/O error"
    ));
    for (holds_witness, carried_a_mark) in [(true, false), (false, true), (false, false)] {
        let answered = failed(holds_witness, carried_a_mark);
        assert!(
            matches!(&answered, WorkGraphError::Store(detail) if detail == "disk I/O error"),
            "{answered:?}"
        );
    }
}

#[tokio::test]
async fn an_order_close_releases_a_pursued_goal_at_the_closed_event_sequence() {
    for ledger in [LedgerStore::sqlite(), LedgerStore::memory().await] {
        let rig = MarkRig::over(ledger);
        const REALM: &str = "mob.alpha";
        let service = WorkGraphService::with_scope(rig.ledger.store(), REALM, namespace())
            .with_order_host_facts(rig.facts.clone());
        let liaison = service
            .clone()
            .bound_to(liaison_actor())
            .for_caller(member("liaison"))
            .await
            .unwrap();
        let reviewer = service
            .clone()
            .bound_to(reviewer_actor())
            .for_caller(member("reviewer"))
            .await
            .unwrap();
        let offer = committed(
            liaison
                .offer_order(assign("reviewer", "blocker"), key("offer"))
                .await
                .unwrap(),
        );
        let accepted = committed(
            reviewer
                .order_input(input(&offer, WorkOrderInput::accept()), key("accept"))
                .await
                .unwrap(),
        );
        let source = service
            .get(None, None, accepted.item.as_ref().unwrap().item_id.clone())
            .await
            .unwrap();
        let target = service
            .create(crate::CreateWorkItemRequest {
                title: "downstream".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        let binding = service
            .bind_goal_attention(crate::types::GoalBindExistingRequest {
                item_id: target.id.clone(),
                expected_item_revision: target.revision,
                realm_id: None,
                namespace: None,
                target: crate::types::GoalAttentionTarget::Owner {
                    owner_key: member("analyst"),
                },
                mode: crate::types::WorkAttentionMode::Pursue,
                delegated_authority: crate::types::AttentionDelegatedAuthority::AddEvidence,
                projection_policy: crate::types::AttentionProjectionPolicy::default(),
            })
            .await
            .unwrap()
            .attention;
        service
            .link(crate::LinkWorkItemsRequest {
                realm_id: None,
                namespace: None,
                kind: crate::WorkEdgeKind::Blocks,
                from_id: source.id.clone(),
                to_id: target.id.clone(),
            })
            .await
            .unwrap();
        service
            .add_evidence(AddEvidenceRequest {
                id: source.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: source.revision,
                evidence: WorkEvidenceRef::new("report", "ev-1"),
            })
            .await
            .unwrap();
        committed(
            reviewer
                .order_input(
                    input(
                        &accepted,
                        WorkOrderInput::close(
                            WorkOrderCloseOutcome::Completed,
                            vec![WorkOrderEvidenceRef::item("ev-1")],
                        ),
                    ),
                    key("close"),
                )
                .await
                .unwrap(),
        );
        let seq = rig
            .ledger
            .store()
            .list_events(WorkGraphEventFilter::default())
            .await
            .unwrap()
            .into_iter()
            .find(|event| {
                event.kind == WorkGraphEventKind::Closed
                    && event.item_id.as_ref() == Some(&source.id)
            })
            .and_then(|event| event.seq)
            .unwrap();
        let row = match &rig.ledger {
            LedgerStore::Sqlite { store, .. } => store
                .attention_ledger_row(REALM, &namespace(), &binding.binding_id)
                .unwrap()
                .unwrap(),
            LedgerStore::Memory(store) => store
                .attention_ledger_row(REALM, &namespace(), &binding.binding_id)
                .await
                .unwrap(),
        };
        assert_eq!(row.weighing.dependency.latest, u64::try_from(seq).unwrap());
    }
}
