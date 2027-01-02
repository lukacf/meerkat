//! Rows for the receiving side of the order service, each through the
//! service on a real store, beside the service's own rows
//! (order_service_tests.rs): a read is made for its reader; an answer
//! taken before the commit admits nothing by itself; a recorded key is
//! answered only to the caller that made its input; every refusal of an
//! offer writes nothing; the offerer's own checks, the slot included,
//! answer before the host is asked anything about the acceptor; whatever
//! is wrong on a member's side is one value.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, Utc};

use crate::order::{
    OfferWorkOrderRequest, ProposedWorkItem, SeverWorkOrderRequest, WorkActor,
    WorkCounterpartOrderRef, WorkCounterpartPartyRef, WorkExchangeId, WorkMemberSeat,
    WorkOfferApplyFact, WorkOrder, WorkOrderDesignation, WorkOrderError, WorkOrderEventKind,
    WorkOrderFilter, WorkOrderId, WorkOrderInput, WorkOrderInputKind, WorkOrderInputRequest,
    WorkOrderOperation, WorkOrderOutcome, WorkOrderParty, WorkOrderReason, WorkOrderReasonCode,
    WorkOrderReceipt, WorkOrderRefusal, WorkOrderSeverCause, WorkOrderSeverOrigin,
    WorkOrderSeverReference, WorkOrderStanding, WorkOrderState, WorkOrderStep, WorkOrderTerms,
    WorkSeatEndFact,
};
use crate::order_read::WorkOrderRead;
use crate::order_service::{WorkExchangeLocalSide, WorkOrderHostAnswer, WorkOrderHostFacts};
use crate::order_store::{WorkOrderEventQuery, WorkOrderQuery};
use crate::service::WorkGraphService;
use crate::store::{MemoryWorkGraphStore, WorkGraphStore};
use crate::types::{
    AttentionBindingRequest, ClaimWorkItemRequest, CloseWorkItemRequest, CreateWorkItemRequest,
    GoalAttentionTarget, GoalBindExistingRequest, ReleaseWorkItemRequest, WorkAdmissionKey,
    WorkAttentionMode, WorkAttentionStatus, WorkItem, WorkItemId, WorkNamespace, WorkOwner,
    WorkOwnerKey,
};
use crate::{WorkGraphError, WorkStatus};

const REALM: &str = "realm.alpha";
const INCARNATION: &str = "0190a7c8-1111-4222-8333-444455556666";

#[cfg(not(target_arch = "wasm32"))]
mod file_assignments;
#[cfg(not(target_arch = "wasm32"))]
mod held_inputs_on_a_file;

type Between = Pin<Box<dyn Future<Output = ()> + Send>>;

/// One use of an exchange as a row's host saw it: the party of this graph
/// and the party on the other side.
type ExchangeUse = (Option<WorkOrderParty>, WorkCounterpartPartyRef);

/// What the host of a row answers about acceptors, every question it was
/// asked, in order, and its hold: a commit runs only while the answers it
/// is asked to hold are the ones it would give now.
///
/// A key the row said nothing about has no seat and no apply
/// (`NotApplied`); `NotDeclared` is an answer a row states.
#[derive(Default)]
struct RowFacts {
    seats: Mutex<BTreeMap<String, WorkMemberSeat>>,
    applies: Mutex<BTreeMap<String, WorkOfferApplyFact>>,
    exchanges: Mutex<BTreeMap<String, u64>>,
    /// The parties of this graph a declaration lets use an exchange, as
    /// they are pinned. An exchange a row said nothing about here lets any
    /// party use it.
    declared_users: Mutex<BTreeMap<String, Vec<WorkOrderParty>>>,
    /// Every use the host was asked about, in order.
    uses_asked: Mutex<Vec<ExchangeUse>>,
    /// Every use a hold was handed back, in order.
    uses_held: Mutex<Vec<ExchangeUse>>,
    /// The side of the order each exchange question named for the party
    /// of this graph, in order, and the side each hold was handed back.
    sides_asked: Mutex<Vec<WorkExchangeLocalSide>>,
    sides_held: Mutex<Vec<WorkExchangeLocalSide>>,
    /// The sides a declaration lets a party of this graph use an
    /// exchange on. An exchange a row said nothing about here lets a
    /// party use it on either side.
    declared_sides: Mutex<BTreeMap<String, Vec<(WorkOrderParty, WorkExchangeLocalSide)>>>,
    /// The seats this host KNOWS to have ended: its own record, which a
    /// row writes. Of every other seat it cannot tell.
    ended: Mutex<Vec<(String, WorkMemberSeat)>>,
    /// The reference to the other side's order each exchange question
    /// named, in order, and the reference each hold was handed back.
    orders_asked: Mutex<Vec<Option<WorkCounterpartOrderRef>>>,
    orders_held: Mutex<Vec<Option<WorkCounterpartOrderRef>>>,
    /// The seat this host reads each received half as sent from, by the
    /// half's reference to the other side's order: where a row states one,
    /// the host answers it with the generation for a use of that half by
    /// this graph's acceptor. And what each hold of an exchange answer was
    /// handed back as that seat, in order.
    sent_from: Mutex<BTreeMap<String, crate::WorkSendingSeat>>,
    sendings_held: Mutex<Vec<Option<crate::WorkSendingSeat>>>,
    /// The halves this host answers for no longer: each by its reference
    /// to the other side's order (a half written for an earlier seat).
    stale_halves: Mutex<Vec<WorkCounterpartOrderRef>>,
    /// The exchanges whose declaration this host cannot read now: it
    /// answers "not known" about them, whatever it would read.
    unreadable: Mutex<Vec<String>>,
    /// The members whose seat this host cannot read NOW: it answers "not
    /// known" about them, whatever seat a row gave them.
    seats_not_known: Mutex<Vec<String>>,
    /// The members whose apply this host cannot read NOW: it answers "not
    /// known" about them, whatever apply a row gave them.
    applies_not_known: Mutex<Vec<String>>,
    /// The seats whose end this host cannot read NOW (its mob is not
    /// loaded, its roster is being changed): it answers "not known" about
    /// them, whatever its record would say.
    seat_ends_not_known: Mutex<Vec<(String, WorkMemberSeat)>>,
    /// What this host answers to its next holds without looking at the
    /// answers and without running the commit, while a row sets it; and
    /// how many holds it answered that way.
    hold_says: Mutex<Option<crate::WorkOrderHoldAnswer>>,
    holds_said: std::sync::atomic::AtomicUsize,
    /// With `hold_says` set: the host first holds its answers and runs the
    /// commit as it would, and only then answers what the row set.
    hold_runs_the_commit_first: std::sync::atomic::AtomicBool,
    asked: Mutex<Vec<String>>,
    /// The exchange of every notice that an order it carries moved, in
    /// order.
    moved: Mutex<Vec<String>>,
    /// What this host answers about whether the other side has an offer
    /// yet (a row that says nothing gets "not known"), and every such
    /// question it was asked, in order: the exchange, the generation and
    /// the order.
    carried: Mutex<Option<crate::WorkOrderCarried>>,
    carried_asked: Mutex<Vec<(String, u64, WorkOrderId)>>,
    /// Run once while answering the delivery question for this exact order.
    during_delivery: Mutex<Option<(WorkOrderId, Between)>>,
    /// Whether a commit is running inside this host's hold now, and
    /// whether a notice ever arrived while one was.
    holding: std::sync::atomic::AtomicBool,
    told_inside_a_hold: std::sync::atomic::AtomicBool,
    /// Run once, after the next question of the named kind ("seat",
    /// "apply", "exchange") was answered and before the service commits.
    between: Mutex<Option<(&'static str, Between)>>,
}

impl RowFacts {
    fn with_member(self, key: &WorkOwnerKey, seat: Option<WorkMemberSeat>) -> Self {
        self.seat(key, seat);
        self
    }

    fn with_apply(self, key: &WorkOwnerKey, apply: WorkOfferApplyFact) -> Self {
        self.apply(key, apply);
        self
    }

    fn seat(&self, key: &WorkOwnerKey, seat: Option<WorkMemberSeat>) {
        let mut seats = self.seats.lock().expect("seats");
        match seat {
            Some(seat) => seats.insert(key.canonical(), seat),
            None => seats.remove(&key.canonical()),
        };
    }

    fn apply(&self, key: &WorkOwnerKey, apply: WorkOfferApplyFact) {
        self.applies
            .lock()
            .expect("applies")
            .insert(key.canonical(), apply);
    }

    fn exchange(&self, exchange: &WorkExchangeId, generation: Option<u64>) {
        let mut exchanges = self.exchanges.lock().expect("exchanges");
        match generation {
            Some(generation) => exchanges.insert(exchange.as_str().to_string(), generation),
            None => exchanges.remove(exchange.as_str()),
        };
    }

    /// The declaration of `exchange` names `parties` as the only parties
    /// of this graph that may use it.
    fn declare_users(&self, exchange: &WorkExchangeId, parties: Vec<WorkOrderParty>) {
        self.declared_users
            .lock()
            .expect("declared users")
            .insert(exchange.as_str().to_string(), parties);
    }

    /// The declaration of `exchange` lets each listed party of this graph
    /// use it on the listed side of an order, and on no other.
    fn declare_sides(
        &self,
        exchange: &WorkExchangeId,
        uses: Vec<(WorkOrderParty, WorkExchangeLocalSide)>,
    ) {
        self.declared_sides
            .lock()
            .expect("declared sides")
            .insert(exchange.as_str().to_string(), uses);
    }

    fn sides_asked(&self) -> Vec<WorkExchangeLocalSide> {
        self.sides_asked.lock().expect("sides asked").clone()
    }

    fn sides_held(&self) -> Vec<WorkExchangeLocalSide> {
        self.sides_held.lock().expect("sides held").clone()
    }

    /// The host can, or cannot, read what stands behind `exchange` now.
    fn cannot_read(&self, exchange: &WorkExchangeId, cannot: bool) {
        let mut unreadable = self.unreadable.lock().expect("unreadable");
        unreadable.retain(|name| name != exchange.as_str());
        if cannot {
            unreadable.push(exchange.as_str().to_string());
        }
    }

    /// The host can, or cannot, read now which seat the member `key`
    /// holds.
    fn seat_not_known(&self, key: &WorkOwnerKey, not_known: bool) {
        let mut members = self.seats_not_known.lock().expect("seats not known");
        members.retain(|name| name != &key.canonical());
        if not_known {
            members.push(key.canonical());
        }
    }

    /// What this host answers now about the seat of the member `key`.
    fn seat_answer_now(&self, key: &WorkOwnerKey) -> crate::WorkMemberSeatFact {
        if self
            .seats_not_known
            .lock()
            .expect("seats not known")
            .contains(&key.canonical())
        {
            return crate::WorkMemberSeatFact::NotKnown;
        }
        self.seat_now(key).into()
    }

    /// The host can, or cannot, read now how the member `key` stands
    /// under its declaration.
    fn apply_not_known(&self, key: &WorkOwnerKey, not_known: bool) {
        let mut members = self.applies_not_known.lock().expect("applies not known");
        members.retain(|name| name != &key.canonical());
        if not_known {
            members.push(key.canonical());
        }
    }

    /// What this host answers now about the apply of the member `key`.
    fn apply_answer_now(&self, key: &WorkOwnerKey) -> WorkOfferApplyFact {
        if self
            .applies_not_known
            .lock()
            .expect("applies not known")
            .contains(&key.canonical())
        {
            return WorkOfferApplyFact::NotKnown;
        }
        self.apply_now(key)
    }

    /// The host can, or cannot, read its record of the end of `seat` now.
    fn seat_end_not_known(&self, key: &WorkOwnerKey, seat: WorkMemberSeat, not_known: bool) {
        let mut seats = self
            .seat_ends_not_known
            .lock()
            .expect("seat ends not known");
        seats.retain(|(name, at)| !(name == &key.canonical() && *at == seat));
        if not_known {
            seats.push((key.canonical(), seat));
        }
    }

    /// Every hold from now on is answered `says` with no commit run; with
    /// `None` the host holds its answers again.
    fn hold_says(&self, says: Option<crate::WorkOrderHoldAnswer>) {
        *self.hold_says.lock().expect("hold says") = says;
    }

    /// Every hold from now on holds the answers and runs the commit as
    /// this host would, and THEN answers `says`; with `None` the host
    /// answers for what it did again.
    fn hold_runs_the_commit_and_then_says(&self, says: Option<crate::WorkOrderHoldAnswer>) {
        self.hold_runs_the_commit_first
            .store(says.is_some(), std::sync::atomic::Ordering::SeqCst);
        self.hold_says(says);
    }

    fn holds_said(&self) -> usize {
        self.holds_said.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn reads_nothing_of(&self, exchange: &WorkExchangeId) -> bool {
        self.unreadable
            .lock()
            .expect("unreadable")
            .iter()
            .any(|name| name == exchange.as_str())
    }

    /// The host answers no longer for the half that carries `reference`.
    fn half_is_stale(&self, reference: &WorkCounterpartOrderRef) {
        self.stale_halves
            .lock()
            .expect("stale halves")
            .push(reference.clone());
    }

    fn answers_for_half(&self, reference: Option<&WorkCounterpartOrderRef>) -> bool {
        reference.is_none_or(|reference| {
            !self
                .stale_halves
                .lock()
                .expect("stale halves")
                .contains(reference)
        })
    }

    fn orders_asked(&self) -> Vec<Option<WorkCounterpartOrderRef>> {
        self.orders_asked.lock().expect("orders asked").clone()
    }

    fn orders_held(&self) -> Vec<Option<WorkCounterpartOrderRef>> {
        self.orders_held.lock().expect("orders held").clone()
    }

    /// This host reads the half `reference` names as sent from `sending`.
    fn half_is_sent_from(
        &self,
        reference: &WorkCounterpartOrderRef,
        sending: crate::WorkSendingSeat,
    ) {
        self.sent_from
            .lock()
            .expect("sent from")
            .insert(reference.as_str().to_string(), sending);
    }

    /// The seat this host would answer now with the generation, for this
    /// use: one only for a use of a received half by this graph's acceptor,
    /// and only where a row stated the half's sender.
    fn sending_for(
        &self,
        local_side: WorkExchangeLocalSide,
        reference: Option<&WorkCounterpartOrderRef>,
    ) -> Option<crate::WorkSendingSeat> {
        if local_side != WorkExchangeLocalSide::Acceptor {
            return None;
        }
        self.sent_from
            .lock()
            .expect("sent from")
            .get(reference?.as_str())
            .cloned()
    }

    fn sendings_held(&self) -> Vec<Option<crate::WorkSendingSeat>> {
        self.sendings_held.lock().expect("sendings held").clone()
    }

    /// The host records that `seat` of `key` has ended.
    fn end_seat(&self, key: &WorkOwnerKey, seat: WorkMemberSeat) {
        self.ended
            .lock()
            .expect("ended")
            .push((key.canonical(), seat));
    }

    fn knows_ended(&self, key: &WorkOwnerKey, seat: WorkMemberSeat) -> bool {
        self.ended
            .lock()
            .expect("ended")
            .contains(&(key.canonical(), seat))
    }

    /// The generation at which the declaration admits this use, as this
    /// host would answer now.
    fn generation_for(
        &self,
        exchange: &WorkExchangeId,
        local: Option<&WorkOrderParty>,
        local_side: WorkExchangeLocalSide,
    ) -> Option<u64> {
        let sides = self
            .declared_sides
            .lock()
            .expect("declared sides")
            .get(exchange.as_str())
            .cloned();
        if let (Some(sides), Some(local)) = (sides, local)
            && !sides.contains(&(local.clone(), local_side))
        {
            return None;
        }
        let declared = self
            .declared_users
            .lock()
            .expect("declared users")
            .get(exchange.as_str())
            .cloned();
        if let (Some(declared), Some(local)) = (declared, local)
            && !declared.contains(local)
        {
            return None;
        }
        self.generation_now(exchange)
    }

    fn uses_asked(&self) -> Vec<ExchangeUse> {
        self.uses_asked.lock().expect("uses asked").clone()
    }

    fn uses_held(&self) -> Vec<ExchangeUse> {
        self.uses_held.lock().expect("uses held").clone()
    }

    /// After the acceptor's last answer (its apply) and before the commit.
    fn between_answer_and_commit(&self, what: Between) {
        self.after_answer("apply", what);
    }

    fn after_answer(&self, question: &'static str, what: Between) {
        *self.between.lock().expect("between") = Some((question, what));
    }

    fn during_delivery_of(&self, order: &WorkOrderId, action: Between) {
        *self.during_delivery.lock().expect("delivery action") = Some((order.clone(), action));
    }

    fn take_delivery_questions(&self) -> Vec<WorkOrderId> {
        std::mem::take(&mut *self.carried_asked.lock().expect("carried asked"))
            .into_iter()
            .map(|(_, _, id)| id)
            .collect()
    }

    /// Note the question, and run what a row put between this answer and
    /// the commit.
    async fn answered(&self, question: &'static str, about: &str) {
        self.asked
            .lock()
            .expect("asked")
            .push(format!("{question} {about}"));
        let between = {
            let mut between = self.between.lock().expect("between");
            match between.as_ref() {
                Some((awaited, _)) if *awaited == question => between.take(),
                _ => None,
            }
        };
        if let Some((_, between)) = between {
            between.await;
        }
    }

    fn generation_now(&self, exchange: &WorkExchangeId) -> Option<u64> {
        self.exchanges
            .lock()
            .expect("exchanges")
            .get(exchange.as_str())
            .copied()
    }

    fn moved(&self) -> Vec<String> {
        self.moved.lock().expect("moved").clone()
    }

    fn told_inside_a_hold(&self) -> bool {
        self.told_inside_a_hold
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().expect("asked").clone()
    }

    fn seat_now(&self, key: &WorkOwnerKey) -> Option<WorkMemberSeat> {
        self.seats
            .lock()
            .expect("seats")
            .get(&key.canonical())
            .copied()
    }

    fn apply_now(&self, key: &WorkOwnerKey) -> WorkOfferApplyFact {
        self.applies
            .lock()
            .expect("applies")
            .get(&key.canonical())
            .copied()
            .unwrap_or(WorkOfferApplyFact::NotApplied)
    }
}

#[async_trait]
impl WorkOrderHostFacts for RowFacts {
    async fn member_seat(&self, key: &WorkOwnerKey) -> crate::WorkMemberSeatFact {
        let answer = self.seat_answer_now(key);
        self.answered("seat", &key.canonical()).await;
        answer
    }

    async fn offer_apply(&self, key: &WorkOwnerKey) -> WorkOfferApplyFact {
        let answer = self.apply_answer_now(key);
        self.answered("apply", &key.canonical()).await;
        answer
    }

    async fn exchange_generation(
        &self,
        exchange: &WorkExchangeId,
        usage: crate::WorkExchangeUse<'_>,
    ) -> crate::WorkExchangeAnswer {
        let answer = self
            .generation_for(exchange, usage.local, usage.local_side)
            .filter(|_| self.answers_for_half(usage.counterpart_order));
        let sending = self.sending_for(usage.local_side, usage.counterpart_order);
        self.orders_asked
            .lock()
            .expect("orders asked")
            .push(usage.counterpart_order.cloned());
        self.uses_asked
            .lock()
            .expect("uses asked")
            .push((usage.local.cloned(), usage.counterpart.clone()));
        self.sides_asked
            .lock()
            .expect("sides asked")
            .push(usage.local_side);
        self.answered("exchange", exchange.as_str()).await;
        if self.reads_nothing_of(exchange) {
            return crate::WorkExchangeAnswer::NotKnown;
        }
        match (answer, sending) {
            (Some(generation), Some(sending)) => {
                crate::WorkExchangeAnswer::DeclaredFrom(generation, sending)
            }
            (answer, _) => answer.into(),
        }
    }

    fn commit_while_current(
        &self,
        answers: &[WorkOrderHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> crate::WorkOrderHoldAnswer {
        let says = *self.hold_says.lock().expect("hold says");
        let commit_first = self
            .hold_runs_the_commit_first
            .load(std::sync::atomic::Ordering::SeqCst);
        if let (Some(says), false) = (says, commit_first) {
            self.holds_said
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            return says;
        }
        let current = answers.iter().all(|answer| match answer {
            WorkOrderHostAnswer::Seat { key, seat } => self.seat_now(key) == *seat,
            WorkOrderHostAnswer::Member { key, seat, apply } => {
                self.seat_now(key) == *seat && self.apply_now(key) == *apply
            }
            // The same question again, for the same use.
            WorkOrderHostAnswer::Exchange {
                exchange,
                generation,
                local,
                local_side,
                counterpart,
                counterpart_order,
                sending,
            } => {
                self.orders_held
                    .lock()
                    .expect("orders held")
                    .push(counterpart_order.clone());
                self.sendings_held
                    .lock()
                    .expect("sendings held")
                    .push(sending.clone());
                self.uses_held
                    .lock()
                    .expect("uses held")
                    .push((local.clone(), counterpart.clone()));
                self.sides_held
                    .lock()
                    .expect("sides held")
                    .push(*local_side);
                // The seat handed back is this host's own answer: it holds
                // only while the host would read that seat again.
                self.generation_for(exchange, local.as_ref(), *local_side)
                    .filter(|_| self.answers_for_half(counterpart_order.as_ref()))
                    == *generation
                    && self.sending_for(*local_side, counterpart_order.as_ref()) == *sending
            }
            // An ended seat is held only where this host recorded it.
            WorkOrderHostAnswer::SeatEnded { key, seat } => self.knows_ended(key, *seat),
        });
        if current {
            self.holding
                .store(true, std::sync::atomic::Ordering::SeqCst);
            commit();
            self.holding
                .store(false, std::sync::atomic::Ordering::SeqCst);
        }
        if let (Some(says), true) = (says, current) {
            self.holds_said
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            return says;
        }
        current.into()
    }

    async fn seat_end(&self, key: &WorkOwnerKey, seat: WorkMemberSeat) -> WorkSeatEndFact {
        if self
            .seat_ends_not_known
            .lock()
            .expect("seat ends not known")
            .iter()
            .any(|(name, at)| name == &key.canonical() && *at == seat)
        {
            return WorkSeatEndFact::NotKnown;
        }
        if self.knows_ended(key, seat) {
            WorkSeatEndFact::Ended
        } else {
            WorkSeatEndFact::CannotTell
        }
    }

    fn exchange_order_moved(&self, exchange: &WorkExchangeId) {
        if self.holding.load(std::sync::atomic::Ordering::SeqCst) {
            self.told_inside_a_hold
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
        self.moved
            .lock()
            .expect("moved")
            .push(exchange.as_str().to_string());
    }

    async fn sending_half_carried(
        &self,
        exchange: &WorkExchangeId,
        generation: u64,
        order: &WorkOrderId,
    ) -> crate::WorkOrderCarried {
        self.carried_asked.lock().expect("carried asked").push((
            exchange.as_str().to_string(),
            generation,
            order.clone(),
        ));
        let action = {
            let mut pending = self.during_delivery.lock().expect("delivery action");
            if pending.as_ref().is_some_and(|(id, _)| id == order) {
                pending.take()
            } else {
                None
            }
        };
        if let Some((_, action)) = action {
            action.await;
        }
        self.carried
            .lock()
            .expect("carried")
            .unwrap_or(crate::WorkOrderCarried::NotKnown)
    }
}

/// A host that answers and holds nothing across a commit.
struct AnswersOnly(RowFacts);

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

    // What this host states by name: its record says nothing of a seat's
    // end, and it holds no answer across a commit.
    async fn seat_end(&self, _key: &WorkOwnerKey, _seat: WorkMemberSeat) -> WorkSeatEndFact {
        WorkSeatEndFact::CannotTell
    }

    fn commit_while_current(
        &self,
        _answers: &[WorkOrderHostAnswer],
        _commit: &mut dyn FnMut(),
    ) -> crate::WorkOrderHoldAnswer {
        crate::WorkOrderHoldAnswer::NotCurrent
    }
}

/// One store, the host's answers, and services bound to the actors of a
/// row.
struct Rig {
    store: Arc<MemoryWorkGraphStore>,
    facts: Arc<RowFacts>,
}

impl Rig {
    fn new(facts: RowFacts) -> Self {
        Self {
            store: Arc::new(MemoryWorkGraphStore::new()),
            facts: Arc::new(facts),
        }
    }

    fn unbound(&self) -> WorkGraphService {
        let store: Arc<dyn WorkGraphStore> = self.store.clone();
        WorkGraphService::with_scope(store, REALM, WorkNamespace::default())
    }

    fn bound(&self, actor: WorkActor) -> WorkGraphService {
        let facts: Arc<dyn WorkOrderHostFacts> = self.facts.clone();
        self.unbound().bound_to(actor).with_order_host_facts(facts)
    }

    fn as_principal(&self, name: &str) -> WorkGraphService {
        self.bound(principal_actor(name))
    }

    /// An item `owner` holds the claim of.
    async fn item_held_by(&self, owner: &WorkOwnerKey, title: &str) -> WorkItem {
        claim_for_order(&self.unbound(), owner, title).await
    }

    /// The order ledger's entries, as (kind, order id).
    async fn ledger(&self) -> Vec<(WorkOrderEventKind, WorkOrderId)> {
        self.store
            .list_order_events(WorkOrderEventQuery::new(REALM, WorkNamespace::default()))
            .await
            .expect("order ledger")
            .into_iter()
            .map(|event| (event.kind, event.order.id))
            .collect()
    }

    async fn store_time(&self) -> DateTime<Utc> {
        self.store.get_store_time_utc().await.expect("store time")
    }

    async fn stored_orders(&self) -> Vec<WorkOrder> {
        self.store
            .list_orders(WorkOrderQuery::new(REALM, WorkNamespace::default()))
            .await
            .expect("orders")
    }
}

async fn claim_for_order(
    service: &WorkGraphService,
    owner: &WorkOwnerKey,
    title: &str,
) -> WorkItem {
    let item = service.create(create(title)).await.expect("create item");
    service
        .claim(ClaimWorkItemRequest {
            id: item.id,
            realm_id: None,
            namespace: None,
            expected_revision: item.revision,
            owner: WorkOwner::new(owner.clone()),
            lease_seconds: None,
            lease_expires_at: None,
        })
        .await
        .expect("claim item")
}

fn create(title: &str) -> CreateWorkItemRequest {
    CreateWorkItemRequest {
        realm_id: None,
        namespace: None,
        title: title.to_string(),
        description: None,
        priority: Default::default(),
        completion_policy: Default::default(),
        failed_child_join_policy: Default::default(),
        cancelled_child_join_policy: Default::default(),
        labels: BTreeSet::new(),
        due_at: None,
        not_before: None,
        snoozed_until: None,
        external_refs: Vec::new(),
        evidence_refs: Vec::new(),
        status: None,
    }
}

fn principal(name: &str) -> WorkOwnerKey {
    WorkOwnerKey::principal(name).expect("principal key")
}

fn principal_actor(name: &str) -> WorkActor {
    WorkActor::host_principal(principal(name)).expect("principal actor")
}

fn member(name: &str) -> WorkOwnerKey {
    WorkOwnerKey::mob_agent("mob-1", name).expect("member key")
}

fn seat(generation: u64) -> WorkMemberSeat {
    WorkMemberSeat::new(INCARNATION.parse().expect("incarnation"), generation)
}

fn key(text: &str) -> WorkAdmissionKey {
    WorkAdmissionKey::new(text).expect("input key")
}

fn offer_to(acceptor: &WorkOwnerKey, item: &WorkItem) -> OfferWorkOrderRequest {
    OfferWorkOrderRequest::transfer(
        WorkOrderDesignation::local(acceptor.clone()),
        item.id.clone(),
        item.revision,
    )
}

fn decline_of(order: &WorkOrderRead) -> WorkOrderInputRequest {
    WorkOrderInputRequest::new(
        order.id.clone(),
        order.version,
        WorkOrderInput::decline(
            WorkOrderReason::new(WorkOrderReasonCode::Unspecified).with_note("no capacity"),
        ),
    )
}

fn withdrawal_of(order: &WorkOrderRead) -> WorkOrderInputRequest {
    WorkOrderInputRequest::new(order.id.clone(), order.version, WorkOrderInput::withdraw())
}

fn committed(outcome: WorkOrderOutcome) -> WorkOrderReceipt {
    match outcome {
        WorkOrderOutcome::Committed { receipt } => receipt,
        other => panic!("expected a commit, got {other:?}"),
    }
}

fn refusal(result: Result<WorkOrderOutcome, WorkOrderError>) -> WorkOrderRefusal {
    match result {
        Err(WorkOrderError::Refused(refusal)) => refusal,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// The order `id` as `service`'s actor reads it.
async fn read(service: &WorkGraphService, id: &WorkOrderId) -> WorkOrderRead {
    service.get_order(id).await.expect("the order")
}

async fn page(service: &WorkGraphService, filter: WorkOrderFilter) -> Vec<WorkOrderRead> {
    let (page, _) = service.orders_page(filter).await.expect("page");
    page
}

fn acceptance_of(order: &WorkOrderRead) -> WorkOrderInputRequest {
    WorkOrderInputRequest::new(order.id.clone(), order.version, WorkOrderInput::accept())
}

/// A value's wire form.
fn wire<T: serde::Serialize>(value: &T) -> serde_json::Value {
    serde_json::to_value(value).expect("wire form")
}

fn millis(at: DateTime<Utc>) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(at.timestamp_millis()).expect("a millisecond instant")
}

/// A full pending page can stand in for per-notice reads only for the
/// offers it actually contains. It carries the same caller-specific
/// projection and version. A later input still has to win that version.
#[tokio::test]
async fn full_pending_pages_replace_only_matching_gets_and_never_grant_a_decision() {
    let rig = Rig::new(RowFacts::default());
    let alice = rig.as_principal("alice");
    let bob = rig.as_principal("bob");
    let mut offered = std::collections::BTreeSet::new();
    for n in 0..3 {
        let item = rig
            .item_held_by(&principal("alice"), &format!("part {n}"))
            .await;
        let receipt = committed(
            alice
                .offer_order(
                    offer_to(&principal("bob"), &item),
                    key(&format!("offer-{n}")),
                )
                .await
                .expect("offer"),
        );
        assert!(offered.insert(receipt.order_id));
    }
    let pending = |service: WorkGraphService, args: serde_json::Value| async move {
        let answer =
            crate::handle_work_order_tools_call(&service, "workgraph_order_pending", &args)
                .await
                .expect("pending");
        serde_json::from_value::<crate::WorkOrderPageResult>(answer).expect("whole orders")
    };
    let args = serde_json::json!({"answer": "full", "limit": 2});
    assert!(
        pending(rig.as_principal("eve"), args.clone())
            .await
            .orders
            .is_empty()
    );
    let summary = crate::handle_work_order_tools_call(
        &bob,
        "workgraph_order_pending",
        &serde_json::json!({"limit": 2}),
    )
    .await
    .expect("short page");
    let first = pending(rig.as_principal("bob"), args).await;
    let rows = summary["rows"].as_array().expect("short rows");
    assert_eq!(rows.len(), first.orders.len());
    for (row, order) in rows.iter().zip(&first.orders) {
        assert_eq!(row["id"], wire(&order.id));
        assert_eq!(row["version"], order.version);
    }
    assert!(first.truncated);
    assert_eq!(first.orders.len(), 2);
    let next = pending(
        rig.as_principal("bob"),
        serde_json::json!({"answer": "full", "limit": 2, "cursor": first.next_cursor.expect("next")}),
    )
    .await;
    assert!(!next.truncated && next.next_cursor.is_none());
    assert_eq!(next.orders.len(), 1);
    let before = rig.ledger().await;
    for order in first.orders.iter().chain(&next.orders) {
        assert!(offered.remove(&order.id));
        let answer = crate::handle_work_order_tools_call(
            &bob,
            "workgraph_order_get",
            &serde_json::json!({"order_id": order.id}),
        )
        .await
        .expect("one offer");
        assert_eq!(answer["order"], wire(order));
    }
    assert!(offered.is_empty());
    assert_eq!(rig.ledger().await, before);

    let stale = &first.orders[0];
    committed(
        alice
            .order_input(withdrawal_of(stale), key("withdraw"))
            .await
            .expect("withdraw"),
    );
    let rejected = refusal(bob.order_input(acceptance_of(stale), key("late")).await);
    assert!(matches!(
        rejected,
        WorkOrderRefusal::StaleOrderVersion { .. }
    ));
    let current = &first.orders[1];
    let receipt = committed(
        bob.order_input(acceptance_of(current), key("take"))
            .await
            .expect("accept"),
    );
    assert_eq!(receipt.order_id, current.id);
    assert_eq!(
        read(&bob, &current.id).await.state,
        WorkOrderState::Accepted
    );
    assert_eq!(
        pending(bob, serde_json::json!({"answer":"full","limit":8}))
            .await
            .orders,
        next.orders
    );
}

#[tokio::test]
async fn a_read_is_made_for_its_reader_and_holds_no_other_party_s_key_or_digest() {
    let rig = Rig::new(RowFacts::default());
    let item = rig.item_held_by(&principal("alice"), "review").await;
    let alice = rig.as_principal("alice");
    let bob = rig.as_principal("bob");
    let offer = committed(
        alice
            .offer_order(offer_to(&principal("bob"), &item), key("offer-1"))
            .await
            .expect("offer"),
    );
    let seen_by_bob = read(&bob, &offer.order_id).await;
    let decline = committed(
        bob.order_input(decline_of(&seen_by_bob), key("decline-1"))
            .await
            .expect("decline"),
    );

    let for_alice = read(&alice, &offer.order_id).await;
    let for_bob = read(&bob, &offer.order_id).await;
    let stored = rig.stored_orders().await.remove(0);

    // Each reader has the key and digest of its own input and not of the
    // other's; the stored record has both.
    let identity = |read: &WorkOrderRead, step| {
        read.decision(step)
            .and_then(|decision| decision.identity.clone())
    };
    assert_eq!(
        identity(&for_alice, WorkOrderStep::Offer),
        Some(offer.identity.clone())
    );
    assert_eq!(identity(&for_alice, WorkOrderStep::Decision), None);
    assert_eq!(identity(&for_bob, WorkOrderStep::Offer), None);
    assert_eq!(
        identity(&for_bob, WorkOrderStep::Decision),
        Some(decline.identity.clone())
    );
    for step in [WorkOrderStep::Offer, WorkOrderStep::Decision] {
        assert!(
            stored
                .decision(step)
                .is_some_and(|decision| decision.identity.is_some())
        );
    }

    // Nothing of the other party's key or digest is anywhere in a read's
    // wire form; a page is made of the same reads.
    let text = wire(&for_bob).to_string();
    assert!(!text.contains(offer.identity.key.as_str()));
    assert!(!text.contains(&offer.identity.request_digest));
    assert!(text.contains(decline.identity.key.as_str()));
    assert_eq!(
        page(&bob, WorkOrderFilter::default()).await,
        vec![for_bob.clone()]
    );

    // A read has the record's own wire form: the record, without the other
    // party's identity, and with how it stood. It is a shape of its own all
    // the same: no field of it is the record.
    let mut expected = wire(&stored);
    expected["decisions"][0]
        .as_object_mut()
        .expect("the offer's decision")
        .remove("identity");
    expected["standing"] = serde_json::json!("current");
    assert_eq!(wire(&for_bob), expected);
    let mut expected = wire(&stored);
    expected["decisions"][1]
        .as_object_mut()
        .expect("the decline's decision")
        .remove("identity");
    expected["standing"] = serde_json::json!("current");
    assert_eq!(wire(&for_alice), expected);
}

#[tokio::test]
async fn whatever_is_wrong_on_a_member_s_side_is_the_one_refusal_and_writes_nothing() {
    let reviewer = member("reviewer");
    let wrong: Vec<(&str, Option<WorkMemberSeat>, WorkOfferApplyFact)> = vec![
        (
            "no seat, not declared",
            None,
            WorkOfferApplyFact::NotDeclared,
        ),
        ("no seat, not applied", None, WorkOfferApplyFact::NotApplied),
        (
            "no seat, an apply stands",
            None,
            WorkOfferApplyFact::AppliedInThisLoad(seat(1)),
        ),
        (
            "seated, not applied",
            Some(seat(1)),
            WorkOfferApplyFact::NotApplied,
        ),
        (
            "seated, applied to another seat",
            Some(seat(1)),
            WorkOfferApplyFact::AppliedInThisLoad(seat(2)),
        ),
    ];
    let mut answers = Vec::new();
    for (case, member_seat, apply) in wrong {
        let rig = Rig::new(
            RowFacts::default()
                .with_member(&reviewer, member_seat)
                .with_apply(&reviewer, apply),
        );
        let item = rig.item_held_by(&principal("alice"), "review").await;
        let alice = rig.as_principal("alice");
        let answer = refusal(
            alice
                .offer_order(offer_to(&reviewer, &item), key("offer-1"))
                .await,
        );
        assert_eq!(answer, WorkOrderRefusal::AuthorityNotLive, "{case}");
        // Both questions were asked whatever the first answer was.
        assert_eq!(rig.facts.asked().len(), 2, "{case}");
        // Nothing was written: no order, no ledger entry, and no key (a
        // read by the offerer finds nothing either).
        assert!(rig.stored_orders().await.is_empty(), "{case}");
        assert!(rig.ledger().await.is_empty(), "{case}");
        assert!(
            page(&alice, WorkOrderFilter::default()).await.is_empty(),
            "{case}"
        );
        // The same key again is answered the same: it was not recorded.
        let again = refusal(
            alice
                .offer_order(offer_to(&reviewer, &item), key("offer-1"))
                .await,
        );
        assert_eq!(again, answer, "{case}");
        answers.push(serde_json::to_string(&answer).expect("refusal wire form"));
    }
    // One value on the wire, whatever was wrong.
    answers.dedup();
    assert_eq!(
        answers,
        vec![r#"{"code":"authority_not_live"}"#.to_string()]
    );
}

#[tokio::test]
async fn a_seated_member_no_declaration_names_is_offered_work_by_an_offerer_of_this_graph() {
    let helper = member("helper");
    let rig = Rig::new(
        RowFacts::default()
            .with_member(&helper, Some(seat(4)))
            .with_apply(&helper, WorkOfferApplyFact::NotDeclared),
    );
    let item = rig.item_held_by(&principal("alice"), "review").await;
    let receipt = committed(
        rig.as_principal("alice")
            .offer_order(offer_to(&helper, &item), key("offer-1"))
            .await
            .expect("offer"),
    );
    let seated = rig.bound(WorkActor::mob_member(helper.clone(), seat(4)).expect("the seat"));
    assert_eq!(
        read(&seated, &receipt.order_id).await.acceptor.seat(),
        Some(seat(4))
    );
    // "Not declared" is an answer, held like any other: a declaration
    // that comes to name the member between the answer and the commit
    // admits nothing.
    let other = rig.item_held_by(&principal("alice"), "second").await;
    let facts = rig.facts.clone();
    let named = helper.clone();
    rig.facts.between_answer_and_commit(Box::pin(async move {
        facts.apply(&named, WorkOfferApplyFact::NotApplied);
    }));
    assert_eq!(
        refusal(
            rig.as_principal("alice")
                .offer_order(offer_to(&helper, &other), key("offer-2"))
                .await
        ),
        WorkOrderRefusal::AuthorityNotLive
    );
    assert_eq!(rig.ledger().await.len(), 1);
}

#[tokio::test]
async fn without_host_answers_two_principals_are_served_and_a_member_is_the_one_value() {
    let rig = Rig::new(RowFacts::default());
    let item = rig.item_held_by(&principal("alice"), "review").await;
    let no_host = rig.unbound().bound_to(principal_actor("alice"));

    // A member as acceptor, seated or not as the host would have it: the
    // one value, and no other code for a caller.
    let to_member = refusal(
        no_host
            .offer_order(offer_to(&member("reviewer"), &item), key("offer-1"))
            .await,
    );
    assert_eq!(to_member, WorkOrderRefusal::AuthorityNotLive);
    assert_eq!(
        wire(&to_member),
        serde_json::json!({"code": "authority_not_live"})
    );
    // A member as offerer: nothing stands behind it either.
    let held_by_member = rig.item_held_by(&member("liaison"), "the report").await;
    assert_eq!(
        refusal(
            rig.unbound()
                .bound_to(WorkActor::mob_member(member("liaison"), seat(1)).expect("member"))
                .offer_order(offer_to(&principal("bob"), &held_by_member), key("offer-2"))
                .await
        ),
        WorkOrderRefusal::AuthorityNotLive
    );
    assert!(rig.stored_orders().await.is_empty());
    assert!(rig.ledger().await.is_empty());

    // Between two owners that are no mob members an offer reads no host
    // answer and needs none: it is served, and so is the rest of its life.
    let receipt = committed(
        no_host
            .offer_order(offer_to(&principal("bob"), &item), key("offer-1"))
            .await
            .expect("offer between principals"),
    );
    let bob = rig.unbound().bound_to(principal_actor("bob"));
    let order = read(&bob, &receipt.order_id).await;
    committed(
        bob.order_input(acceptance_of(&order), key("accept-1"))
            .await
            .expect("accept"),
    );
    assert_eq!(
        read(&no_host, &receipt.order_id).await.holder(),
        Some(principal_actor("bob").party())
    );
}

#[tokio::test]
async fn a_store_that_cannot_hold_refuses_before_the_host_is_asked_whatever_it_would_answer() {
    let reviewer = member("reviewer");
    let eligible = || {
        RowFacts::default()
            .with_member(&reviewer, Some(seat(1)))
            .with_apply(&reviewer, WorkOfferApplyFact::AppliedInThisLoad(seat(1)))
    };
    let mut answers = Vec::new();
    for facts in [
        eligible(),
        RowFacts::default(),
        RowFacts::default()
            .with_member(&reviewer, Some(seat(1)))
            .with_apply(&reviewer, WorkOfferApplyFact::NotApplied),
    ] {
        let rig = Rig {
            store: Arc::new(MemoryWorkGraphStore::refusing_order_step_holds()),
            facts: Arc::new(facts),
        };
        let item = rig.item_held_by(&principal("alice"), "review").await;
        let alice = rig.as_principal("alice");
        let answer = refusal(
            alice
                .offer_order(offer_to(&reviewer, &item), key("offer-1"))
                .await,
        );
        // The same answer for a member that would be admitted and for one
        // that would not, and the host was asked nothing.
        assert_eq!(answer, WorkOrderRefusal::AuthorityFenceUnsupported);
        assert!(rig.facts.asked().is_empty());
        assert!(rig.stored_orders().await.is_empty());
        answers.push(wire(&answer).to_string());

        // An offer that stands on no host answer is served on such a
        // store, and the host is asked nothing about it.
        committed(
            alice
                .offer_order(offer_to(&principal("bob"), &item), key("offer-1"))
                .await
                .expect("offer to a principal"),
        );
        assert!(rig.facts.asked().is_empty());

        // An offerer that stands on one is refused the same way, before it
        // is asked about, whoever it offers to.
        let liaison = member("liaison");
        let theirs = rig.item_held_by(&liaison, "the report").await;
        let as_liaison = rig.bound(WorkActor::mob_member(liaison, seat(3)).expect("liaison"));
        assert_eq!(
            refusal(
                as_liaison
                    .offer_order(offer_to(&principal("bob"), &theirs), key("offer-2"))
                    .await
            ),
            WorkOrderRefusal::AuthorityFenceUnsupported
        );
        assert!(rig.facts.asked().is_empty());
    }
    answers.dedup();
    assert_eq!(answers.len(), 1);
}

#[tokio::test]
async fn an_offer_whose_stated_time_has_run_out_already_is_no_offer() {
    let rig = Rig::new(RowFacts::default());
    let item = rig.item_held_by(&principal("alice"), "review").await;
    let alice = rig.as_principal("alice");
    let now = rig.store_time().await;
    for expires_at in [
        millis(now - chrono::Duration::hours(1)),
        millis(now - chrono::Duration::milliseconds(2)),
    ] {
        let answer = alice
            .offer_order(
                offer_to(&principal("bob"), &item)
                    .with_terms(WorkOrderTerms::default().with_offer_expires_at(expires_at)),
                key("offer-1"),
            )
            .await;
        assert!(
            matches!(
                answer,
                Err(WorkOrderError::Graph(WorkGraphError::InvalidInput(_)))
            ),
            "{answer:?}"
        );
    }
    assert!(rig.stored_orders().await.is_empty());
    assert!(rig.ledger().await.is_empty());
    assert!(rig.facts.asked().is_empty());
    // The key was not recorded: the same key with a time still ahead
    // commits.
    committed(
        alice
            .offer_order(
                offer_to(&principal("bob"), &item).with_terms(
                    WorkOrderTerms::default()
                        .with_offer_expires_at(millis(now + chrono::Duration::hours(1))),
                ),
                key("offer-1"),
            )
            .await
            .expect("offer"),
    );
}

#[tokio::test]
async fn a_run_out_offer_is_recorded_as_expired_by_whichever_party_s_input_finds_it() {
    // (the input, who makes it)
    for (input, by) in [("accept", "bob"), ("decline", "bob"), ("withdraw", "alice")] {
        let rig = Rig::new(RowFacts::default());
        let item = rig.item_held_by(&principal("alice"), "review").await;
        let alice = rig.as_principal("alice");
        // An hour ahead on the store's clock: the row passes it by moving
        // that clock, and waits for no wall clock.
        let expires_at = millis(rig.store_time().await + chrono::Duration::hours(1));
        let receipt = committed(
            alice
                .offer_order(
                    offer_to(&principal("bob"), &item)
                        .with_terms(WorkOrderTerms::default().with_offer_expires_at(expires_at)),
                    key("offer-1"),
                )
                .await
                .expect("offer"),
        );
        let party = rig.as_principal(by);
        let order = read(&party, &receipt.order_id).await;
        // Short of the instant the offer still stands, as a read says; past
        // it the offer has run out.
        rig.store
            .advance_time(expires_at - rig.store_time().await - chrono::Duration::seconds(5));
        assert_eq!(
            read(&party, &order.id).await.standing,
            WorkOrderStanding::Current,
            "{input}"
        );
        rig.store.advance_time(chrono::Duration::hours(1));
        let request = match input {
            "accept" => acceptance_of(&order),
            "decline" => decline_of(&order),
            _ => withdrawal_of(&order),
        };

        // A stranger's input records nothing.
        let stranger = refusal(
            rig.as_principal("carol")
                .order_input(request.clone(), key("c-1"))
                .await,
        );
        assert_eq!(
            stranger,
            WorkOrderRefusal::OrderNotFound {
                order_id: order.id.clone()
            },
            "{input}"
        );
        assert_eq!(rig.ledger().await.len(), 1, "{input}");

        // The party's input finds the offer run out: it is told so, and
        // the same commit records the expiry as an act of no party.
        assert_eq!(
            refusal(party.order_input(request.clone(), key("k-1")).await),
            WorkOrderRefusal::OfferExpired {
                order_id: order.id.clone(),
                expired_at: expires_at,
            },
            "{input}"
        );
        let expired = read(&party, &order.id).await;
        assert_eq!(expired.state, WorkOrderState::Expired, "{input}");
        assert_eq!(expired.version, 2, "{input}");
        assert_eq!(expired.standing, WorkOrderStanding::Current, "{input}");
        let stored = rig.stored_orders().await.remove(0);
        let decision = stored
            .decision(WorkOrderStep::Decision)
            .expect("the expiry");
        assert_eq!(decision.input, WorkOrderInputKind::Expire, "{input}");
        assert_eq!(decision.actor, None, "{input}");
        assert_eq!(decision.identity, None, "{input}");
        assert_eq!(
            rig.ledger().await,
            vec![
                (WorkOrderEventKind::Offered, order.id.clone()),
                (WorkOrderEventKind::Expired, order.id.clone()),
            ],
            "{input}"
        );
        // The item was not touched, and the refused key was not recorded:
        // the same key again is answered from the order as it now is.
        assert_eq!(
            rig.store
                .get_item(REALM, &WorkNamespace::default(), &item.id)
                .await
                .expect("read item"),
            Some(item.clone()),
            "{input}"
        );
        assert_eq!(
            refusal(party.order_input(request, key("k-1")).await),
            WorkOrderRefusal::StaleOrderVersion {
                order_id: order.id.clone(),
                expected: 1,
                current: 2,
            },
            "{input}"
        );
    }
}

#[tokio::test]
async fn an_answer_taken_before_the_commit_is_not_what_admits() {
    let reviewer = member("reviewer");
    let admitting = || {
        RowFacts::default()
            .with_member(&reviewer, Some(seat(1)))
            .with_apply(&reviewer, WorkOfferApplyFact::AppliedInThisLoad(seat(1)))
    };

    // The apply is withdrawn, or the member is placed again, after the host
    // answered and before the commit: both answers admitted, and nothing
    // is written.
    for change in ["the apply is withdrawn", "the member is placed again"] {
        let rig = Rig::new(admitting());
        let item = rig.item_held_by(&principal("alice"), "review").await;
        let facts = rig.facts.clone();
        let key_of = reviewer.clone();
        rig.facts.between_answer_and_commit(Box::pin(async move {
            match change {
                "the apply is withdrawn" => facts.apply(&key_of, WorkOfferApplyFact::NotApplied),
                _ => facts.seat(&key_of, Some(seat(2))),
            }
        }));
        let alice = rig.as_principal("alice");
        assert_eq!(
            refusal(
                alice
                    .offer_order(offer_to(&reviewer, &item), key("offer-1"))
                    .await
            ),
            WorkOrderRefusal::AuthorityNotLive,
            "{change}"
        );
        assert!(rig.stored_orders().await.is_empty(), "{change}");
        assert!(rig.ledger().await.is_empty(), "{change}");
    }

    // A host that answers and holds nothing admits no offer to a member,
    // though both of its answers admit.
    let rig = Rig::new(RowFacts::default());
    let item = rig.item_held_by(&principal("alice"), "review").await;
    let answers_only: Arc<dyn WorkOrderHostFacts> = Arc::new(AnswersOnly(admitting()));
    let alice = rig
        .unbound()
        .bound_to(principal_actor("alice"))
        .with_order_host_facts(answers_only);
    assert_eq!(
        refusal(
            alice
                .offer_order(offer_to(&reviewer, &item), key("offer-1"))
                .await
        ),
        WorkOrderRefusal::AuthorityNotLive
    );
    assert!(rig.stored_orders().await.is_empty());
    // Its offers to an owner that is no member need no hold.
    committed(
        alice
            .offer_order(offer_to(&principal("bob"), &item), key("offer-1"))
            .await
            .expect("offer to a principal"),
    );
}

fn exchange() -> WorkExchangeId {
    WorkExchangeId::new("ops-to-research").expect("exchange id")
}

fn other_side() -> WorkCounterpartPartyRef {
    WorkCounterpartPartyRef::new("their-liaison").expect("party ref")
}

#[tokio::test]
async fn an_exchange_s_generation_that_moves_before_the_commit_admits_nothing() {
    let to_the_other_side = || {
        OfferWorkOrderRequest::assign(
            WorkOrderDesignation::counterpart(exchange(), other_side()),
            ProposedWorkItem::new("look into the report"),
        )
    };

    // The declaration stands at generation 4 through the commit: admitted,
    // pinned to that generation.
    let rig = Rig::new(RowFacts::default());
    rig.facts.exchange(&exchange(), Some(4));
    let alice = rig.as_principal("alice");
    let receipt = committed(
        alice
            .offer_order(to_the_other_side(), key("offer-1"))
            .await
            .expect("offer"),
    );
    assert_eq!(
        read(&alice, &receipt.order_id)
            .await
            .acceptor
            .exchange_generation(),
        Some(4)
    );

    // It is declared again, or withdrawn, after the host answered and
    // before the commit: nothing is written.
    for moved_to in [Some(5), None] {
        let rig = Rig::new(RowFacts::default());
        rig.facts.exchange(&exchange(), Some(4));
        let facts = rig.facts.clone();
        rig.facts.after_answer(
            "exchange",
            Box::pin(async move { facts.exchange(&exchange(), moved_to) }),
        );
        assert_eq!(
            refusal(
                rig.as_principal("alice")
                    .offer_order(to_the_other_side(), key("offer-1"))
                    .await
            ),
            WorkOrderRefusal::AuthorityNotLive,
            "{moved_to:?}"
        );
        assert!(rig.stored_orders().await.is_empty(), "{moved_to:?}");
        assert!(rig.ledger().await.is_empty(), "{moved_to:?}");
    }
}

/// The host is told WHO uses an exchange: the offerer as it is pinned, its
/// seat included, and the party on the other side. A declaration that names
/// the members that may offer under it is checked for this offerer, and a
/// member it does not name gets the one refusal.
#[tokio::test]
async fn an_offer_to_the_other_side_is_admitted_only_for_an_offerer_the_declaration_names() {
    let liaison = member("liaison");
    let clerk = member("clerk");
    let liaison_actor = WorkActor::mob_member(liaison.clone(), seat(3)).expect("member");
    let clerk_actor = WorkActor::mob_member(clerk.clone(), seat(1)).expect("member");
    let rig = Rig::new(
        RowFacts::default()
            .with_member(&liaison, Some(seat(3)))
            .with_member(&clerk, Some(seat(1))),
    );
    rig.facts.exchange(&exchange(), Some(4));
    // The declaration names the liaison, in the seat it sits in, as the one
    // member that may offer under it.
    rig.facts
        .declare_users(&exchange(), vec![liaison_actor.party().clone()]);
    let to_the_other_side = || {
        OfferWorkOrderRequest::assign(
            WorkOrderDesignation::counterpart(exchange(), other_side()),
            ProposedWorkItem::new("look into the report"),
        )
    };

    // A member the declaration does not name: the one refusal, nothing
    // written, and the host was asked about the exchange for THAT member.
    assert_eq!(
        refusal(
            rig.bound(clerk_actor.clone())
                .offer_order(to_the_other_side(), key("offer-1"))
                .await
        ),
        WorkOrderRefusal::AuthorityNotLive
    );
    assert!(rig.stored_orders().await.is_empty());
    assert!(rig.ledger().await.is_empty());
    assert_eq!(
        rig.facts.uses_asked(),
        vec![(Some(clerk_actor.party().clone()), other_side())]
    );
    assert!(rig.facts.uses_held().is_empty(), "no commit was tried");

    // The named member in another seat than the declaration admits is
    // another party: the seat is part of what the host is told.
    rig.facts.seat(&liaison, Some(seat(4)));
    let liaison_placed_again = WorkActor::mob_member(liaison.clone(), seat(4)).expect("member");
    assert_eq!(
        refusal(
            rig.bound(liaison_placed_again.clone())
                .offer_order(to_the_other_side(), key("offer-1"))
                .await
        ),
        WorkOrderRefusal::AuthorityNotLive
    );
    assert!(rig.stored_orders().await.is_empty());
    assert_eq!(
        rig.facts.uses_asked().last(),
        Some(&(Some(liaison_placed_again.party().clone()), other_side()))
    );
    rig.facts.seat(&liaison, Some(seat(3)));

    // The declared offerer: admitted, pinned to the declaration's
    // generation, and the hold was handed the very use the host answered.
    let liaison_service = rig.bound(liaison_actor.clone());
    let receipt = committed(
        liaison_service
            .offer_order(to_the_other_side(), key("offer-1"))
            .await
            .expect("the declared offerer offers"),
    );
    assert_eq!(
        read(&liaison_service, &receipt.order_id)
            .await
            .acceptor
            .exchange_generation(),
        Some(4)
    );
    let declared_use = (Some(liaison_actor.party().clone()), other_side());
    assert_eq!(rig.facts.uses_asked().last(), Some(&declared_use));
    assert_eq!(rig.facts.uses_held(), vec![declared_use]);
}

/// The hold asks the same question again, for the same asker: a
/// declaration that stops naming the offerer after the host answered and
/// before the commit admits nothing, though its generation did not move.
#[tokio::test]
async fn a_declaration_that_stops_naming_the_offerer_before_the_commit_admits_nothing() {
    let liaison = member("liaison");
    let liaison_actor = WorkActor::mob_member(liaison.clone(), seat(3)).expect("member");
    let rig = Rig::new(RowFacts::default().with_member(&liaison, Some(seat(3))));
    rig.facts.exchange(&exchange(), Some(4));
    rig.facts
        .declare_users(&exchange(), vec![liaison_actor.party().clone()]);
    let facts = rig.facts.clone();
    rig.facts.after_answer(
        "exchange",
        Box::pin(async move { facts.declare_users(&exchange(), Vec::new()) }),
    );

    assert_eq!(
        refusal(
            rig.bound(liaison_actor.clone())
                .offer_order(
                    OfferWorkOrderRequest::assign(
                        WorkOrderDesignation::counterpart(exchange(), other_side()),
                        ProposedWorkItem::new("look into the report"),
                    ),
                    key("offer-1"),
                )
                .await
        ),
        WorkOrderRefusal::AuthorityNotLive
    );
    assert!(rig.stored_orders().await.is_empty());
    assert!(rig.ledger().await.is_empty());
    // The generation stood; what changed is who the declaration names, and
    // the hold was asked for the same offerer.
    assert_eq!(rig.facts.generation_now(&exchange()), Some(4));
    assert_eq!(
        rig.facts.uses_held(),
        vec![(Some(liaison_actor.party().clone()), other_side())]
    );
}

/// The other side's offer to an owner of this graph that is no mob member:
/// nothing but the exchange is asked about such an offer, so the host is
/// told WHICH owner uses it. A declaration that names the owners the other
/// side may offer to refuses every other one, and the hold asks the same
/// question again for the same owner.
#[tokio::test]
async fn the_other_side_offers_to_an_owner_that_is_no_member_only_where_the_declaration_names_it() {
    let alice = principal("alice");
    let bob = principal("bob");
    let alice_party = WorkOrderParty::local(alice.clone()).expect("party");
    let bob_party = WorkOrderParty::local(bob.clone()).expect("party");
    let rig = Rig::new(RowFacts::default());
    rig.facts.exchange(&exchange(), Some(4));
    rig.facts
        .declare_users(&exchange(), vec![alice_party.clone()]);
    let other = rig.bound(WorkActor::counterpart(exchange(), 4, other_side()));
    let offer_to = |owner: &WorkOwnerKey| {
        OfferWorkOrderRequest::assign(
            WorkOrderDesignation::local(owner.clone()),
            ProposedWorkItem::new("look into the report"),
        )
        .with_counterpart_order(WorkCounterpartOrderRef::new("their-order-1").expect("order ref"))
    };

    // An owner the declaration does not name: the one refusal, nothing
    // written, and the host was asked about the exchange for THAT owner.
    assert_eq!(
        refusal(other.offer_order(offer_to(&bob), key("in-1")).await),
        WorkOrderRefusal::AuthorityNotLive
    );
    assert!(rig.stored_orders().await.is_empty());
    assert!(rig.ledger().await.is_empty());
    assert_eq!(
        rig.facts.uses_asked(),
        vec![(Some(bob_party), other_side())]
    );
    assert!(rig.facts.uses_held().is_empty(), "no commit was tried");

    // The declaration stops naming the owner after the host answered and
    // before the commit: the hold asks for the same owner and admits
    // nothing.
    let facts = rig.facts.clone();
    rig.facts.after_answer(
        "exchange",
        Box::pin(async move { facts.declare_users(&exchange(), Vec::new()) }),
    );
    assert_eq!(
        refusal(other.offer_order(offer_to(&alice), key("in-1")).await),
        WorkOrderRefusal::AuthorityNotLive
    );
    assert!(rig.stored_orders().await.is_empty());
    assert_eq!(
        rig.facts.uses_held(),
        vec![(Some(alice_party.clone()), other_side())]
    );
    rig.facts
        .declare_users(&exchange(), vec![alice_party.clone()]);

    // The owner the declaration names: admitted, on the use the host
    // answered and the hold held, and it is that owner's to accept.
    let receipt = committed(
        other
            .offer_order(offer_to(&alice), key("in-1"))
            .await
            .expect("the other side offers to a named owner"),
    );
    let named_use = (Some(alice_party), other_side());
    assert_eq!(rig.facts.uses_asked().last(), Some(&named_use));
    assert_eq!(rig.facts.uses_held().last(), Some(&named_use));
    let pending = read(&rig.as_principal("alice"), &receipt.order_id).await;
    assert_eq!(pending.state, WorkOrderState::Offered);
    assert_eq!(pending.acceptor.owner_key(), Some(&alice));
}

#[tokio::test]
async fn an_offerer_that_no_longer_stands_at_the_commit_writes_nothing() {
    let liaison = member("liaison");

    // A mob member offers to an owner that is no mob member: the offer
    // stands on the offerer's placement alone, and that is held.
    let rig = Rig::new(RowFacts::default().with_member(&liaison, Some(seat(3))));
    let item = rig.item_held_by(&liaison, "the report").await;
    let as_liaison =
        || rig.bound(WorkActor::mob_member(liaison.clone(), seat(3)).expect("liaison"));
    let facts = rig.facts.clone();
    let placed_again = liaison.clone();
    rig.facts.after_answer(
        "seat",
        Box::pin(async move { facts.seat(&placed_again, Some(seat(4))) }),
    );
    assert_eq!(
        refusal(
            as_liaison()
                .offer_order(offer_to(&principal("bob"), &item), key("offer-1"))
                .await
        ),
        WorkOrderRefusal::AuthorityNotLive
    );
    assert!(rig.stored_orders().await.is_empty());
    assert!(rig.ledger().await.is_empty());
    // Nothing was asked about the acceptor, which is no mob member: the
    // one question was about the offerer.
    assert_eq!(
        rig.facts.asked(),
        vec![format!("seat {}", liaison.canonical())]
    );
    // While it stands through the commit, the same key commits.
    rig.facts.seat(&liaison, Some(seat(3)));
    committed(
        as_liaison()
            .offer_order(offer_to(&principal("bob"), &item), key("offer-1"))
            .await
            .expect("offer"),
    );

    // The other side of an exchange offers to an eligible member: its
    // declaration is declared again after it was asked about.
    let reviewer = member("reviewer");
    let rig = Rig::new(
        RowFacts::default()
            .with_member(&reviewer, Some(seat(1)))
            .with_apply(&reviewer, WorkOfferApplyFact::AppliedInThisLoad(seat(1))),
    );
    rig.facts.exchange(&exchange(), Some(4));
    let counterpart = || rig.bound(WorkActor::counterpart(exchange(), 4, other_side()));
    let request = || {
        OfferWorkOrderRequest::assign(
            WorkOrderDesignation::local(reviewer.clone()),
            ProposedWorkItem::new("look into the report"),
        )
    };
    let facts = rig.facts.clone();
    rig.facts.after_answer(
        "exchange",
        Box::pin(async move { facts.exchange(&exchange(), Some(5)) }),
    );
    assert_eq!(
        refusal(counterpart().offer_order(request(), key("offer-1")).await),
        WorkOrderRefusal::AuthorityNotLive
    );
    assert!(rig.stored_orders().await.is_empty());
    rig.facts.exchange(&exchange(), Some(4));
    committed(
        counterpart()
            .offer_order(request(), key("offer-1"))
            .await
            .expect("offer"),
    );
}

#[tokio::test]
async fn an_item_written_between_the_offerer_s_checks_and_the_commit_admits_nothing() {
    let reviewer = member("reviewer");
    let rig = Rig::new(
        RowFacts::default()
            .with_member(&reviewer, Some(seat(1)))
            .with_apply(&reviewer, WorkOfferApplyFact::AppliedInThisLoad(seat(1))),
    );
    let item = rig.item_held_by(&principal("alice"), "review").await;
    // The offerer gives the claim back after its checks passed.
    let release = rig.unbound();
    let released = item.clone();
    rig.facts.between_answer_and_commit(Box::pin(async move {
        release
            .release(ReleaseWorkItemRequest {
                id: released.id,
                realm_id: None,
                namespace: None,
                expected_revision: released.revision,
            })
            .await
            .expect("release");
    }));
    let answer = refusal(
        rig.as_principal("alice")
            .offer_order(offer_to(&reviewer, &item), key("offer-1"))
            .await,
    );
    assert!(
        matches!(
            &answer,
            WorkOrderRefusal::ItemRevisionMoved { item_id, pinned, current }
                if item_id == &item.id && *pinned == item.revision && *current == item.revision + 1
        ),
        "{answer:?}"
    );
    assert!(rig.stored_orders().await.is_empty());
    assert!(rig.ledger().await.is_empty());
}

#[tokio::test]
async fn a_refused_key_commits_once_the_cause_is_gone() {
    let reviewer = member("reviewer");
    // Seated, and a declaration names it, but no apply stands.
    let rig = Rig::new(
        RowFacts::default()
            .with_member(&reviewer, Some(seat(1)))
            .with_apply(&reviewer, WorkOfferApplyFact::NotApplied),
    );
    let item = rig.item_held_by(&principal("alice"), "review").await;
    let alice = rig.as_principal("alice");
    let request = offer_to(&reviewer, &item);
    assert_eq!(
        refusal(alice.offer_order(request.clone(), key("offer-1")).await),
        WorkOrderRefusal::AuthorityNotLive
    );

    // The operator applies; the same request under the same key commits,
    // as a first commit and not as a replay.
    rig.facts
        .apply(&reviewer, WorkOfferApplyFact::AppliedInThisLoad(seat(1)));
    let outcome = alice
        .offer_order(request, key("offer-1"))
        .await
        .expect("offer");
    assert!(matches!(outcome, WorkOrderOutcome::Committed { .. }));
    assert_eq!(rig.ledger().await.len(), 1);
}

/// The acceptors an offerer's own refusal must not depend on: a principal,
/// a member that would be admitted, a member with no seat, a member no
/// apply stands for.
fn acceptor_variants() -> Vec<(WorkOwnerKey, RowFacts)> {
    let admitted = member("admitted");
    let unseated = member("unseated");
    let unapplied = member("unapplied");
    vec![
        (principal("bob"), RowFacts::default()),
        (
            admitted.clone(),
            RowFacts::default()
                .with_member(&admitted, Some(seat(1)))
                .with_apply(&admitted, WorkOfferApplyFact::AppliedInThisLoad(seat(1))),
        ),
        (
            unseated.clone(),
            RowFacts::default().with_apply(&unseated, WorkOfferApplyFact::NotDeclared),
        ),
        (
            unapplied.clone(),
            RowFacts::default()
                .with_member(&unapplied, Some(seat(1)))
                .with_apply(&unapplied, WorkOfferApplyFact::NotApplied),
        ),
    ]
}

#[tokio::test]
async fn an_offerer_s_own_refusal_is_the_same_whatever_its_acceptor_and_asks_the_host_nothing() {
    // Each cause is a fact about the offerer's own request.
    let causes = [
        "not the claim holder",
        "no such item",
        "the claim's lease ran out",
        "the item is ended",
        "revision moved",
        "slot taken",
        "replaces an order that is not there",
        "replaces an order it was offered",
        "replaces an order that is no longer offered",
        "derived key",
    ];
    for cause in causes {
        let mut answers = Vec::new();
        for (acceptor, facts) in acceptor_variants() {
            let rig = Rig::new(facts);
            let alice = rig.as_principal("alice");
            let held = rig.item_held_by(&principal("alice"), "held").await;
            let foreign = rig.item_held_by(&principal("mallory"), "foreign").await;
            let transfer = |item_id: &WorkItemId, revision| {
                OfferWorkOrderRequest::transfer(
                    WorkOrderDesignation::local(acceptor.clone()),
                    item_id.clone(),
                    revision,
                )
            };
            let (request, input_key) = match cause {
                "not the claim holder" => (offer_to(&acceptor, &foreign), key("offer-x")),
                "no such item" => (
                    transfer(&WorkItemId::new("work_missing").expect("item id"), 1),
                    key("offer-x"),
                ),
                "the claim's lease ran out" => {
                    let leased = rig.unbound().create(create("leased")).await.expect("item");
                    let leased = rig
                        .unbound()
                        .claim(ClaimWorkItemRequest {
                            id: leased.id,
                            realm_id: None,
                            namespace: None,
                            expected_revision: leased.revision,
                            owner: WorkOwner::new(principal("alice")),
                            lease_seconds: None,
                            lease_expires_at: Some(
                                rig.store_time().await + chrono::Duration::hours(1),
                            ),
                        })
                        .await
                        .expect("claim with a lease");
                    rig.store.advance_time(chrono::Duration::hours(2));
                    // Its id differs between rigs; name the held item's id
                    // instead when comparing.
                    (offer_to(&acceptor, &leased), key("offer-x"))
                }
                "the item is ended" => {
                    let ended = rig
                        .unbound()
                        .close(CloseWorkItemRequest {
                            id: held.id.clone(),
                            realm_id: None,
                            namespace: None,
                            expected_revision: held.revision,
                            status: WorkStatus::Cancelled,
                        })
                        .await
                        .expect("close");
                    (offer_to(&acceptor, &ended), key("offer-x"))
                }
                "revision moved" => (transfer(&held.id, held.revision + 1), key("offer-x")),
                "slot taken" => {
                    // A pending order of alice's own on the item, to carol.
                    committed(
                        alice
                            .offer_order(offer_to(&principal("carol"), &held), key("first"))
                            .await
                            .expect("first offer"),
                    );
                    (offer_to(&acceptor, &held), key("offer-x"))
                }
                "replaces an order that is not there" => (
                    offer_to(&acceptor, &held).with_supersedes(WorkOrderId::generated()),
                    key("offer-x"),
                ),
                "replaces an order it was offered" => {
                    // mallory offers alice its item; alice holds another.
                    let theirs = committed(
                        rig.as_principal("mallory")
                            .offer_order(offer_to(&principal("alice"), &foreign), key("theirs"))
                            .await
                            .expect("an offer to alice"),
                    );
                    (
                        offer_to(&acceptor, &held).with_supersedes(theirs.order_id),
                        key("offer-x"),
                    )
                }
                "replaces an order that is no longer offered" => {
                    let first = committed(
                        alice
                            .offer_order(offer_to(&principal("carol"), &held), key("first"))
                            .await
                            .expect("first offer"),
                    );
                    let first = read(&alice, &first.order_id).await;
                    committed(
                        alice
                            .order_input(withdrawal_of(&first), key("withdraw"))
                            .await
                            .expect("withdraw"),
                    );
                    (
                        offer_to(&acceptor, &held).with_supersedes(first.id),
                        key("offer-x"),
                    )
                }
                "derived key" => (
                    offer_to(&acceptor, &held),
                    key("order-derived:sever-withdrawal:mine"),
                ),
                other => panic!("unknown cause {other}"),
            };
            let ledger_before = rig.ledger().await;
            let asked_before = rig.facts.asked();
            let offered_item = request.subject.item_id().cloned().expect("an item");
            let text = match alice.offer_order(request, input_key).await {
                Err(error) => format!("{error:?}"),
                Ok(outcome) => panic!("{cause}: admitted {outcome:?}"),
            };
            // The host was asked nothing about the acceptor.
            assert_eq!(rig.facts.asked(), asked_before, "{cause}");
            // Nothing was written.
            assert_eq!(rig.ledger().await, ledger_before, "{cause}");
            // The answer names nothing that differs between two rigs but
            // the ids the rig minted; take those out before comparing.
            let mut text = text.replace(offered_item.as_str(), "<item>");
            for order in rig.stored_orders().await {
                text = text.replace(order.id.as_str(), "<order>");
            }
            if cause == "replaces an order that is not there" {
                text = text.split("order_").next().expect("text").to_string();
            }
            answers.push(text);
        }
        answers.dedup();
        assert_eq!(answers.len(), 1, "{cause}: {answers:#?}");
    }
}

#[tokio::test]
async fn a_recorded_key_is_answered_only_to_the_caller_that_made_its_input() {
    let rig = Rig::new(RowFacts::default());
    let item = rig.item_held_by(&principal("alice"), "review").await;
    let alice = rig.as_principal("alice");
    let bob = rig.as_principal("bob");
    let request = offer_to(&principal("bob"), &item);
    let first = committed(
        alice
            .offer_order(request.clone(), key("k"))
            .await
            .expect("offer"),
    );
    let order = read(&bob, &first.order_id).await;

    // The caller that made the input: its first receipt for the same
    // request, a conflict naming its own order for another.
    assert_eq!(
        alice
            .offer_order(request.clone(), key("k"))
            .await
            .expect("replay"),
        WorkOrderOutcome::Replayed {
            receipt: first.clone()
        }
    );
    assert_eq!(
        alice
            .offer_order(
                request.with_terms(WorkOrderTerms::default().with_note("changed")),
                key("k")
            )
            .await
            .expect("conflict"),
        WorkOrderOutcome::Conflict {
            input_key: key("k"),
            order_id: first.order_id.clone(),
            step: WorkOrderStep::Offer,
        }
    );

    // A key is recorded per caller, so the same key text chosen by anyone
    // else is a new key there. A stranger is answered exactly as under any
    // other key, with any request, and so learns nothing of the input
    // alice recorded under it. Nothing is written.
    let carol = rig.as_principal("carol");
    for (under_alices_key, under_another) in [
        (
            carol.order_input(decline_of(&order), key("k")).await,
            carol.order_input(decline_of(&order), key("k-2")).await,
        ),
        (
            carol.order_input(withdrawal_of(&order), key("k")).await,
            carol.order_input(withdrawal_of(&order), key("k-2")).await,
        ),
        (
            carol
                .offer_order(offer_to(&principal("dave"), &item), key("k"))
                .await,
            carol
                .offer_order(offer_to(&principal("dave"), &item), key("k-2"))
                .await,
        ),
    ] {
        assert!(under_alices_key.is_err(), "{under_alices_key:?}");
        assert_eq!(
            format!("{under_alices_key:?}"),
            format!("{under_another:?}")
        );
    }
    assert_eq!(rig.ledger().await.len(), 1);

    // The order's other party decides under the same key text: its own
    // input, committed under its own key.
    let declined = committed(
        bob.order_input(decline_of(&order), key("k"))
            .await
            .expect("decline"),
    );
    assert_eq!(declined.identity.key, key("k"));
    assert_eq!(declined.step, WorkOrderStep::Decision);

    // Each caller's key still answers that caller's own input.
    assert_eq!(
        alice
            .offer_order(offer_to(&principal("bob"), &item), key("k"))
            .await
            .expect("alice's replay"),
        WorkOrderOutcome::Replayed { receipt: first }
    );
    assert_eq!(
        bob.order_input(decline_of(&order), key("k"))
            .await
            .expect("bob's replay"),
        WorkOrderOutcome::Replayed { receipt: declined }
    );
}

#[tokio::test]
async fn a_read_says_when_an_offer_has_run_out_and_records_nothing() {
    let rig = Rig::new(RowFacts::default());
    let item = rig.item_held_by(&principal("alice"), "review").await;
    let alice = rig.as_principal("alice");
    let bob = rig.as_principal("bob");
    let expires_at = millis(rig.store_time().await + chrono::Duration::hours(1));
    let receipt = committed(
        alice
            .offer_order(
                offer_to(&principal("bob"), &item)
                    .with_terms(WorkOrderTerms::default().with_offer_expires_at(expires_at)),
                key("offer-1"),
            )
            .await
            .expect("offer"),
    );
    let fresh = bob.get_order(&receipt.order_id).await.expect("order");
    assert_eq!(fresh.standing, WorkOrderStanding::Current);
    rig.store.advance_time(chrono::Duration::hours(2));

    let late = bob.get_order(&receipt.order_id).await.expect("order");
    assert_eq!(late.standing, WorkOrderStanding::OfferExpiredUnobserved);
    assert_eq!(late.state, WorkOrderState::Offered);
    // But for its standing the read is what it was.
    let mut as_fresh = late.clone();
    as_fresh.standing = WorkOrderStanding::Current;
    assert_eq!(as_fresh, fresh);
    let (listed, _) = bob
        .orders_page(WorkOrderFilter::default())
        .await
        .expect("page");
    assert_eq!(listed, vec![late]);
    assert_eq!(rig.ledger().await.len(), 1);
}

/// A host that calls the service from a task of a multi-thread runtime
/// needs each call's future to be `Send`.
#[tokio::test]
async fn every_call_of_the_order_service_can_run_on_another_thread() {
    fn sendable<T: Send>(value: T) -> T {
        value
    }
    let reviewer = member("reviewer");
    let rig = Rig::new(
        RowFacts::default()
            .with_member(&reviewer, Some(seat(1)))
            .with_apply(&reviewer, WorkOfferApplyFact::AppliedInThisLoad(seat(1))),
    );
    let item = rig.item_held_by(&principal("alice"), "review").await;
    let alice = rig.as_principal("alice");
    let receipt = committed(
        sendable(alice.offer_order(offer_to(&reviewer, &item), key("offer-1")))
            .await
            .expect("offer"),
    );
    let order = sendable(alice.get_order(&receipt.order_id))
        .await
        .expect("order");
    let (listed, _) = sendable(alice.orders_page(WorkOrderFilter::default()))
        .await
        .expect("page");
    assert_eq!(listed.len(), 1);
    committed(
        sendable(alice.order_input(withdrawal_of(&order), key("withdraw-1")))
            .await
            .expect("withdraw"),
    );
}

/// A host that mirrors the halves of an exchange is told of every committed
/// step of an order that exchange carries, the steps that stand on no host
/// answer included (a decline, an expiry that a commit observed), once
/// each, after the commit and outside the host's hold. A
/// replayed input, a refused one and an order of this graph alone tell it
/// nothing.
#[tokio::test]
async fn the_host_is_told_of_every_committed_step_of_an_order_an_exchange_carries() {
    let rig = Rig::new(RowFacts::default());
    rig.facts.exchange(&exchange(), Some(4));
    let alice = rig.as_principal("alice");
    let other = rig.bound(WorkActor::counterpart(exchange(), 4, other_side()));
    let told = || rig.facts.moved().len();
    let to_alice = |their_order: &str| {
        OfferWorkOrderRequest::assign(
            WorkOrderDesignation::local(principal("alice")),
            ProposedWorkItem::new("check the figures"),
        )
        .with_counterpart_order(WorkCounterpartOrderRef::new(their_order).expect("order ref"))
    };

    // A receiving half. Its offer runs the host's hold; the notice comes
    // after it.
    let offered = committed(
        other
            .offer_order(to_alice("their-order-1"), key("in-1"))
            .await
            .expect("the other side offers"),
    );
    assert_eq!(told(), 1);
    // The same offer again is a replay: nothing was committed.
    assert!(matches!(
        other
            .offer_order(to_alice("their-order-1"), key("in-1"))
            .await
            .expect("the repeat"),
        WorkOrderOutcome::Replayed { .. }
    ));
    assert_eq!(told(), 1);
    // The acceptor's decline stands on no host answer and runs no hold:
    // the host is told all the same.
    let pending = read(&alice, &offered.order_id).await;
    committed(
        alice
            .order_input(decline_of(&pending), key("decline-1"))
            .await
            .expect("alice declines"),
    );
    assert_eq!(told(), 2);
    // A refused input commits nothing.
    refusal(
        alice
            .order_input(decline_of(&pending), key("decline-2"))
            .await,
    );
    assert_eq!(told(), 2);

    // A sending half: offered, then declined by the other side.
    let sent = committed(
        alice
            .offer_order(
                OfferWorkOrderRequest::assign(
                    WorkOrderDesignation::counterpart(exchange(), other_side()),
                    ProposedWorkItem::new("look into the report"),
                ),
                key("out-1"),
            )
            .await
            .expect("alice offers to the other side"),
    );
    assert_eq!(told(), 3);
    let theirs = read(&other, &sent.order_id).await;
    committed(
        other
            .order_input(decline_of(&theirs), key("decline-out-1"))
            .await
            .expect("the other side declines"),
    );
    assert_eq!(told(), 4);

    // A receiving half whose time runs out: the acceptor's late input is
    // refused, and the expiry it met is recorded as an act of no party.
    // The host is told of that step.
    let expires_at = millis(rig.store_time().await + chrono::Duration::hours(1));
    let timed = committed(
        other
            .offer_order(
                to_alice("their-order-2")
                    .with_terms(WorkOrderTerms::default().with_offer_expires_at(expires_at)),
                key("in-2"),
            )
            .await
            .expect("the other side offers with a time"),
    );
    assert_eq!(told(), 5);
    let pending = read(&alice, &timed.order_id).await;
    rig.store.advance_time(chrono::Duration::hours(2));
    assert!(matches!(
        refusal(
            alice
                .order_input(acceptance_of(&pending), key("accept-2"))
                .await
        ),
        WorkOrderRefusal::OfferExpired { .. }
    ));
    assert_eq!(
        read(&alice, &timed.order_id).await.state,
        WorkOrderState::Expired
    );
    assert_eq!(told(), 6);

    // An order of this graph alone moves without a word to the host.
    let item = rig.item_held_by(&principal("alice"), "the report").await;
    let local = committed(
        alice
            .offer_order(offer_to(&principal("bob"), &item), key("offer-1"))
            .await
            .expect("offer"),
    );
    let bob = rig.as_principal("bob");
    let pending = read(&bob, &local.order_id).await;
    committed(
        bob.order_input(decline_of(&pending), key("decline-3"))
            .await
            .expect("bob declines"),
    );
    assert_eq!(told(), 6);

    // Every notice named the exchange, and none came from inside a hold.
    assert!(
        rig.facts
            .moved()
            .iter()
            .all(|moved| moved == exchange().as_str())
    );
    assert!(!rig.facts.told_inside_a_hold());
}

fn to_the_other_side() -> OfferWorkOrderRequest {
    OfferWorkOrderRequest::assign(
        WorkOrderDesignation::counterpart(exchange(), other_side()),
        ProposedWorkItem::new("look into the report"),
    )
}

fn from_the_other_side(acceptor: &WorkOwnerKey, their_order: &str) -> OfferWorkOrderRequest {
    OfferWorkOrderRequest::assign(
        WorkOrderDesignation::local(acceptor.clone()),
        ProposedWorkItem::new("check the figures"),
    )
    .with_counterpart_order(WorkCounterpartOrderRef::new(their_order).expect("order ref"))
}

fn sever_at(order: &WorkOrderRead) -> WorkOrderInputRequest {
    WorkOrderInputRequest::new(order.id.clone(), order.version, WorkOrderInput::sever())
}

/// The exchange question names the side of the order the party of this
/// graph is on: an offer to the other side asks as the order's offerer,
/// the acceptance of work the other side offered asks as its acceptor, and
/// the hold is handed the same side back. A declaration that lets a member
/// use an exchange on one side admits nothing of that member on the other.
#[tokio::test]
async fn the_exchange_question_names_the_side_and_one_side_admits_nothing_for_the_other() {
    let liaison = member("liaison");
    let liaison_actor = WorkActor::mob_member(liaison.clone(), seat(3)).expect("member");
    let facts = || {
        RowFacts::default()
            .with_member(&member("liaison"), Some(seat(3)))
            .with_apply(
                &member("liaison"),
                WorkOfferApplyFact::AppliedInThisLoad(seat(3)),
            )
    };

    // The declaration lets the liaison OFFER under the exchange.
    let rig = Rig::new(facts());
    rig.facts.exchange(&exchange(), Some(4));
    rig.facts.declare_sides(
        &exchange(),
        vec![(
            liaison_actor.party().clone(),
            WorkExchangeLocalSide::Offerer,
        )],
    );
    let liaison_service = rig.bound(liaison_actor.clone());
    let other = rig.bound(WorkActor::counterpart(exchange(), 4, other_side()));
    committed(
        liaison_service
            .offer_order(to_the_other_side(), key("out-1"))
            .await
            .expect("the liaison offers to the other side"),
    );
    assert_eq!(
        rig.facts.sides_asked(),
        vec![WorkExchangeLocalSide::Offerer],
        "an offer to the other side asks as the offerer"
    );
    assert_eq!(rig.facts.sides_held(), vec![WorkExchangeLocalSide::Offerer]);
    // Work the other side offers the liaison: the question names the acceptor's
    // side, and the liaison's acceptance asks as the acceptor. Its standing as
    // an offerer admits nothing there.
    let received = committed(
        other
            .offer_order(from_the_other_side(&liaison, "their-order-1"), key("in-1"))
            .await
            .expect("the other side offers to the liaison"),
    );
    assert_eq!(
        rig.facts.sides_asked().last(),
        Some(&WorkExchangeLocalSide::Acceptor),
        "the other side's offer asks for the acceptor's side"
    );
    let pending = read(&liaison_service, &received.order_id).await;
    let orders = rig.stored_orders().await;
    let ledger = rig.ledger().await;
    assert_eq!(
        refusal(
            liaison_service
                .order_input(acceptance_of(&pending), key("accept-1"))
                .await
        ),
        WorkOrderRefusal::AuthorityNotLive
    );
    assert_eq!(
        rig.facts.sides_asked().last(),
        Some(&WorkExchangeLocalSide::Acceptor),
        "an acceptance asks as the acceptor"
    );
    assert_eq!(rig.stored_orders().await, orders, "nothing is written");
    assert_eq!(rig.ledger().await, ledger);

    // The other way round: the declaration lets the liaison ACCEPT under the
    // exchange. Its offer to the other side is refused and writes nothing;
    // its acceptance of work the other side offered is admitted, on the
    // acceptor's side, and the hold was handed that side.
    let rig = Rig::new(facts());
    rig.facts.exchange(&exchange(), Some(4));
    rig.facts.declare_sides(
        &exchange(),
        vec![(
            liaison_actor.party().clone(),
            WorkExchangeLocalSide::Acceptor,
        )],
    );
    let liaison_service = rig.bound(liaison_actor.clone());
    let other = rig.bound(WorkActor::counterpart(exchange(), 4, other_side()));
    assert_eq!(
        refusal(
            liaison_service
                .offer_order(to_the_other_side(), key("out-1"))
                .await
        ),
        WorkOrderRefusal::AuthorityNotLive
    );
    assert!(rig.stored_orders().await.is_empty());
    assert!(rig.ledger().await.is_empty());
    assert_eq!(
        rig.facts.sides_asked(),
        vec![WorkExchangeLocalSide::Offerer]
    );
    assert!(rig.facts.sides_held().is_empty(), "no commit was tried");
    let received = committed(
        other
            .offer_order(from_the_other_side(&liaison, "their-order-1"), key("in-1"))
            .await
            .expect("the other side offers to the liaison"),
    );
    let pending = read(&liaison_service, &received.order_id).await;
    let accepted = committed(
        liaison_service
            .order_input(acceptance_of(&pending), key("accept-1"))
            .await
            .expect("the liaison accepts on the side the declaration lets it"),
    );
    assert_eq!(accepted.state, WorkOrderState::Accepted);
    assert_eq!(
        rig.facts.sides_held().last(),
        Some(&WorkExchangeLocalSide::Acceptor)
    );
    assert!(
        rig.facts
            .sides_held()
            .iter()
            .all(|side| *side == WorkExchangeLocalSide::Acceptor),
        "every hold of this graph's uses was on the acceptor's side"
    );
}

/// The exchange question names the half: the order's reference to the
/// other side's order, at the other side's offer, at the acceptance of the
/// half and in the hold of that acceptance. A host that answers no longer
/// for one half (it was written for an earlier seat of the member) refuses
/// the acceptance of THAT half, with nothing written, while the same member
/// in the same seat accepts another half of the same exchange. An offer to
/// the other side carries no reference.
#[tokio::test]
async fn the_exchange_question_names_the_half_and_a_half_the_host_answers_for_no_longer_is_not_held()
 {
    let liaison = member("liaison");
    let liaison_actor = WorkActor::mob_member(liaison.clone(), seat(3)).expect("member");
    let rig = Rig::new(
        RowFacts::default()
            .with_member(&liaison, Some(seat(3)))
            .with_apply(&liaison, WorkOfferApplyFact::AppliedInThisLoad(seat(3))),
    );
    rig.facts.exchange(&exchange(), Some(4));
    let liaison_service = rig.bound(liaison_actor.clone());
    let other = rig.bound(WorkActor::counterpart(exchange(), 4, other_side()));
    let earlier = WorkCounterpartOrderRef::new("their-order-1").expect("order ref");
    let current = WorkCounterpartOrderRef::new("their-order-2").expect("order ref");

    // Two halves the other side offers the liaison. Each offer names its own
    // reference to the host.
    let first = committed(
        other
            .offer_order(from_the_other_side(&liaison, "their-order-1"), key("in-1"))
            .await
            .expect("the other side offers the first half"),
    );
    let second = committed(
        other
            .offer_order(from_the_other_side(&liaison, "their-order-2"), key("in-2"))
            .await
            .expect("the other side offers the second half"),
    );
    assert_eq!(
        rig.facts.orders_asked(),
        vec![Some(earlier.clone()), Some(current.clone())]
    );
    assert_eq!(
        rig.facts.orders_held(),
        vec![Some(earlier.clone()), Some(current.clone())]
    );

    // The host answers for the first half no longer. The liaison, marked and
    // in its seat, is refused the acceptance of that half; nothing is
    // written, and the question named that half.
    rig.facts.half_is_stale(&earlier);
    let orders = rig.stored_orders().await;
    let ledger = rig.ledger().await;
    let held_before = rig.facts.orders_held().len();
    let pending = read(&liaison_service, &first.order_id).await;
    assert_eq!(
        refusal(
            liaison_service
                .order_input(acceptance_of(&pending), key("accept-1"))
                .await
        ),
        WorkOrderRefusal::AuthorityNotLive
    );
    assert_eq!(
        rig.facts.orders_asked().last(),
        Some(&Some(earlier.clone()))
    );
    assert_eq!(rig.stored_orders().await, orders, "nothing is written");
    assert_eq!(rig.ledger().await, ledger);
    assert_eq!(
        rig.facts.orders_held().len(),
        held_before,
        "no commit was tried"
    );

    // The other half of the same exchange, for the same member in the same
    // seat, is accepted: the question and the hold named that half.
    let pending = read(&liaison_service, &second.order_id).await;
    let accepted = committed(
        liaison_service
            .order_input(acceptance_of(&pending), key("accept-2"))
            .await
            .expect("the liaison accepts the half the host answers for"),
    );
    assert_eq!(accepted.state, WorkOrderState::Accepted);
    assert_eq!(
        rig.facts.orders_asked().last(),
        Some(&Some(current.clone()))
    );
    assert_eq!(rig.facts.orders_held().last(), Some(&Some(current)));

    // A half that goes stale between the host's answer and the commit is
    // not held either: the hold asks about the same half again.
    let third = committed(
        other
            .offer_order(from_the_other_side(&liaison, "their-order-3"), key("in-3"))
            .await
            .expect("the other side offers a third half"),
    );
    let pending = read(&liaison_service, &third.order_id).await;
    let facts = rig.facts.clone();
    rig.facts.after_answer(
        "exchange",
        Box::pin(async move {
            facts.half_is_stale(&WorkCounterpartOrderRef::new("their-order-3").expect("order ref"));
        }),
    );
    assert_eq!(
        refusal(
            liaison_service
                .order_input(acceptance_of(&pending), key("accept-3"))
                .await
        ),
        WorkOrderRefusal::AuthorityNotLive
    );
    assert_eq!(
        read(&liaison_service, &third.order_id).await.state,
        WorkOrderState::Offered
    );

    // An offer to the other side names no reference: only the other side
    // states one.
    committed(
        liaison_service
            .offer_order(to_the_other_side(), key("out-1"))
            .await
            .expect("the liaison offers to the other side"),
    );
    assert_eq!(rig.facts.orders_asked().last(), Some(&None));
    assert_eq!(rig.facts.orders_held().last(), Some(&None));
}

/// A host answers, with the generation of an exchange, the seat a received
/// half was sent from, and the hold of the same input is handed that seat
/// back exactly as the host answered it: the host keeps nothing between
/// its answer and its hold. The service compares nothing of it, stores it
/// nowhere and tells it to nobody: the order, its ledger and the reads of
/// both parties hold no word of the sender. A half whose sender the host
/// did not answer, and an offer to the other side, hand back none.
#[tokio::test]
async fn the_seat_a_half_was_sent_from_is_handed_back_to_the_hold_as_answered_and_kept_nowhere_else()
 {
    let liaison = member("liaison");
    let liaison_actor = WorkActor::mob_member(liaison.clone(), seat(3)).expect("member");
    let rig = Rig::new(
        RowFacts::default()
            .with_member(&liaison, Some(seat(3)))
            .with_apply(&liaison, WorkOfferApplyFact::AppliedInThisLoad(seat(3))),
    );
    rig.facts.exchange(&exchange(), Some(4));
    let liaison_service = rig.bound(liaison_actor.clone());
    let other = rig.bound(WorkActor::counterpart(exchange(), 4, other_side()));
    let sender = member("their-sender");
    let stored = crate::WorkSendingSeat::new(
        sender.clone(),
        seat(7),
        crate::WorkSendingSeatRead::stored(2),
    );
    let loaded =
        crate::WorkSendingSeat::new(sender.clone(), seat(7), crate::WorkSendingSeatRead::Loaded);
    // The two readings are never equal, and only a stored one has a count.
    assert_ne!(stored, loaded);
    assert_eq!(stored.read.stored_at(), Some(2));
    assert_eq!(loaded.read.stored_at(), None);

    // Three halves the other side offers the liaison; the host states the
    // sender of the first and the third only after the offers.
    let mut halves = Vec::new();
    for (reference, input) in [
        ("their-order-1", "in-1"),
        ("their-order-2", "in-2"),
        ("their-order-3", "in-3"),
    ] {
        halves.push(committed(
            other
                .offer_order(from_the_other_side(&liaison, reference), key(input))
                .await
                .expect("the other side offers a half"),
        ));
    }
    let first_ref = WorkCounterpartOrderRef::new("their-order-1").expect("order ref");
    let third_ref = WorkCounterpartOrderRef::new("their-order-3").expect("order ref");
    rig.facts.half_is_sent_from(&first_ref, stored.clone());
    rig.facts.half_is_sent_from(&third_ref, loaded.clone());

    // The liaison accepts the first half: the hold is handed the host's own
    // value back, whole.
    let pending = read(&liaison_service, &halves[0].order_id).await;
    let accepted = committed(
        liaison_service
            .order_input(acceptance_of(&pending), key("accept-1"))
            .await
            .expect("the liaison accepts the half"),
    );
    assert_eq!(accepted.state, WorkOrderState::Accepted);
    assert_eq!(rig.facts.orders_held().last(), Some(&Some(first_ref)));
    assert_eq!(
        rig.facts.sendings_held().last(),
        Some(&Some(stored.clone()))
    );

    // A half whose sender the host did not answer hands back none.
    let pending = read(&liaison_service, &halves[1].order_id).await;
    committed(
        liaison_service
            .order_input(acceptance_of(&pending), key("accept-2"))
            .await
            .expect("the liaison accepts a half with no sender answered"),
    );
    assert_eq!(rig.facts.sendings_held().last(), Some(&None));

    // The value handed back is the one of the answer, not one read again:
    // a host that reads the sender otherwise between its answer and the
    // commit finds, in its hold, the seat it answered, and holds nothing.
    let pending = read(&liaison_service, &halves[2].order_id).await;
    let facts = rig.facts.clone();
    let moved = stored.clone();
    rig.facts.after_answer(
        "exchange",
        Box::pin(async move {
            facts.half_is_sent_from(
                &WorkCounterpartOrderRef::new("their-order-3").expect("order ref"),
                moved,
            );
        }),
    );
    assert_eq!(
        refusal(
            liaison_service
                .order_input(acceptance_of(&pending), key("accept-3"))
                .await
        ),
        WorkOrderRefusal::AuthorityNotLive
    );
    assert_eq!(
        rig.facts.sendings_held().last(),
        Some(&Some(loaded)),
        "the hold was handed the seat of the answer"
    );
    assert_eq!(
        read(&liaison_service, &halves[2].order_id).await.state,
        WorkOrderState::Offered
    );

    // An offer to the other side is no use of a received half.
    committed(
        liaison_service
            .offer_order(to_the_other_side(), key("out-1"))
            .await
            .expect("the liaison offers to the other side"),
    );
    assert_eq!(rig.facts.sendings_held().last(), Some(&None));

    // Nothing of the sender is kept or told: not in a stored order, not in
    // the ledger, and not in what either party reads.
    let name = sender.canonical();
    let kept = format!("{:?} {:?}", rig.stored_orders().await, rig.ledger().await);
    assert!(!kept.contains(&name), "the store holds the sender: {kept}");
    for service in [&liaison_service, &other] {
        let shown = format!("{:?}", read(service, &halves[0].order_id).await);
        assert!(!shown.contains(&name), "a read tells the sender: {shown}");
    }
}

/// A host that cannot READ what its answer about an exchange stands on says
/// "not known", and the input is answered with a refusal of its own, which
/// says to ask again: never with the refusal for a use that does not stand.
/// Nothing is written, no hold is tried, no key is recorded and the host is
/// told of no move; once the host can read, the same input under the same
/// key is admitted. It holds at every step that asks the question: an offer
/// to the other side, the other side's offer, the acceptance of that half,
/// and the other side's inputs on a sending half.
#[tokio::test]
async fn an_exchange_the_host_cannot_read_is_answered_ask_again_and_the_same_key_is_admitted_later()
{
    let rig = Rig::new(RowFacts::default());
    rig.facts.exchange(&exchange(), Some(4));
    let alice = rig.as_principal("alice");
    let other = rig.bound(WorkActor::counterpart(exchange(), 4, other_side()));

    // While the host cannot read, `attempt` is refused "not known" and
    // leaves the orders, the ledger, the holds and the notices as they were.
    async fn asked_again<Attempt, Answer>(rig: &Rig, step: &str, attempt: Attempt)
    where
        Attempt: Fn() -> Answer,
        Answer: Future<Output = Result<WorkOrderOutcome, WorkOrderError>>,
    {
        let orders = rig.stored_orders().await;
        let ledger = rig.ledger().await;
        let held = rig.facts.uses_held().len();
        let told = rig.facts.moved().len();
        rig.facts.cannot_read(&exchange(), true);
        assert_eq!(
            refusal(attempt().await),
            WorkOrderRefusal::AuthorityNotKnown,
            "{step}"
        );
        assert_eq!(
            rig.stored_orders().await,
            orders,
            "{step}: nothing is written"
        );
        assert_eq!(rig.ledger().await, ledger, "{step}");
        assert_eq!(
            rig.facts.uses_held().len(),
            held,
            "{step}: no hold was tried"
        );
        assert_eq!(rig.facts.moved().len(), told, "{step}: no move was told");
        rig.facts.cannot_read(&exchange(), false);
    }

    // An offer to the other side.
    asked_again(&rig, "an offer to the other side", || {
        alice.offer_order(to_the_other_side(), key("out-1"))
    })
    .await;
    let sent = committed(
        alice
            .offer_order(to_the_other_side(), key("out-1"))
            .await
            .expect("the same offer, under the same key, once the host can read"),
    );

    // The other side's offer.
    asked_again(&rig, "the other side's offer", || {
        other.offer_order(
            from_the_other_side(&principal("alice"), "their-order-1"),
            key("in-1"),
        )
    })
    .await;
    let received = committed(
        other
            .offer_order(
                from_the_other_side(&principal("alice"), "their-order-1"),
                key("in-1"),
            )
            .await
            .expect("the same offer, under the same key"),
    );

    // The acceptance of that half.
    let pending = read(&alice, &received.order_id).await;
    asked_again(&rig, "the acceptance of a receiving half", || {
        alice.order_input(acceptance_of(&pending), key("accept-1"))
    })
    .await;
    assert_eq!(
        read(&alice, &received.order_id).await.state,
        WorkOrderState::Offered,
        "the order stays offered"
    );
    committed(
        alice
            .order_input(acceptance_of(&pending), key("accept-1"))
            .await
            .expect("the same acceptance, under the same key"),
    );

    // The other side's inputs on a sending half: its acceptance, then its
    // sever of the half.
    let theirs = read(&other, &sent.order_id).await;
    asked_again(
        &rig,
        "the other side's acceptance of a sending half",
        || other.order_input(acceptance_of(&theirs), key("their-accept-1")),
    )
    .await;
    committed(
        other
            .order_input(acceptance_of(&theirs), key("their-accept-1"))
            .await
            .expect("the same acceptance, under the same key"),
    );
    let held = read(&other, &sent.order_id).await;
    asked_again(&rig, "the other side's sever of its sending half", || {
        other.order_input(sever_at(&held), key("their-sever-1"))
    })
    .await;
    committed(
        other
            .order_input(sever_at(&held), key("their-sever-1"))
            .await
            .expect("the same sever, under the same key"),
    );

    // "Not known" is not "not declared": a host that READ its declarations
    // and found none that admits the use refuses it, as before.
    rig.facts.exchange(&exchange(), None);
    assert_eq!(
        refusal(alice.offer_order(to_the_other_side(), key("out-2")).await),
        WorkOrderRefusal::AuthorityNotLive
    );
}

/// The other side ends its SENDING half where its holder's seat ended: the
/// order's acceptor on the other side severs it, under its own key, and the
/// half is severed with the cause the lifecycle machine names. Core cannot
/// check a seat in another graph; it takes that party's word as it takes its
/// decline or its closure, which end the same half.
///
/// Who may: that acceptor only, on an accepted half, at the order's
/// version, while the exchange stands at the generation the order pinned.
/// The offerer and an operator of this graph are told that the other side
/// decides. The repeat is a replay; a second sever finds an ended order.
/// No item of this graph is touched.
#[tokio::test]
async fn the_other_side_severs_its_sending_half_for_its_holder_s_ended_seat() {
    for graph in SeverGraph::both(RowFacts::default) {
        let on = graph.on;
        let alice = graph.as_principal("alice");
        let other = graph.bound(WorkActor::counterpart(exchange(), 4, other_side()));
        let offered = graph.offered_sending_half(&exchange()).await;

        // Only an accepted half: an offered one is the acceptor's to
        // decline.
        let pending = read(&other, &offered.order_id).await;
        let early = refusal(
            other
                .order_input(sever_at(&pending), key("their-sever-0"))
                .await,
        );
        assert!(
            matches!(
                early,
                WorkOrderRefusal::OrderStateMismatch {
                    state: WorkOrderState::Offered,
                    ..
                }
            ),
            "{on}: {early:?}"
        );
        let accepted = committed(
            other
                .order_input(acceptance_of(&pending), key("their-accept-1"))
                .await
                .expect("the other side accepts"),
        );
        assert_eq!(accepted.item, None, "{on}: no item of this graph");
        let held = read(&other, &offered.order_id).await;
        let orders = graph.stored_orders().await;
        let ledger = graph.ledger().await;

        // No party of this graph ends it.
        for (who, service) in [
            ("the offerer", graph.as_principal("alice")),
            ("an operator", graph.as_principal("ops").as_order_operator()),
        ] {
            assert_eq!(
                refusal(
                    service
                        .order_input(sever_at(&held), key("local-sever-1"))
                        .await
                ),
                WorkOrderRefusal::CounterpartDecides {
                    order_id: offered.order_id.clone()
                },
                "{on}: {who}"
            );
        }
        // Another version than the order's.
        let stale = refusal(
            other
                .order_input(
                    WorkOrderInputRequest::new(
                        held.id.clone(),
                        held.version - 1,
                        WorkOrderInput::sever(),
                    ),
                    key("their-sever-1"),
                )
                .await,
        );
        assert!(
            matches!(stale, WorkOrderRefusal::StaleOrderVersion { .. }),
            "{on}: {stale:?}"
        );
        // The exchange declared again: the party the order pinned stands
        // no longer.
        graph.facts.exchange(&exchange(), Some(5));
        assert_eq!(
            refusal(
                other
                    .order_input(sever_at(&held), key("their-sever-1"))
                    .await
            ),
            WorkOrderRefusal::AuthorityNotLive,
            "{on}"
        );
        graph.facts.exchange(&exchange(), Some(4));
        assert_eq!(
            graph.stored_orders().await,
            orders,
            "{on}: nothing is written"
        );
        assert_eq!(graph.ledger().await, ledger, "{on}");

        // The other side's sever.
        let severed = committed(
            other
                .order_input(sever_at(&held), key("their-sever-1"))
                .await
                .expect("the other side severs its half"),
        );
        assert_eq!(
            (
                severed.state,
                severed.order_version,
                severed.step,
                severed.input
            ),
            (
                WorkOrderState::Severed,
                3,
                WorkOrderStep::Closure,
                WorkOrderInputKind::Sever
            ),
            "{on}"
        );
        assert_eq!(severed.item, None, "{on}: no item of this graph");
        let as_offerer = read(&alice, &offered.order_id).await;
        assert_eq!(
            (as_offerer.state, as_offerer.version),
            (WorkOrderState::Severed, 3),
            "{on}"
        );
        assert_eq!(
            as_offerer.subject, held.subject,
            "{on}: the subject is as offered"
        );
        let end = as_offerer.decisions.last().expect("the sever's decision");
        assert_eq!(
            end.sever_cause,
            Some(WorkOrderSeverCause::PartySeatEnded),
            "{on}"
        );
        assert_eq!(
            end.actor.as_ref().map(|actor| &actor.party),
            Some(&as_offerer.acceptor),
            "{on}: the other side made it"
        );
        assert!(
            end.identity.is_none(),
            "{on}: its key is not the offerer's to read"
        );
        assert_eq!(
            graph.ledger().await.last(),
            Some(&(WorkOrderEventKind::Severed, offered.order_id.clone())),
            "{on}"
        );

        // The repeat is a replay; another sever finds the order ended.
        let orders = graph.stored_orders().await;
        let ledger = graph.ledger().await;
        match other
            .order_input(sever_at(&held), key("their-sever-1"))
            .await
            .expect("the repeat is answered")
        {
            WorkOrderOutcome::Replayed { receipt } => assert_eq!(receipt, severed, "{on}"),
            other => panic!("{on}: expected the first receipt again, got {other:?}"),
        }
        let ended = read(&other, &offered.order_id).await;
        let again = refusal(
            other
                .order_input(sever_at(&ended), key("their-sever-2"))
                .await,
        );
        assert!(
            matches!(
                again,
                WorkOrderRefusal::OrderStateMismatch {
                    state: WorkOrderState::Severed,
                    ..
                }
            ),
            "{on}: {again:?}"
        );
        assert_eq!(graph.stored_orders().await, orders, "{on}");
        assert_eq!(graph.ledger().await, ledger, "{on}");
    }
}

/// The rule of one mob holds for a RECEIVING half: where the holder's seat
/// ended, the accepted order is severed by an input of an operator of the
/// host, or of the order's offerer, which here is the other side. The cause
/// is the one the lifecycle machine names, and nothing is ended on the word
/// of a host that cannot tell. An operator's sever releases the item's claim
/// in the same commit; the other side's ends the order alone and the claim
/// stays. Nothing fires by itself: until that input the order stays accepted.
#[tokio::test]
async fn a_receiving_half_whose_holder_s_seat_ended_is_severed_by_an_operator_or_the_other_side() {
    let reviewer = member("reviewer");
    for asker in ["an operator of the host", "the other side, as the offerer"] {
        let rig = Rig::new(
            RowFacts::default()
                .with_member(&reviewer, Some(seat(1)))
                .with_apply(&reviewer, WorkOfferApplyFact::AppliedInThisLoad(seat(1))),
        );
        rig.facts.exchange(&exchange(), Some(4));
        let other = rig.bound(WorkActor::counterpart(exchange(), 4, other_side()));
        let holder = rig.bound(WorkActor::mob_member(reviewer.clone(), seat(1)).expect("member"));
        let offered = committed(
            other
                .offer_order(from_the_other_side(&reviewer, "their-order-1"), key("in-1"))
                .await
                .expect("the other side offers to the reviewer"),
        );
        let pending = read(&holder, &offered.order_id).await;
        let accepted = committed(
            holder
                .order_input(acceptance_of(&pending), key("accept-1"))
                .await
                .expect("the reviewer accepts"),
        );
        let made = accepted
            .item
            .clone()
            .expect("the accepted assignment made its item");
        let service = if asker == "an operator of the host" {
            rig.as_principal("ops").as_order_operator()
        } else {
            other.clone()
        };
        let order = read(&service, &accepted.order_id).await;
        assert_eq!(order.state, WorkOrderState::Accepted, "{asker}");

        // The host cannot tell that the seat ended: nothing is ended.
        assert_eq!(
            refusal(service.order_input(sever_at(&order), key("sever-1")).await),
            WorkOrderRefusal::AuthorityNotLive,
            "{asker}"
        );
        assert_eq!(
            read(&holder, &accepted.order_id).await.state,
            WorkOrderState::Accepted,
            "{asker}"
        );

        // The member is seated anew, and the host knows the seat the order
        // was accepted in to have ended.
        rig.facts.seat(&reviewer, Some(seat(2)));
        rig.facts.end_seat(&reviewer, seat(1));
        let severed = committed(
            service
                .order_input(sever_at(&order), key("sever-1"))
                .await
                .expect("the sever at the ended seat"),
        );
        assert_eq!(
            (
                severed.state,
                severed.order_version,
                severed.step,
                severed.input
            ),
            (
                WorkOrderState::Severed,
                3,
                WorkOrderStep::Closure,
                WorkOrderInputKind::Sever
            ),
            "{asker}"
        );
        let as_holder = read(&holder, &accepted.order_id).await;
        let end = as_holder.decisions.last().expect("the sever's decision");
        assert_eq!(
            end.sever_cause,
            Some(WorkOrderSeverCause::PartySeatEnded),
            "{asker}"
        );
        let item = rig
            .unbound()
            .get(None, None, made.item_id.clone())
            .await
            .expect("item");
        if asker == "an operator of the host" {
            assert!(
                item.claim.is_none(),
                "{asker}: the gone holder's claim is released"
            );
        } else {
            assert_eq!(
                item.claim.as_ref().map(|claim| &claim.owner.key),
                Some(&reviewer),
                "{asker}: the order alone ends, and the claim stays with its holder"
            );
        }
    }
}

/// A reason can state, as a typed cause, that the offer's time ran out: the
/// code a host uses when it mirrors the expiry of the other side's half. It
/// is a stated reason and nothing else. It is admitted for the party that
/// may decline and for no other; the order ends declined, by that party,
/// with no item act; the repeat is a replay and a later input finds the
/// order ended. The decline tool takes the code by its wire name and
/// refuses a code that is none.
#[tokio::test]
async fn a_decline_states_that_the_offer_s_time_ran_out_as_a_typed_cause_and_nothing_more() {
    let rig = Rig::new(RowFacts::default());
    rig.facts.exchange(&exchange(), Some(4));
    let alice = rig.as_principal("alice");
    let other = rig.bound(WorkActor::counterpart(exchange(), 4, other_side()));
    let ran_out = || {
        WorkOrderReason::new(WorkOrderReasonCode::OfferExpired)
            .with_note("the offer's time ran out before the other side accepted")
    };
    assert_eq!(WorkOrderReasonCode::OfferExpired.as_str(), "offer_expired");

    let sent = committed(
        alice
            .offer_order(to_the_other_side(), key("out-1"))
            .await
            .expect("alice offers to the other side"),
    );
    let theirs = read(&other, &sent.order_id).await;
    let decline = WorkOrderInputRequest::new(
        theirs.id.clone(),
        theirs.version,
        WorkOrderInput::decline(ran_out()),
    );

    // The offerer cannot decline its own offer, whatever reason it states.
    assert_eq!(
        refusal(alice.order_input(decline.clone(), key("mine-1")).await),
        WorkOrderRefusal::NotIntendedAcceptor
    );

    let declined = committed(
        other
            .order_input(decline.clone(), key("their-decline-1"))
            .await
            .expect("the other side declines"),
    );
    assert_eq!(
        (declined.state, declined.order_version, declined.input),
        (WorkOrderState::Declined, 2, WorkOrderInputKind::Decline)
    );
    assert_eq!(declined.item, None, "a decline acts on no item");
    let as_offerer = read(&alice, &sent.order_id).await;
    assert_eq!(as_offerer.state, WorkOrderState::Declined);
    let end = as_offerer.decisions.last().expect("the decline");
    assert_eq!(
        end.reason.as_ref().map(|reason| reason.code),
        Some(WorkOrderReasonCode::OfferExpired)
    );
    assert_eq!(wire(&end.reason)["code"], "offer_expired");
    assert_eq!(
        end.actor.as_ref().map(|actor| &actor.party),
        Some(&as_offerer.acceptor),
        "the decline is the acceptor's, as any decline"
    );

    // The repeat is a replay; a later input finds an ended order.
    let orders = rig.stored_orders().await;
    assert!(matches!(
        other
            .order_input(decline, key("their-decline-1"))
            .await
            .expect("the repeat"),
        WorkOrderOutcome::Replayed { .. }
    ));
    let ended = read(&other, &sent.order_id).await;
    let again = refusal(
        other
            .order_input(
                WorkOrderInputRequest::new(
                    ended.id.clone(),
                    ended.version,
                    WorkOrderInput::decline(ran_out()),
                ),
                key("their-decline-2"),
            )
            .await,
    );
    assert!(
        matches!(
            again,
            WorkOrderRefusal::OrderStateMismatch {
                state: WorkOrderState::Declined,
                ..
            }
        ),
        "{again:?}"
    );
    assert_eq!(rig.stored_orders().await, orders);

    // Through the decline tool: the code by its wire name is taken, and a
    // code that is none is refused as malformed, with nothing written.
    let item = rig.item_held_by(&principal("alice"), "the report").await;
    let local = committed(
        alice
            .offer_order(offer_to(&principal("bob"), &item), key("offer-1"))
            .await
            .expect("offer"),
    );
    let bob = rig.as_principal("bob");
    let call = |code: &str, input_key: &str| {
        serde_json::json!({
            "order_id": local.order_id,
            "expected_version": 1,
            "reason": { "code": code },
            "input_key": input_key,
        })
    };
    let unknown = crate::handle_work_order_tools_call(
        &bob,
        "workgraph_order_decline",
        &call("ran_out_somehow", "tool-1"),
    )
    .await;
    assert!(
        matches!(unknown, Err(crate::WorkOrderToolError::Tool(_))),
        "{unknown:?}"
    );
    assert_eq!(
        read(&bob, &local.order_id).await.state,
        WorkOrderState::Offered
    );
    crate::handle_work_order_tools_call(
        &bob,
        "workgraph_order_decline",
        &call("offer_expired", "tool-1"),
    )
    .await
    .expect("the decline tool takes the code");
    let by_tool = read(&alice, &local.order_id).await;
    assert_eq!(by_tool.state, WorkOrderState::Declined);
    assert_eq!(
        by_tool
            .decisions
            .last()
            .and_then(|decision| decision.reason.as_ref())
            .map(|reason| reason.code),
        Some(WorkOrderReasonCode::OfferExpired)
    );
    let item_after = rig
        .unbound()
        .get(None, None, item.id.clone())
        .await
        .expect("item");
    assert_eq!(item_after, item, "a decline leaves the item as it was");
}

/// A second exchange the host declares, for the rows that withdraw one
/// exchange and not another.
fn other_exchange() -> WorkExchangeId {
    WorkExchangeId::new("ops-to-design").expect("exchange id")
}

fn withdrawal(text: &str) -> WorkOrderSeverReference {
    WorkOrderSeverReference::new(text).expect("reference")
}

/// The graph of a row of the host's sever: one store, Memory or a SQLite
/// file, the host's answers, and services bound as the row needs.
struct SeverGraph {
    on: &'static str,
    store: Arc<dyn WorkGraphStore>,
    facts: Arc<RowFacts>,
    /// The directory of a SQLite file, kept while the graph lives.
    _dir: Option<tempfile::TempDir>,
}

impl SeverGraph {
    fn memory(facts: RowFacts) -> Self {
        Self {
            on: "the Memory store",
            store: Arc::new(MemoryWorkGraphStore::new()),
            facts: Arc::new(facts),
            _dir: None,
        }
    }

    fn sqlite(facts: RowFacts) -> Self {
        let dir = tempfile::tempdir().expect("directory");
        let store = crate::SqliteWorkGraphStore::open(dir.path().join("work.sqlite"))
            .expect("open the file");
        Self {
            on: "the SQLite store",
            store: Arc::new(store),
            facts: Arc::new(facts),
            _dir: Some(dir),
        }
    }

    /// The same row on both stores, each with its own host answers. Both
    /// exchanges of the rows are declared at generation 4.
    fn both(facts: impl Fn() -> RowFacts) -> Vec<Self> {
        let graphs = vec![Self::memory(facts()), Self::sqlite(facts())];
        for graph in &graphs {
            graph.facts.exchange(&exchange(), Some(4));
            graph.facts.exchange(&other_exchange(), Some(4));
        }
        graphs
    }

    fn unbound(&self) -> WorkGraphService {
        WorkGraphService::with_scope(self.store.clone(), REALM, WorkNamespace::default())
    }

    fn bound(&self, actor: WorkActor) -> WorkGraphService {
        let facts: Arc<dyn WorkOrderHostFacts> = self.facts.clone();
        self.unbound().bound_to(actor).with_order_host_facts(facts)
    }

    fn as_principal(&self, name: &str) -> WorkGraphService {
        self.bound(principal_actor(name))
    }

    /// The host's own service for its sever: the origin of its own act and
    /// the exchange it withdraws, and no actor.
    fn host_withdrawing(&self, withdrawn: WorkExchangeId) -> WorkGraphService {
        self.unbound()
            .with_sever_origin(WorkOrderSeverOrigin::ThisHost, withdrawn)
    }

    /// The host, withdrawing the exchange most rows use.
    fn host(&self) -> WorkGraphService {
        self.host_withdrawing(exchange())
    }

    async fn ledger(&self) -> Vec<(WorkOrderEventKind, WorkOrderId)> {
        self.store
            .list_order_events(WorkOrderEventQuery::new(REALM, WorkNamespace::default()))
            .await
            .expect("order ledger")
            .into_iter()
            .map(|event| (event.kind, event.order.id))
            .collect()
    }

    async fn stored_orders(&self) -> Vec<WorkOrder> {
        self.store
            .list_orders(WorkOrderQuery::new(REALM, WorkNamespace::default()))
            .await
            .expect("orders")
    }

    /// A sending half, offered: alice of this graph offers the other side
    /// of `through` an assignment.
    async fn offered_sending_half(&self, through: &WorkExchangeId) -> WorkOrderReceipt {
        committed(
            self.as_principal("alice")
                .offer_order(
                    OfferWorkOrderRequest::assign(
                        WorkOrderDesignation::counterpart(through.clone(), other_side()),
                        ProposedWorkItem::new("look into the report"),
                    ),
                    key(&format!("out-{through}")),
                )
                .await
                .expect("alice offers to the other side"),
        )
    }

    /// The other side of `through` offers a local party an assignment.
    async fn offered_receiving_half(
        &self,
        through: &WorkExchangeId,
        acceptor: &WorkActor,
    ) -> WorkOrderReceipt {
        let holder = acceptor
            .party()
            .owner_key()
            .cloned()
            .expect("a local acceptor");
        committed(
            self.bound(WorkActor::counterpart(through.clone(), 4, other_side()))
                .offer_order(
                    OfferWorkOrderRequest::assign(
                        WorkOrderDesignation::local(holder),
                        ProposedWorkItem::new("check the figures"),
                    )
                    .with_counterpart_order(
                        WorkCounterpartOrderRef::new(format!("their-order-{through}"))
                            .expect("order ref"),
                    ),
                    key(&format!("in-{through}")),
                )
                .await
                .expect("the other side offers"),
        )
    }

    /// Accepting the receiving half creates and claims its item.
    async fn accepted_receiving_half(
        &self,
        through: &WorkExchangeId,
        acceptor: &WorkActor,
    ) -> WorkOrderReceipt {
        let offered = self.offered_receiving_half(through, acceptor).await;
        let service = self.bound(acceptor.clone());
        let pending = read(&service, &offered.order_id).await;
        committed(
            service
                .order_input(acceptance_of(&pending), key(&format!("accept-{through}")))
                .await
                .expect("the acceptor accepts"),
        )
    }
}

fn sever_of(order_id: &WorkOrderId, reference: &str) -> SeverWorkOrderRequest {
    SeverWorkOrderRequest::new(order_id.clone(), withdrawal(reference))
}

/// The host's sever ends an offered half by the decision that ends the
/// offered state and an accepted half by the closure that ends the accepted
/// state, each recorded with the cause the lifecycle machine names, as an
/// act of no party. A party of the half reads the cause and no key.
///
/// It ends the order and not the item the receiving side claimed: the
/// item of the accepted half and the attention bound to it read the same,
/// in their whole wire form, before the sever and after it.
#[tokio::test]
async fn the_host_s_sever_ends_an_offered_and_an_accepted_half_and_not_the_item_or_its_attention() {
    for graph in SeverGraph::both(RowFacts::default) {
        let on = graph.on;
        let alice = graph.as_principal("alice");
        let host = graph.host();

        // An offered half.
        let offered = graph.offered_sending_half(&exchange()).await;
        let severed = committed(
            host.sever_order(sever_of(&offered.order_id, "withdrawal-7"))
                .await
                .expect("the host severs an offered half"),
        );
        assert_eq!(severed.order_id, offered.order_id, "{on}");
        assert_eq!(
            (
                severed.state,
                severed.order_version,
                severed.step,
                severed.input
            ),
            (
                WorkOrderState::Severed,
                2,
                WorkOrderStep::Decision,
                WorkOrderInputKind::Sever
            ),
            "{on}"
        );
        assert_eq!(severed.item, None, "{on}");
        let as_offerer = read(&alice, &offered.order_id).await;
        assert_eq!(
            (as_offerer.state, as_offerer.version),
            (WorkOrderState::Severed, 2),
            "{on}"
        );
        let end = as_offerer.decisions.last().expect("the sever's decision");
        assert_eq!(end.input, WorkOrderInputKind::Sever, "{on}");
        assert_eq!(
            end.sever_cause,
            Some(WorkOrderSeverCause::ExchangeWithdrawn),
            "{on}"
        );
        assert!(end.actor.is_none(), "{on}: no party made it");
        assert!(
            end.identity.is_none(),
            "{on}: the host's key is no party's to read"
        );
        assert_eq!(
            graph.ledger().await.last(),
            Some(&(WorkOrderEventKind::Severed, offered.order_id.clone())),
            "{on}"
        );

        // An accepted half, under the same reference: another order, so
        // another key. Its item is claimed by its holder, and attention is
        // bound to it.
        let accepted = graph
            .accepted_receiving_half(&exchange(), &principal_actor("alice"))
            .await;
        let made = accepted
            .item
            .clone()
            .expect("the accepted assignment made its item");
        let item = graph
            .unbound()
            .get(None, None, made.item_id.clone())
            .await
            .expect("item");
        let bound = graph
            .unbound()
            .bind_goal_attention(GoalBindExistingRequest {
                item_id: item.id.clone(),
                expected_item_revision: item.revision,
                realm_id: None,
                namespace: None,
                target: GoalAttentionTarget::Owner {
                    owner_key: principal("alice"),
                },
                mode: WorkAttentionMode::Pursue,
                delegated_authority: Default::default(),
                projection_policy: Default::default(),
            })
            .await
            .expect("bind attention")
            .attention;
        let item_and_attention = || async {
            let item = graph
                .unbound()
                .get(None, None, made.item_id.clone())
                .await
                .expect("item");
            let attention = graph
                .unbound()
                .attention_binding(AttentionBindingRequest {
                    binding_id: bound.binding_id.clone(),
                    realm_id: None,
                    namespace: None,
                })
                .await
                .expect("binding")
                .attention;
            (item, attention)
        };
        let (item_before, attention_before) = item_and_attention().await;
        assert_eq!(
            item_before.claim.as_ref().map(|claim| &claim.owner.key),
            Some(&principal("alice")),
            "{on}"
        );
        assert_eq!(attention_before.status, WorkAttentionStatus::Active, "{on}");

        // The host removed the declaration it withdraws: its sever reads
        // the stored order alone, and asks no host answer.
        graph.facts.exchange(&exchange(), None);
        let questions = graph.facts.asked().len();
        let severed = committed(
            host.sever_order(sever_of(&accepted.order_id, "withdrawal-7"))
                .await
                .expect("the host severs an accepted half"),
        );
        assert_eq!(
            (
                severed.state,
                severed.order_version,
                severed.step,
                severed.input
            ),
            (
                WorkOrderState::Severed,
                3,
                WorkOrderStep::Closure,
                WorkOrderInputKind::Sever
            ),
            "{on}"
        );
        assert_eq!(
            graph.facts.asked().len(),
            questions,
            "{on}: the host's sever asked the host nothing"
        );
        let as_holder = read(&alice, &accepted.order_id).await;
        assert_eq!(
            (as_holder.state, as_holder.version),
            (WorkOrderState::Severed, 3),
            "{on}"
        );
        let end = as_holder.decisions.last().expect("the sever's decision");
        assert_eq!(
            end.sever_cause,
            Some(WorkOrderSeverCause::ExchangeWithdrawn),
            "{on}"
        );
        assert!(end.actor.is_none(), "{on}");
        assert!(end.identity.is_none(), "{on}");

        // The item, its claim and its attention are untouched: they read
        // the same, whole, as before the sever.
        let (item_after, attention_after) = item_and_attention().await;
        assert_eq!(item_after, item_before, "{on}");
        assert_eq!(wire(&item_after), wire(&item_before), "{on}");
        assert_eq!(attention_after, attention_before, "{on}");
        assert_eq!(wire(&attention_after), wire(&attention_before), "{on}");

        // The two severs are recorded under two derived keys, which no
        // caller can choose.
        let keys: Vec<String> = graph
            .stored_orders()
            .await
            .iter()
            .filter_map(|order| order.decisions.last())
            .filter(|decision| decision.input == WorkOrderInputKind::Sever)
            .filter_map(|decision| decision.identity.as_ref())
            .filter_map(|identity| wire(&identity.key).as_str().map(str::to_string))
            .collect();
        assert_eq!(keys.len(), 2, "{on}");
        assert_ne!(keys[0], keys[1], "{on}");
        for sever_key in &keys {
            assert!(
                sever_key.starts_with("order-derived:sever-withdrawal:v1:sha256:"),
                "{on}: {sever_key}"
            );
        }
    }
}

/// On a host that opted in to attention turn starts, a holder's own closure
/// of a carried half is an item write of its caller and carries that
/// caller's mark: over a record of another holder that does not read it is
/// refused, with nothing written, since nothing that does not read is taken
/// as permission. The host's own sever of that half binds no caller,
/// rewrites no item and carries no mark: it commits all the same, and ends
/// the order and not the item, its claim or its attention.
#[tokio::test]
async fn the_host_s_sever_ends_a_carried_half_whose_holder_s_closure_is_refused_for_its_mark() {
    let reviewer = member("reviewer");
    let dir = tempfile::tempdir().expect("directory");
    let path = dir.path().join("work.sqlite");
    let sqlite = crate::SqliteWorkGraphStore::open(path.clone()).expect("open the file");
    sqlite
        .hold_attention_continuity_witness(Arc::new(crate::store::KeptWitness::default()))
        .expect("the handle holds the witness");
    sqlite
        .ensure_attention_weighing_ledger()
        .expect("the ledger");
    let graph = SeverGraph {
        on: "the SQLite store of a host that opted in",
        store: Arc::new(sqlite),
        facts: Arc::new(
            RowFacts::default()
                .with_member(&reviewer, Some(seat(1)))
                .with_apply(&reviewer, WorkOfferApplyFact::AppliedInThisLoad(seat(1))),
        ),
        _dir: Some(dir),
    };
    graph.facts.exchange(&exchange(), Some(4));

    // A receiving half the reviewer accepted: its item is the reviewer's,
    // and a session of another holder pursues it.
    let holder_actor = WorkActor::mob_member(reviewer.clone(), seat(1)).expect("member");
    let accepted = graph
        .accepted_receiving_half(&exchange(), &holder_actor)
        .await;
    let made = accepted
        .item
        .clone()
        .expect("the accepted assignment made its item");
    let item = graph
        .unbound()
        .get(None, None, made.item_id.clone())
        .await
        .expect("item");
    let bound = graph
        .unbound()
        .bind_goal_attention(GoalBindExistingRequest {
            item_id: item.id.clone(),
            expected_item_revision: item.revision,
            realm_id: None,
            namespace: None,
            target: GoalAttentionTarget::Session {
                session_id: meerkat_core::SessionId::new(),
            },
            mode: WorkAttentionMode::Pursue,
            delegated_authority: Default::default(),
            projection_policy: Default::default(),
        })
        .await
        .expect("bind attention")
        .attention;
    let item_and_attention = || async {
        let item = graph
            .unbound()
            .get(None, None, made.item_id.clone())
            .await
            .expect("item");
        let attention = graph
            .unbound()
            .attention_binding(AttentionBindingRequest {
                binding_id: bound.binding_id.clone(),
                realm_id: None,
                namespace: None,
            })
            .await
            .expect("binding")
            .attention;
        (item, attention)
    };
    let (item_before, attention_before) = item_and_attention().await;

    // The record of that session's binding does not read.
    let raw = rusqlite::Connection::open(&path).expect("a plain connection");
    let changed = raw
        .execute(
            "UPDATE workgraph_attention_weighing SET weighing_json = 'not a record' WHERE binding_id = ?1",
            [bound.binding_id.as_str()],
        )
        .expect("the record is exchanged");
    assert_eq!(changed, 1, "the binding has one record");

    // The holder's own closure: a value bound to its caller. Its mark
    // cannot be made, and nothing of it is written.
    let holder = graph
        .bound(holder_actor)
        .for_caller(reviewer.clone())
        .await
        .expect("the holder's own call");
    let order = read(&holder, &accepted.order_id).await;
    let closed = holder
        .order_input(
            WorkOrderInputRequest::new(
                order.id.clone(),
                order.version,
                WorkOrderInput::close(crate::order::WorkOrderCloseOutcome::Failed, Vec::new()),
            ),
            key("close-1"),
        )
        .await;
    assert!(
        matches!(
            closed,
            Err(WorkOrderError::Graph(
                WorkGraphError::AttentionMarkNotMade {
                    binding_id: None,
                    ..
                }
            ))
        ),
        "{closed:?}"
    );
    let still = read(&holder, &accepted.order_id).await;
    assert_eq!(
        (still.state, still.version),
        (WorkOrderState::Accepted, order.version)
    );
    assert_eq!(
        item_and_attention().await,
        (item_before.clone(), attention_before.clone())
    );

    // The host's own sever of the half: the order alone, no caller, no
    // mark. It commits though the record does not read.
    let severed = committed(
        graph
            .host()
            .sever_order(sever_of(&accepted.order_id, "withdrawal-9"))
            .await
            .expect("the host severs the half"),
    );
    assert_eq!(
        (severed.state, severed.step, severed.input),
        (
            WorkOrderState::Severed,
            WorkOrderStep::Closure,
            WorkOrderInputKind::Sever
        )
    );
    assert_eq!(
        read(&holder, &accepted.order_id).await.state,
        WorkOrderState::Severed
    );
    // The item, its claim and its attention are as they were.
    let (item_after, attention_after) = item_and_attention().await;
    assert_eq!(item_after, item_before);
    assert_eq!(attention_after, attention_before);
    assert_eq!(attention_after.status, WorkAttentionStatus::Active);
}

/// The same sever again ends nothing twice: it is answered with the first
/// receipt and nothing is written, for an offered half and for an accepted
/// one. Another reference on a half that is severed is a new sever of an
/// order that has ended, and is refused with the state it ended in.
#[tokio::test]
async fn the_same_host_sever_again_is_the_first_receipt_and_another_reference_is_refused() {
    for graph in SeverGraph::both(RowFacts::default) {
        let on = graph.on;
        let halves = [
            graph.offered_sending_half(&exchange()).await,
            graph
                .accepted_receiving_half(&exchange(), &principal_actor("alice"))
                .await,
        ];
        for half in halves {
            let request = sever_of(&half.order_id, "withdrawal-7");
            let first = committed(
                graph
                    .host()
                    .sever_order(request.clone())
                    .await
                    .expect("the host severs the half"),
            );
            let orders = graph.stored_orders().await;
            let ledger = graph.ledger().await;

            // The repeat, from the same copy of the service or another.
            for _ in 0..2 {
                match graph
                    .host()
                    .sever_order(request.clone())
                    .await
                    .expect("the repeat is answered")
                {
                    WorkOrderOutcome::Replayed { receipt } => assert_eq!(receipt, first, "{on}"),
                    other => panic!("{on}: expected the first receipt again, got {other:?}"),
                }
            }
            assert_eq!(
                graph.stored_orders().await,
                orders,
                "{on}: a repeat writes nothing"
            );
            assert_eq!(graph.ledger().await, ledger, "{on}");

            // Another reference: the half has ended.
            let again = refusal(
                graph
                    .host()
                    .sever_order(sever_of(&half.order_id, "withdrawal-8"))
                    .await,
            );
            assert!(
                matches!(
                    &again,
                    WorkOrderRefusal::OrderStateMismatch {
                        order_id,
                        state: WorkOrderState::Severed,
                        ..
                    } if order_id == &half.order_id
                ),
                "{on}: {again:?}"
            );
            assert_eq!(graph.stored_orders().await, orders, "{on}");
            assert_eq!(graph.ledger().await, ledger, "{on}");
        }
    }
}

/// The host's withdrawal of one exchange reaches the halves that exchange
/// carries and no half of another: the order's party on the other side
/// must have been pinned to the exchange the host names. A half of another
/// exchange, offered or accepted, answers exactly as an order that does not
/// exist and nothing is written; so does the repeat of a sever made for
/// the right exchange when it names the wrong one.
#[tokio::test]
async fn the_host_s_sever_of_one_exchange_reaches_no_half_of_another() {
    for graph in SeverGraph::both(RowFacts::default) {
        let on = graph.on;
        let halves = [
            graph.offered_sending_half(&other_exchange()).await,
            graph
                .accepted_receiving_half(&other_exchange(), &principal_actor("alice"))
                .await,
        ];
        for half in halves {
            let request = sever_of(&half.order_id, "withdrawal-7");
            let not_found = WorkOrderRefusal::OrderNotFound {
                order_id: half.order_id.clone(),
            };
            let orders = graph.stored_orders().await;
            let ledger = graph.ledger().await;

            // The host withdraws another exchange than the half's.
            assert_eq!(
                refusal(
                    graph
                        .host_withdrawing(exchange())
                        .sever_order(request.clone())
                        .await
                ),
                not_found,
                "{on}"
            );
            assert_eq!(
                graph.stored_orders().await,
                orders,
                "{on}: nothing is written"
            );
            assert_eq!(graph.ledger().await, ledger, "{on}");

            // The host withdraws the half's own exchange: severed.
            let first = committed(
                graph
                    .host_withdrawing(other_exchange())
                    .sever_order(request.clone())
                    .await
                    .expect("the host severs a half of the exchange it withdraws"),
            );
            assert_eq!(first.state, WorkOrderState::Severed, "{on}");
            let orders = graph.stored_orders().await;
            let ledger = graph.ledger().await;

            // The same request under the wrong exchange is no repeat of
            // that sever: it still reaches no order.
            assert_eq!(
                refusal(
                    graph
                        .host_withdrawing(exchange())
                        .sever_order(request)
                        .await
                ),
                not_found,
                "{on}"
            );
            assert_eq!(graph.stored_orders().await, orders, "{on}");
            assert_eq!(graph.ledger().await, ledger, "{on}");
        }
    }
}

/// The host's withdrawal of an exchange reaches no order of this graph
/// alone: such an order, offered or accepted, answers exactly as an order
/// that does not exist, and so does an id no order has. Nothing is written.
#[tokio::test]
async fn the_host_s_sever_of_an_order_no_exchange_carries_answers_as_no_order() {
    for graph in SeverGraph::both(RowFacts::default) {
        let on = graph.on;
        let alice = graph.as_principal("alice");
        let bob = graph.as_principal("bob");
        let host = graph.host();
        let service = graph.unbound();
        let item = service
            .create(create("the report"))
            .await
            .expect("create item");
        let item = service
            .claim(ClaimWorkItemRequest {
                id: item.id,
                realm_id: None,
                namespace: None,
                expected_revision: item.revision,
                owner: WorkOwner::new(principal("alice")),
                lease_seconds: None,
                lease_expires_at: None,
            })
            .await
            .expect("claim item");
        let offered = committed(
            alice
                .offer_order(offer_to(&principal("bob"), &item), key("offer-1"))
                .await
                .expect("offer"),
        );
        let not_found = |order_id: &WorkOrderId| WorkOrderRefusal::OrderNotFound {
            order_id: order_id.clone(),
        };

        // Offered, between two owners of this graph.
        let orders = graph.stored_orders().await;
        assert_eq!(
            refusal(
                host.sever_order(sever_of(&offered.order_id, "withdrawal-7"))
                    .await
            ),
            not_found(&offered.order_id),
            "{on}"
        );
        assert_eq!(graph.stored_orders().await, orders, "{on}");

        // Accepted.
        let pending = read(&bob, &offered.order_id).await;
        committed(
            bob.order_input(acceptance_of(&pending), key("accept-1"))
                .await
                .expect("accept"),
        );
        let orders = graph.stored_orders().await;
        let ledger = graph.ledger().await;
        assert_eq!(
            refusal(
                host.sever_order(sever_of(&offered.order_id, "withdrawal-7"))
                    .await
            ),
            not_found(&offered.order_id),
            "{on}"
        );

        // An id no order has.
        let unknown = WorkOrderId::generated();
        assert_eq!(
            refusal(host.sever_order(sever_of(&unknown, "withdrawal-7")).await),
            not_found(&unknown),
            "{on}"
        );
        assert_eq!(graph.stored_orders().await, orders, "{on}");
        assert_eq!(graph.ledger().await, ledger, "{on}");
    }
}

async fn assignment_to_bob(graph: &SeverGraph) -> (WorkOrderRead, WorkItem) {
    let holder = graph.as_principal("bob");
    let offered = committed(
        graph
            .as_principal("alice")
            .offer_order(
                OfferWorkOrderRequest::assign(
                    WorkOrderDesignation::local(principal("bob")),
                    ProposedWorkItem::new("check the figures"),
                ),
                key("offer"),
            )
            .await
            .expect("offer assignment"),
    );
    let accepted = committed(
        holder
            .order_input(
                acceptance_of(&read(&holder, &offered.order_id).await),
                key("accept"),
            )
            .await
            .expect("accept assignment"),
    );
    let order = read(&holder, &offered.order_id).await;
    assert_eq!(order.standing, WorkOrderStanding::Current);
    let item = accepted.item.expect("accepted assignment made an item");
    let held = graph
        .unbound()
        .get(None, None, item.item_id)
        .await
        .expect("item");
    assert_eq!(held.revision, item.revision_after);
    (order, held)
}

async fn bob_claims(service: &WorkGraphService, open: WorkItem) -> WorkItem {
    assert!(open.claim.is_none());
    service
        .claim(ClaimWorkItemRequest {
            id: open.id,
            realm_id: None,
            namespace: None,
            expected_revision: open.revision,
            owner: WorkOwner::new(principal("bob")),
            lease_seconds: None,
            lease_expires_at: None,
        })
        .await
        .expect("same principal claims again")
}

#[derive(Clone, Copy, Debug)]
enum ClaimGap {
    BlockAndUnblock,
    Release,
}

impl ClaimGap {
    async fn reclaim(self, graph: &SeverGraph, held: WorkItem) -> WorkItem {
        let service = graph.unbound();
        let open = match self {
            Self::BlockAndUnblock => {
                let blocked = service
                    .block(None, None, held.id, held.revision)
                    .await
                    .expect("block");
                service
                    .unblock(None, None, blocked.id, blocked.revision)
                    .await
                    .expect("unblock")
            }
            Self::Release => service
                .release(ReleaseWorkItemRequest {
                    id: held.id,
                    realm_id: None,
                    namespace: None,
                    expected_revision: held.revision,
                })
                .await
                .expect("release"),
        };
        bob_claims(&service, open).await
    }
}

/// A parent order is checked twice. Both an offer made on the old claim
/// and a new offer naming that order must fail once the claim changes.
#[tokio::test]
async fn a_fresh_claim_cannot_delegate_under_the_old_parent_order() {
    use crate::order::WorkOrderParent;

    for gap in [ClaimGap::BlockAndUnblock, ClaimGap::Release] {
        for graph in SeverGraph::both(RowFacts::default) {
            let holder = graph.as_principal("bob");
            let child_holder = graph.as_principal("carol");
            let (order, held) = assignment_to_bob(&graph).await;
            // An ordinary revision change within the original claim is fine.
            let parent = graph
                .unbound()
                .add_evidence(crate::AddEvidenceRequest {
                    id: held.id.clone(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: held.revision,
                    evidence: crate::WorkEvidenceRef::new("report", "ev-1"),
                })
                .await
                .expect("add evidence to parent");
            let child = || {
                OfferWorkOrderRequest::assign(
                    WorkOrderDesignation::local(principal("carol")),
                    ProposedWorkItem::new("review the figures"),
                )
                .with_parent(WorkOrderParent::new(held.id.clone()).with_order(order.id.clone()))
            };
            let pending = committed(
                holder
                    .offer_order(child(), key("child"))
                    .await
                    .expect("offer under the original claim"),
            );
            let accept = acceptance_of(&read(&child_holder, &pending.order_id).await);
            let fresh = gap.reclaim(&graph, parent).await;
            let before = graph.ledger().await;
            let denied = WorkOrderRefusal::ParentNotHeld {
                item_id: held.id.clone(),
            };
            assert_eq!(
                refusal(holder.offer_order(child(), key("another-child")).await),
                denied,
                "{} {gap:?}: offer",
                graph.on
            );
            assert_eq!(
                refusal(child_holder.order_input(accept, key("accept-child")).await),
                denied,
                "{} {gap:?}: acceptance",
                graph.on
            );
            assert_eq!(graph.ledger().await, before);
            assert_eq!(
                graph
                    .unbound()
                    .get(None, None, held.id)
                    .await
                    .expect("parent item"),
                fresh
            );
        }
    }
}

/// The same principal may transfer its fresh claim. That does not count
/// as handing on the assignment that lost its claim.
#[tokio::test]
async fn a_fresh_claim_transfers_the_item_and_lapses_the_old_order() {
    use crate::order::WorkOrderLapseCause;

    for gap in [ClaimGap::BlockAndUnblock, ClaimGap::Release] {
        for graph in SeverGraph::both(RowFacts::default) {
            let (old, held) = assignment_to_bob(&graph).await;
            let fresh = gap.reclaim(&graph, held).await;
            let offered = committed(
                graph
                    .as_principal("bob")
                    .offer_order(offer_to(&principal("carol"), &fresh), key("transfer"))
                    .await
                    .expect("offer fresh claim"),
            );
            let next = graph.as_principal("carol");
            let pending = read(&next, &offered.order_id).await;
            committed(
                next.order_input(acceptance_of(&pending), key("accept-transfer"))
                    .await
                    .expect("accept transfer"),
            );
            let orders = graph.stored_orders().await;
            let ended = orders
                .iter()
                .find(|entry| entry.id == old.id)
                .expect("old order");
            assert_eq!(ended.state, WorkOrderState::Lapsed, "{} {gap:?}", graph.on);
            assert!(ended.closure.is_none());
            assert_eq!(
                ended
                    .decision(WorkOrderStep::Closure)
                    .expect("lapse")
                    .lapse_cause,
                Some(WorkOrderLapseCause::HolderClaimEnded)
            );
            let successor = read(&next, &offered.order_id).await;
            assert_eq!(successor.holder(), Some(principal_actor("carol").party()));
            assert_eq!(successor.standing, WorkOrderStanding::Current);
            assert_eq!(successor.subject.item_id(), Some(&fresh.id));
            assert_eq!(
                graph.ledger().await,
                [
                    (WorkOrderEventKind::Offered, old.id.clone()),
                    (WorkOrderEventKind::Accepted, old.id.clone()),
                    (WorkOrderEventKind::Offered, offered.order_id.clone()),
                    (WorkOrderEventKind::Lapsed, old.id),
                    (WorkOrderEventKind::Accepted, offered.order_id),
                ]
            );
        }
    }
}

/// A fresh claim by the original holder must not revive its old assignment.
/// Exercise both a lapse recorded while blocked and a hold lifted before
/// either party made an order input. Reading an order records nothing.
#[tokio::test]
async fn a_fresh_claim_after_unblock_cannot_revive_an_accepted_order() {
    use crate::order::{WorkOrderCloseOutcome, WorkOrderLapseCause};

    for close_while_blocked in [true, false] {
        for graph in SeverGraph::both(RowFacts::default) {
            let service = graph.unbound();
            let holder = graph.as_principal("bob");
            let (accepted, item) = assignment_to_bob(&graph).await;
            let id = &accepted.id;
            let close = |version| {
                WorkOrderInputRequest::new(
                    id.clone(),
                    version,
                    WorkOrderInput::close(WorkOrderCloseOutcome::Cancelled, Vec::new()),
                )
            };
            let lapsed = WorkOrderRefusal::OrderStateMismatch {
                order_id: id.clone(),
                state: WorkOrderState::Lapsed,
                version: accepted.version + 1,
                holder: None,
            };
            let blocked = service
                .block(None, None, item.id, item.revision)
                .await
                .expect("block the accepted item");
            if close_while_blocked {
                assert_eq!(
                    refusal(
                        holder
                            .order_input(
                                close(read(&holder, id).await.version),
                                key("while-blocked")
                            )
                            .await
                    ),
                    lapsed
                );
            }
            let open = service
                .unblock(None, None, blocked.id, blocked.revision)
                .await
                .expect("lift the block");
            let fresh = bob_claims(&service, open).await;
            let old = read(&holder, id).await;
            assert!(
                old.state == WorkOrderState::Lapsed
                    || (old.state == WorkOrderState::Accepted
                        && old.standing == WorkOrderStanding::HolderLapsedUnobserved),
                "{} after close_while_blocked={close_while_blocked}: {:?}, {:?}",
                graph.on,
                old.state,
                old.standing
            );
            // Use the latest order version so a stale-version refusal
            // cannot stand in for the loss of the old holder's authority.
            assert_eq!(
                refusal(
                    holder
                        .order_input(close(old.version), key("after-reclaim"))
                        .await
                ),
                lapsed
            );
            assert_eq!(
                service
                    .get(None, None, fresh.id.clone())
                    .await
                    .expect("item"),
                fresh
            );
            let orders = graph.stored_orders().await;
            let order = orders.iter().find(|order| &order.id == id).expect("order");
            assert_eq!(order.state, WorkOrderState::Lapsed);
            assert_eq!(
                order
                    .decision(WorkOrderStep::Closure)
                    .expect("lapse")
                    .lapse_cause,
                Some(WorkOrderLapseCause::HolderClaimEnded)
            );
            assert_eq!(
                graph.ledger().await,
                [
                    (WorkOrderEventKind::Offered, id.clone()),
                    (WorkOrderEventKind::Accepted, id.clone()),
                    (WorkOrderEventKind::Lapsed, id.clone()),
                ]
            );
        }
    }
}

/// The ordinary write and the other items it made ready are distinct.
/// Both the direct and order paths use their own committed item event.
#[derive(Default)]
struct CloseNotices {
    written: Mutex<Vec<WorkItemId>>,
    ready: Mutex<Vec<crate::WorkGraphDependenciesReady>>,
}

impl crate::WorkGraphCommitObserver for CloseNotices {
    fn committed(&self, notice: crate::WorkGraphCommitNotice) {
        self.written.lock().unwrap().push(notice.item_id().clone());
    }

    fn dependencies_ready(&self, notice: crate::WorkGraphDependenciesReady) {
        self.ready.lock().unwrap().push(notice);
    }
}

impl CloseNotices {
    fn check(&self, written: &[WorkItemId], ready: &[WorkItemId]) {
        let writes = std::mem::take(&mut *self.written.lock().unwrap());
        assert_eq!(writes, written, "only the closing item was written");
        let hints = std::mem::take(&mut *self.ready.lock().unwrap());
        assert_eq!(hints.len(), usize::from(!ready.is_empty()));
        for hint in hints {
            assert_eq!(hint.realm_id(), REALM);
            assert_eq!(hint.namespace(), &WorkNamespace::default());
            assert_eq!(
                hint.items(),
                &ready.iter().cloned().collect::<BTreeSet<_>>()
            );
        }
    }
}

async fn blocked_by(service: &WorkGraphService, blockers: &[&WorkItem]) -> WorkItem {
    let target = service
        .create(CreateWorkItemRequest {
            title: "dependent".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    for blocker in blockers {
        service
            .link(crate::LinkWorkItemsRequest {
                realm_id: None,
                namespace: None,
                kind: crate::WorkEdgeKind::Blocks,
                from_id: blocker.id.clone(),
                to_id: target.id.clone(),
            })
            .await
            .unwrap();
    }
    target
}

#[tokio::test]
async fn only_a_committed_final_close_hints_the_ready_dependents() {
    for graph in SeverGraph::both(RowFacts::default) {
        let host = graph.unbound();
        let first = blocked_by(&host, &[]).await;
        let last = blocked_by(&host, &[]).await;
        let dependent = blocked_by(&host, &[&first, &last]).await;
        let other = blocked_by(&host, &[&last]).await;
        // Also a child of the same target. The close carries one fact.
        host.link(crate::LinkWorkItemsRequest {
            realm_id: None,
            namespace: None,
            kind: crate::WorkEdgeKind::Parent,
            from_id: last.id.clone(),
            to_id: other.id.clone(),
        })
        .await
        .unwrap();
        let notices = Arc::new(CloseNotices::default());
        let observed = host.with_commit_observer(notices.clone());
        let close = |item: &WorkItem| CloseWorkItemRequest {
            realm_id: None,
            namespace: None,
            id: item.id.clone(),
            expected_revision: item.revision,
            status: WorkStatus::Completed,
        };
        observed.close(close(&first)).await.unwrap();
        notices.check(std::slice::from_ref(&first.id), &[]);
        let mut stale = close(&last);
        stale.expected_revision += 1;
        assert!(observed.close(stale).await.is_err());
        notices.check(&[], &[]);
        if let Some(dir) = &graph._dir {
            // Failure after enrichment, inside the actual write transaction.
            let db = rusqlite::Connection::open(dir.path().join("work.sqlite")).unwrap();
            db.execute_batch("CREATE TRIGGER reject_close BEFORE INSERT ON workgraph_events BEGIN SELECT RAISE(ABORT, 'row rollback'); END;").unwrap();
            assert!(observed.close(close(&last)).await.is_err());
            notices.check(&[], &[]);
            assert_eq!(
                observed.get(None, None, last.id.clone()).await.unwrap(),
                last
            );
            db.execute_batch("DROP TRIGGER reject_close").unwrap();
        }
        observed.close(close(&last)).await.unwrap();
        notices.check(
            std::slice::from_ref(&last.id),
            &[dependent.id.clone(), other.id],
        );
        assert_eq!(
            observed
                .get(None, None, dependent.id.clone())
                .await
                .unwrap(),
            dependent
        );
    }
}

#[tokio::test]
async fn order_evidence_stays_at_the_close_revision_after_a_later_withdrawal() {
    use crate::order::{WorkOrderCloseOutcome, WorkOrderEvidenceRef};
    use crate::{AddEvidenceRequest, WorkEvidenceRef};

    for mut graph in SeverGraph::both(RowFacts::default) {
        let (accepted, item) = assignment_to_bob(&graph).await;
        let holder = graph.as_principal("bob");
        let finding = WorkEvidenceRef::new("finding", "count");
        let support = WorkEvidenceRef::new("report", "support");
        let mut revision = item.revision;
        let append = |expected_revision, evidence| AddEvidenceRequest {
            id: item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision,
            evidence,
        };
        let close = WorkOrderInputRequest::new(
            accepted.id.clone(),
            accepted.version,
            WorkOrderInput::close(
                WorkOrderCloseOutcome::Completed,
                vec![
                    WorkOrderEvidenceRef::item("count"),
                    WorkOrderEvidenceRef::item("support"),
                ],
            ),
        );
        for evidence in [
            support.clone(),
            WorkEvidenceRef::new("draft", "count"),
            WorkEvidenceRef::new("retract", "first").with_withdraws(["count"]),
        ] {
            revision = holder
                .add_evidence(append(revision, evidence))
                .await
                .unwrap()
                .revision;
        }
        assert!(matches!(
            holder.order_input(close.clone(), key("too early")).await,
            Err(WorkOrderError::Refused(
                WorkOrderRefusal::EvidenceUnknown { .. }
            ))
        ));
        holder
            .add_evidence(append(revision, finding.clone()))
            .await
            .unwrap();
        committed(holder.order_input(close, key("close")).await.unwrap());
        let expected = [finding, support];
        assert_eq!(
            holder.order_closure_evidence(&accepted.id).await.unwrap(),
            expected
        );
        assert!(matches!(
            graph
                .as_principal("carol")
                .order_closure_evidence(&accepted.id)
                .await,
            Err(WorkOrderError::Refused(
                WorkOrderRefusal::OrderNotFound { .. }
            ))
        ));
        let revision = holder
            .get(None, None, item.id.clone())
            .await
            .unwrap()
            .revision;
        holder
            .add_evidence(append(
                revision,
                WorkEvidenceRef::new("retract", "second").with_withdraws(["count"]),
            ))
            .await
            .unwrap();
        drop(holder);

        if let Some(dir) = &graph._dir {
            graph.store = Arc::new(
                crate::SqliteWorkGraphStore::open(dir.path().join("work.sqlite")).unwrap(),
            );
        } else {
            // Put the close outside the bounded receipt lookup.
            for _ in 0..257 {
                graph
                    .unbound()
                    .create(CreateWorkItemRequest {
                        title: "other work".into(),
                        ..Default::default()
                    })
                    .await
                    .unwrap();
            }
        }
        let fresh = graph.as_principal("bob");
        // Neither a changed projection nor a later withdrawal supplies
        // the closure's evidence list, ordering or pinned revision.
        let mut altered = read(&fresh, &accepted.id).await;
        altered.closure.as_mut().unwrap().evidence.reverse();
        altered.decisions.last_mut().unwrap().item_revision_after = None;
        assert_eq!(
            fresh.order_closure_evidence(&altered.id).await.unwrap(),
            expected
        );

        if let Some(dir) = &graph._dir {
            let db = rusqlite::Connection::open(dir.path().join("work.sqlite")).unwrap();
            let id = accepted.id.as_str();
            // Remove the stored pin alone, then restore it before removing
            // the event. Neither case may fall back to today's item.
            let original: String = db
                .query_row(
                    "SELECT order_json FROM workgraph_orders WHERE order_id = ?1",
                    [id],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(db.execute(
                "UPDATE workgraph_orders SET order_json = json_remove(order_json, '$.decisions[#-1].item_revision_after') WHERE order_id = ?1",
                [id],
            ).unwrap(), 1);
            assert!(fresh.order_closure_evidence(&accepted.id).await.is_err());
            db.execute(
                "UPDATE workgraph_orders SET order_json = ?1 WHERE order_id = ?2",
                [original.as_str(), id],
            )
            .unwrap();
            assert_eq!(
                fresh.order_closure_evidence(&accepted.id).await.unwrap(),
                expected
            );
            assert_eq!(
                db.execute(
                    "DELETE FROM workgraph_events WHERE event_kind = 'Closed' AND item_id = ?1",
                    [item.id.as_str()],
                )
                .unwrap(),
                1
            );
            assert!(fresh.order_closure_evidence(&accepted.id).await.is_err());
        }
    }
}

#[tokio::test]
async fn an_order_close_hints_the_ready_dependent_only_on_commit() {
    use crate::order::{WorkOrderCloseOutcome, WorkOrderEvidenceRef};
    for graph in SeverGraph::both(RowFacts::default) {
        let (accepted, item) = assignment_to_bob(&graph).await;
        let host = graph.unbound();
        let dependent = blocked_by(&host, &[&item]).await;
        let notices = Arc::new(CloseNotices::default());
        let holder = graph
            .as_principal("bob")
            .with_commit_observer(notices.clone());
        let input = WorkOrderInputRequest::new(
            accepted.id.clone(),
            accepted.version,
            WorkOrderInput::close(
                WorkOrderCloseOutcome::Completed,
                vec![WorkOrderEvidenceRef::item("report-1")],
            ),
        );
        let input_key = key("close");
        assert!(
            holder
                .order_input(input.clone(), input_key.clone())
                .await
                .is_err()
        );
        notices.check(&[], &[]);
        host.add_evidence(crate::AddEvidenceRequest {
            id: item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: item.revision,
            evidence: crate::WorkEvidenceRef::new("report", "report-1"),
        })
        .await
        .unwrap();
        let receipt = committed(
            holder
                .order_input(input.clone(), input_key.clone())
                .await
                .unwrap(),
        );
        notices.check(
            std::slice::from_ref(&item.id),
            std::slice::from_ref(&dependent.id),
        );
        assert_eq!(
            holder.order_input(input, input_key).await.unwrap(),
            WorkOrderOutcome::Replayed { receipt }
        );
        notices.check(&[], &[]);
    }
}

#[tokio::test]
async fn accepting_an_assignment_notifies_the_item_observer_once_and_only_on_commit() {
    use crate::{WorkGraphCommitNotice, WorkGraphCommitObserver, WorkGraphCommitOrigin};
    use std::sync::mpsc::{Sender, TryRecvError, channel};

    struct ItemNotices(Sender<WorkGraphCommitNotice>);
    impl WorkGraphCommitObserver for ItemNotices {
        fn committed(&self, notice: WorkGraphCommitNotice) {
            self.0.send(notice).expect("the row keeps its receiver");
        }
    }

    for graph in SeverGraph::both(RowFacts::default) {
        let who = principal_actor("bob");
        let origin = WorkGraphCommitOrigin::Operator {
            principal: "bob".into(),
        };
        let (sender, notices) = channel();
        let service = graph
            .bound(who.clone())
            .with_commit_origin(origin.clone())
            .with_commit_observer(Arc::new(ItemNotices(sender)));
        let offered = graph.offered_receiving_half(&exchange(), &who).await;
        assert!(offered.item.is_none());
        let input = acceptance_of(&read(&service, &offered.order_id).await);
        let input_key = key("accept-assignment");

        graph
            .facts
            .hold_says(Some(crate::WorkOrderHoldAnswer::CouldNotHold));
        assert_eq!(
            refusal(service.order_input(input.clone(), input_key.clone()).await),
            WorkOrderRefusal::AuthorityNotKnown,
        );
        assert_eq!(notices.try_recv(), Err(TryRecvError::Empty));
        graph.facts.hold_says(None);

        let receipt = committed(
            service
                .order_input(input.clone(), input_key.clone())
                .await
                .unwrap(),
        );
        let change = receipt
            .item
            .as_ref()
            .expect("accepting the assignment created its item");
        assert!(change.revision_before.is_none());
        let stored = graph
            .unbound()
            .get(None, None, change.item_id.clone())
            .await
            .unwrap();
        assert_eq!(stored.revision, change.revision_after);
        let notice = notices.try_recv().expect("the committed item notification");
        assert_eq!(notice.item_id(), &stored.id);
        assert_eq!(notice.item_revision(), Some(stored.revision));
        assert_eq!(notice.realm_id(), stored.realm_id.as_str());
        assert_eq!(notice.namespace(), &stored.namespace);
        assert_eq!(notice.origin(), &origin);
        assert!(notice.binding_id().is_none());
        assert_eq!(notices.try_recv(), Err(TryRecvError::Empty));
        assert_eq!(
            service.order_input(input, input_key).await.unwrap(),
            WorkOrderOutcome::Replayed { receipt },
        );
        assert_eq!(notices.try_recv(), Err(TryRecvError::Empty));
    }
}

/// The losing acceptance read a proposal with no subject item. While its host
/// answer is outstanding, another acceptance creates the actual subject and
/// the host assigns its audience. A reader must be given that item both to
/// learn the winning version and to read the first receipt under the same key.
#[tokio::test]
async fn an_acceptance_race_checks_the_item_created_by_the_winner() {
    use crate::{WorkAudience, WorkGraphAudienceGrant};

    for (same_key, can_read) in [(false, false), (false, true), (true, false), (true, true)] {
        for graph in SeverGraph::both(RowFacts::default) {
            graph.store.opt_into_named_audiences().await.unwrap();
            let team = WorkAudience::new("reviewers").unwrap();
            let host = graph
                .unbound()
                .with_audience_grant(WorkGraphAudienceGrant::host().assigning([team.clone()]));
            let actor = principal_actor("bob");
            let offered = graph.offered_receiving_half(&exchange(), &actor).await;
            let winner = graph.bound(actor.clone());
            let loser = graph.bound(actor.clone()).with_audience_grant(if can_read {
                WorkGraphAudienceGrant::member_of([team.clone()])
            } else {
                WorkGraphAudienceGrant::outside_every_audience()
            });
            let pending = read(&loser, &offered.order_id).await;
            let input = acceptance_of(&pending);
            let winning_input = input.clone();
            graph.facts.after_answer(
                "exchange",
                Box::pin(async move {
                    let receipt = committed(
                        winner
                            .order_input(winning_input, key("winner"))
                            .await
                            .unwrap(),
                    );
                    let subject = receipt
                        .item
                        .expect("accepting the assignment creates the subject");
                    host.set_audience(
                        None,
                        None,
                        subject.item_id,
                        subject.revision_after,
                        Some(team),
                    )
                    .await
                    .expect("assign the winning item's audience");
                }),
            );

            let not_found = |id: &WorkOrderId| WorkOrderRefusal::OrderNotFound {
                order_id: id.clone(),
            };
            let losing_key = key(if same_key { "winner" } else { "loser" });
            let raced = loser.order_input(input.clone(), losing_key.clone()).await;
            let recorded = graph
                .store
                .get_order_input(REALM, &WorkNamespace::default(), actor.party(), &losing_key)
                .await
                .unwrap();
            if same_key {
                let first = recorded.expect("the winning acceptance recorded the shared key");
                let retry = loser.order_input(input, losing_key.clone()).await;
                for answer in [raced, retry] {
                    if can_read {
                        assert_eq!(
                            answer.unwrap(),
                            WorkOrderOutcome::Replayed {
                                receipt: first.clone()
                            }
                        );
                    } else {
                        assert_eq!(refusal(answer), not_found(&offered.order_id));
                    }
                }
                // A conflict must not tell the caller which other order owns the key.
                let submitted = WorkOrderId::generated();
                let changed = WorkOrderInputRequest::new(
                    submitted.clone(),
                    pending.version,
                    WorkOrderInput::accept(),
                );
                let conflict = loser.order_input(changed, losing_key.clone()).await;
                let another_offer = OfferWorkOrderRequest::assign(
                    WorkOrderDesignation::local(principal("carol")),
                    ProposedWorkItem::new("another assignment"),
                );
                let offer_conflict = loser.offer_order(another_offer, losing_key.clone()).await;
                if can_read {
                    let expected = WorkOrderOutcome::Conflict {
                        input_key: losing_key.clone(),
                        order_id: first.order_id,
                        step: first.step,
                    };
                    assert_eq!(conflict.unwrap(), expected);
                    assert_eq!(offer_conflict.unwrap(), expected);
                } else {
                    assert_eq!(refusal(conflict), not_found(&submitted));
                    assert!(
                        matches!(offer_conflict, Err(WorkOrderError::Graph(WorkGraphError::Conflict(message)))
                        if message == format!("work order admission key `{losing_key}` is already used"))
                    );
                }
            } else {
                let expected = if can_read {
                    WorkOrderRefusal::StaleOrderVersion {
                        order_id: offered.order_id.clone(),
                        expected: pending.version,
                        current: pending.version + 1,
                    }
                } else {
                    not_found(&offered.order_id)
                };
                assert_eq!(refusal(raced), expected, "{}", graph.on);
                assert!(recorded.is_none());
            }
            assert_eq!(
                graph.ledger().await,
                [
                    (WorkOrderEventKind::Offered, offered.order_id.clone()),
                    (WorkOrderEventKind::Accepted, offered.order_id.clone()),
                ]
            );
            let items = graph
                .store
                .list_items(crate::WorkItemFilter {
                    realm_id: Some(REALM.into()),
                    namespace: Some(WorkNamespace::default()),
                    ..Default::default()
                })
                .await
                .unwrap();
            assert_eq!(
                items.len(),
                1,
                "only the winning acceptance created an item"
            );
        }
    }
}

/// An offer has no submitted order id. The winner's transfer and the
/// contender's assignment share a key, but name different work. Both the
/// commit-time answer and the next lookup must read the winner's order.
#[tokio::test]
async fn a_racing_offer_answers_only_for_the_recorded_transfer() {
    use crate::{WorkAudience, WorkGraphAudienceGrant};

    let reviewer = member("reviewer");
    let facts = || {
        RowFacts::default()
            .with_member(&reviewer, Some(seat(1)))
            .with_apply(&reviewer, WorkOfferApplyFact::AppliedInThisLoad(seat(1)))
    };
    for can_read in [false, true] {
        for graph in SeverGraph::both(facts) {
            graph.store.opt_into_named_audiences().await.unwrap();
            let team = WorkAudience::new("reviewers").unwrap();
            let host = graph
                .unbound()
                .with_audience_grant(WorkGraphAudienceGrant::host().assigning([team.clone()]));
            let alice = principal_actor("alice");
            let item = host.create(create("the transfer")).await.unwrap();
            let item = host
                .claim(ClaimWorkItemRequest {
                    id: item.id,
                    realm_id: None,
                    namespace: None,
                    expected_revision: item.revision,
                    owner: WorkOwner::new(principal("alice")),
                    lease_seconds: None,
                    lease_expires_at: None,
                })
                .await
                .unwrap();
            host.set_audience(
                None,
                None,
                item.id.clone(),
                item.revision,
                Some(team.clone()),
            )
            .await
            .unwrap();
            let item = host.get(None, None, item.id).await.unwrap();
            let inside = graph
                .bound(alice.clone())
                .with_audience_grant(WorkGraphAudienceGrant::member_of([team]));
            let contender = if can_read {
                inside.clone()
            } else {
                graph
                    .bound(alice.clone())
                    .with_audience_grant(WorkGraphAudienceGrant::outside_every_audience())
            };
            let shared = key("transfer-or-assign");
            let winning_key = shared.clone();
            let transfer = offer_to(&principal("bob"), &item);
            let writer = inside.clone();
            let winning_request = transfer.clone();
            graph.facts.between_answer_and_commit(Box::pin(async move {
                committed(
                    writer
                        .offer_order(winning_request, winning_key)
                        .await
                        .unwrap(),
                );
            }));
            let assignment = OfferWorkOrderRequest::assign(
                WorkOrderDesignation::local(reviewer.clone()),
                ProposedWorkItem::new("other work"),
            );
            let raced = contender
                .offer_order(assignment.clone(), shared.clone())
                .await;
            let first = graph
                .store
                .get_order_input(REALM, &WorkNamespace::default(), alice.party(), &shared)
                .await
                .unwrap()
                .expect("the competing transfer recorded the key");
            let retry = contender.offer_order(assignment, shared.clone()).await;
            for result in [raced, retry] {
                if can_read {
                    assert_eq!(
                        result.unwrap(),
                        WorkOrderOutcome::Conflict {
                            input_key: shared.clone(),
                            order_id: first.order_id.clone(),
                            step: WorkOrderStep::Offer,
                        }
                    );
                } else {
                    assert!(
                        matches!(result, Err(WorkOrderError::Graph(WorkGraphError::Conflict(message)))
                        if message == format!("work order admission key `{shared}` is already used"))
                    );
                }
            }
            assert_eq!(
                graph.ledger().await,
                [(WorkOrderEventKind::Offered, first.order_id.clone())]
            );
            assert_eq!(
                inside.offer_order(transfer, shared).await.unwrap(),
                WorkOrderOutcome::Replayed { receipt: first }
            );
            assert_eq!(graph.stored_orders().await.len(), 1);
        }
    }
}

/// An older reader can meet a stored digest it cannot classify. Seed a
/// keyed step while the contender awaits its exchange answer: the store
/// answers KeyRecorded, then the ordinary lookups find the identical row.
#[tokio::test]
async fn a_historical_digest_is_classified_only_for_a_reader_of_the_winning_receipt() {
    for (digest, future_form) in [
        (format!("v2:sha256:{}", "ab".repeat(32)), true),
        (String::from("v1:sha256:00"), false),
    ] {
        for racing_offer in [true, false] {
            for given in [true, false] {
                for graph in SeverGraph::both(RowFacts::default) {
                    check_historical_digest(&graph, &digest, future_form, racing_offer, given)
                        .await;
                }
            }
        }
    }
}

async fn check_historical_digest(
    graph: &SeverGraph,
    digest: &str,
    future_form: bool,
    racing_offer: bool,
    given: bool,
) {
    use crate::order_store::{WorkOrderItemCondition, WorkOrderStepOutcome};
    use crate::order_store_tests::{offer_step, offered, proposed};
    use crate::{WorkAudience, WorkGraphAudienceGrant, WorkOrderParent};

    let shared = key("historical-receipt");
    let mut winner = offered("stored-winner", shared.as_str(), proposed(), 1);
    // Use the fixture writer's realm and party, not the SeverGraph defaults.
    let realm = winner.realm_id.clone();
    let ns = winner.namespace.clone();
    let base = WorkGraphService::with_scope(graph.store.clone(), realm.clone(), ns.clone());
    let actor = principal_actor("ops");
    assert_eq!(actor.party(), &winner.offerer);
    graph.store.opt_into_named_audiences().await.unwrap();
    let team = WorkAudience::new("reviewers").unwrap();
    let host = base
        .clone()
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([team.clone()]));
    let parent = claim_for_order(&host, &principal("ops"), "parent of the recorded work").await;
    let parent = host
        .set_audience(None, None, parent.id, parent.revision, Some(team.clone()))
        .await
        .unwrap();
    winner.parent = Some(WorkOrderParent::new(parent.id.clone()));
    winner.decisions[0]
        .identity
        .as_mut()
        .expect("keyed offer")
        .request_digest = digest.to_owned();
    let first = winner.receipt(WorkOrderStep::Offer).unwrap();
    let seed = offer_step(&winner)
        .with_item_condition(WorkOrderItemCondition::new(parent.id, parent.revision));

    let service = base
        .clone()
        .bound_to(actor.clone())
        .with_order_host_facts(graph.facts.clone())
        .with_audience_grant(if given {
            WorkGraphAudienceGrant::member_of([team])
        } else {
            WorkGraphAudienceGrant::outside_every_audience()
        });
    let other = base
        .bound_to(WorkActor::counterpart(exchange(), 4, other_side()))
        .with_order_host_facts(graph.facts.clone());
    let submitted = committed(
        other
            .offer_order(
                from_the_other_side(&principal("ops"), "incoming"),
                key("setup"),
            )
            .await
            .unwrap(),
    );
    let input = WorkOrderInputRequest::new(
        submitted.order_id.clone(),
        submitted.order_version,
        WorkOrderInput::accept(),
    );
    let events = WorkOrderEventQuery::new(realm.clone(), ns.clone());
    let before = graph.store.list_order_events(events.clone()).await.unwrap();
    let items = crate::WorkItemFilter {
        realm_id: Some(realm.clone()),
        namespace: Some(ns.clone()),
        ..Default::default()
    };
    let items_before = graph.store.list_items(items.clone()).await.unwrap();
    assert!(
        graph
            .store
            .get_order_input(&realm, &ns, actor.party(), &shared)
            .await
            .unwrap()
            .is_none()
    );
    let store = graph.store.clone();
    graph.facts.after_answer(
        "exchange",
        Box::pin(async move {
            assert!(matches!(
                store.commit_order_step(seed).await.unwrap(),
                WorkOrderStepOutcome::Committed(_)
            ));
        }),
    );

    let check = |answer: Result<WorkOrderOutcome, WorkOrderError>,
                 submitted: Option<&WorkOrderId>| {
        let error =
            answer.expect_err("an unclassifiable receipt is neither a replay nor a named conflict");
        if given {
            if future_form {
                assert!(
                    matches!(&error, WorkOrderError::DigestFormUnknown { form } if form == "v2"),
                    "{error}"
                );
            } else {
                assert!(matches!(error, WorkOrderError::DigestMalformed), "{error}");
            }
        } else if let Some(submitted) = submitted {
            assert!(
                matches!(&error, WorkOrderError::Refused(WorkOrderRefusal::OrderNotFound { order_id })
                if order_id == submitted),
                "{error}"
            );
        } else {
            assert!(
                matches!(&error, WorkOrderError::Graph(WorkGraphError::Conflict(detail))
                if detail == &format!("work order admission key `{shared}` is already used")),
                "{error}"
            );
        }
    };
    if racing_offer {
        check(
            service
                .offer_order(to_the_other_side(), shared.clone())
                .await,
            None,
        );
    } else {
        check(
            service.order_input(input.clone(), shared.clone()).await,
            Some(&submitted.order_id),
        );
    }
    check(
        service
            .offer_order(to_the_other_side(), shared.clone())
            .await,
        None,
    );
    check(
        service.order_input(input, shared.clone()).await,
        Some(&submitted.order_id),
    );

    assert_eq!(
        graph
            .store
            .get_order_input(&realm, &ns, actor.party(), &shared)
            .await
            .unwrap(),
        Some(first)
    );
    let after = graph.store.list_order_events(events).await.unwrap();
    assert_eq!(after.len(), before.len() + 1);
    assert!(after.starts_with(&before));
    assert_eq!(after.last().unwrap().order, winner);
    assert_eq!(graph.store.list_items(items).await.unwrap(), items_before);
}

/// Item audience is independent of order standing. Make five real offers to
/// one acceptor, then hide the first, middle and last in the store's actual
/// page order. This also covers ties in creation time without sleeping.
#[tokio::test]
async fn a_partys_order_inputs_and_page_cursors_respect_the_subject_audience() {
    use crate::{WorkAudience, WorkGraphAudienceGrant};

    for graph in SeverGraph::both(RowFacts::default) {
        graph
            .store
            .opt_into_named_audiences()
            .await
            .expect("enable audiences");
        let audience = WorkAudience::new("reviewers").expect("audience");
        let host = graph
            .unbound()
            .with_audience_grant(WorkGraphAudienceGrant::host().assigning([audience.clone()]));
        let offerer = graph.as_principal("alice");
        let acceptor = graph.as_principal("bob");
        let inside = acceptor
            .clone()
            .with_audience_grant(WorkGraphAudienceGrant::member_of([audience.clone()]));
        let outside =
            acceptor.with_audience_grant(WorkGraphAudienceGrant::outside_every_audience());
        let mut subjects = BTreeMap::new();
        for n in 0..5 {
            let item = host
                .create(create(&format!("review {n}")))
                .await
                .expect("create");
            let item = host
                .claim(ClaimWorkItemRequest {
                    id: item.id,
                    realm_id: None,
                    namespace: None,
                    expected_revision: item.revision,
                    owner: WorkOwner::new(principal("alice")),
                    lease_seconds: None,
                    lease_expires_at: None,
                })
                .await
                .expect("claim");
            let offer = committed(
                offerer
                    .offer_order(
                        offer_to(&principal("bob"), &item),
                        key(&format!("offer-{n}")),
                    )
                    .await
                    .expect("offer"),
            );
            subjects.insert(offer.order_id, item);
        }
        let all = page(&outside, WorkOrderFilter::default()).await;
        assert_eq!(all.len(), 5, "{}", graph.on);
        for i in [0, 2, 4] {
            let item = &subjects[&all[i].id];
            host.set_audience(
                None,
                None,
                item.id.clone(),
                item.revision,
                Some(audience.clone()),
            )
            .await
            .expect("change only the subject audience");
        }

        let before = graph.stored_orders().await;
        let ledger = graph.ledger().await;
        let hidden = &all[0];
        assert_eq!(read(&inside, &hidden.id).await.id, hidden.id);
        for id in [hidden.id.clone(), WorkOrderId::generated()] {
            let expected = WorkOrderRefusal::OrderNotFound {
                order_id: id.clone(),
            };
            assert!(matches!(outside.get_order(&id).await,
                Err(WorkOrderError::Refused(reason)) if reason == expected));
            let input = WorkOrderInputRequest::new(id, hidden.version, WorkOrderInput::accept());
            assert_eq!(
                refusal(outside.order_input(input, key("unseen")).await),
                expected
            );
        }
        assert_eq!(graph.stored_orders().await, before);
        assert_eq!(graph.ledger().await, ledger);

        let mut filter = WorkOrderFilter {
            limit: Some(1),
            ..Default::default()
        };
        let (first, cursor) = outside
            .orders_page(filter.clone())
            .await
            .expect("first page");
        assert_eq!(
            first.into_iter().map(|order| order.id).collect::<Vec<_>>(),
            [all[1].id.clone()]
        );
        filter.cursor = Some(cursor.expect("one further visible order"));
        let (second, cursor) = outside.orders_page(filter).await.expect("second page");
        assert_eq!(
            second.into_iter().map(|order| order.id).collect::<Vec<_>>(),
            [all[3].id.clone()]
        );
        assert!(cursor.is_none(), "a hidden suffix is not another page");
    }
}

/// The host's sever is asked by the host and by nobody else: a service
/// bound to an actor makes none though the host's origin is bound on it
/// (a member, a party of the half, a marked operator, the other side), and
/// a service without that origin makes none, bound or not. Each is no input
/// of an order; nothing is written, and none of them is answered a sever
/// the host made.
#[tokio::test]
async fn only_the_host_bound_to_no_actor_makes_the_host_s_sever() {
    let facts = || RowFacts::default().with_member(&member("liaison"), Some(seat(3)));
    for graph in SeverGraph::both(facts) {
        let on = graph.on;
        let halves = [
            graph.offered_sending_half(&exchange()).await,
            graph
                .accepted_receiving_half(&exchange(), &principal_actor("alice"))
                .await,
        ];
        let liaison = WorkActor::mob_member(member("liaison"), seat(3)).expect("member");
        let askers = || {
            let bind = |service: WorkGraphService| {
                service.with_sever_origin(WorkOrderSeverOrigin::ThisHost, exchange())
            };
            vec![
                ("a member, origin bound", bind(graph.bound(liaison.clone()))),
                (
                    "a party of the half, origin bound",
                    bind(graph.as_principal("alice")),
                ),
                (
                    "a marked operator, origin bound",
                    bind(graph.as_principal("ops").as_order_operator()),
                ),
                (
                    "the other side, origin bound",
                    bind(graph.bound(WorkActor::counterpart(exchange(), 4, other_side()))),
                ),
                ("nobody, no origin", graph.unbound()),
                (
                    "a party of the half, no origin",
                    graph.as_principal("alice"),
                ),
                ("a member, no origin", graph.bound(liaison.clone())),
            ]
        };
        let asked_by_all = |request: SeverWorkOrderRequest, when: &'static str| {
            let askers = askers();
            async move {
                for (who, service) in askers {
                    let answer = service.sever_order(request.clone()).await;
                    assert!(
                        matches!(
                            answer,
                            Err(WorkOrderError::Graph(WorkGraphError::InvalidTransition(_)))
                        ),
                        "{on}: {who}, {when}: {answer:?}"
                    );
                }
            }
        };

        for half in halves {
            let request = sever_of(&half.order_id, "withdrawal-7");
            let orders = graph.stored_orders().await;
            let ledger = graph.ledger().await;
            asked_by_all(request.clone(), "on a live half").await;
            assert_eq!(
                graph.stored_orders().await,
                orders,
                "{on}: nothing is written"
            );
            assert_eq!(graph.ledger().await, ledger, "{on}");

            // The host makes it. The same request from any of them is
            // still no input: the host's receipt is answered to the host
            // alone.
            committed(
                graph
                    .host()
                    .sever_order(request.clone())
                    .await
                    .expect("the host severs the half"),
            );
            let orders = graph.stored_orders().await;
            let ledger = graph.ledger().await;
            asked_by_all(request, "after the host's sever").await;
            assert_eq!(graph.stored_orders().await, orders, "{on}");
            assert_eq!(graph.ledger().await, ledger, "{on}");
        }
    }
}

/// A sever the other host carried through an exchange is not served by
/// this build: the origin of such a sever answers that the operation is
/// not served, for a live half and for any other id, and writes nothing.
#[tokio::test]
async fn a_sever_carried_from_the_other_host_is_not_served() {
    for graph in SeverGraph::both(RowFacts::default) {
        let on = graph.on;
        let half = graph.offered_sending_half(&exchange()).await;
        let carried = graph
            .unbound()
            .with_sever_origin(WorkOrderSeverOrigin::carried(exchange(), 4), exchange());
        let orders = graph.stored_orders().await;
        let ledger = graph.ledger().await;
        for order_id in [half.order_id.clone(), WorkOrderId::generated()] {
            assert_eq!(
                refusal(
                    carried
                        .sever_order(sever_of(&order_id, "their-withdrawal-1"))
                        .await
                ),
                WorkOrderRefusal::OperationNotServed {
                    operation: WorkOrderOperation::Sever
                },
                "{on}"
            );
        }
        assert_eq!(graph.stored_orders().await, orders, "{on}");
        assert_eq!(graph.ledger().await, ledger, "{on}");
    }
}

/// What a member's service is shown of `order_id`, by every read it has:
/// the service's two reads and the three read tools, the two lists in both
/// of their answer forms. Each is the number of
/// orders shown; the two reads by id are `1` for an order and `0` for
/// "no such order".
async fn orders_shown(service: &WorkGraphService, order_id: &WorkOrderId) -> Vec<(String, usize)> {
    let mut shown = Vec::new();
    let by_id = match service.get_order(order_id).await {
        Ok(_) => 1,
        Err(WorkOrderError::Refused(WorkOrderRefusal::OrderNotFound { .. })) => 0,
        Err(other) => panic!("the read by id answered {other:?}"),
    };
    shown.push(("get_order".to_string(), by_id));
    for (what, filter) in [
        ("orders_page", WorkOrderFilter::default()),
        (
            "orders_page of the exchange",
            WorkOrderFilter {
                exchange: Some(exchange()),
                ..WorkOrderFilter::default()
            },
        ),
    ] {
        shown.push((what.to_string(), page(service, filter).await.len()));
    }
    let tool_by_id = match crate::handle_work_order_tools_call(
        service,
        "workgraph_order_get",
        &serde_json::json!({ "order_id": order_id }),
    )
    .await
    {
        Ok(_) => 1,
        Err(crate::WorkOrderToolError::Refused(WorkOrderRefusal::OrderNotFound { .. })) => 0,
        Err(other) => panic!("the get tool answered {other:?}"),
    };
    shown.push(("workgraph_order_get".to_string(), tool_by_id));
    // Each list tool in both of its answer forms: the short rows it
    // answers where no form is stated, and the whole orders.
    for tool in ["workgraph_order_list", "workgraph_order_pending"] {
        for (form, arguments, member) in [
            ("rows", serde_json::json!({}), "rows"),
            ("whole", serde_json::json!({ "answer": "full" }), "orders"),
        ] {
            let answer = crate::handle_work_order_tools_call(service, tool, &arguments)
                .await
                .expect("a page");
            let orders = answer[member]
                .as_array()
                .unwrap_or_else(|| panic!("{tool} answers `{member}`: {answer}"))
                .len();
            shown.push((format!("{tool} ({form})"), orders));
        }
    }
    shown
}

/// A sever makes no order newly visible. The half was accepted by a mob
/// member in one seat; a member seated again under the same name is
/// another party, and is shown no order of the severed pair by any read or
/// read tool, before the host's sever and after it. The seat the order was
/// made with still reads it, as severed.
#[tokio::test]
async fn a_member_seated_again_is_shown_no_order_of_a_severed_pair() {
    let reviewer = member("reviewer");
    let facts = || {
        RowFacts::default()
            .with_member(&member("reviewer"), Some(seat(1)))
            .with_apply(
                &member("reviewer"),
                WorkOfferApplyFact::AppliedInThisLoad(seat(1)),
            )
    };
    for graph in SeverGraph::both(facts) {
        let on = graph.on;
        let first_seat = WorkActor::mob_member(reviewer.clone(), seat(1)).expect("member");
        let accepted = graph
            .accepted_receiving_half(&exchange(), &first_seat)
            .await;
        let holder = graph.bound(first_seat.clone());
        assert_eq!(
            read(&holder, &accepted.order_id).await.state,
            WorkOrderState::Accepted,
            "{on}"
        );

        // The member is seated again.
        graph.facts.seat(&reviewer, Some(seat(2)));
        let seated_again =
            graph.bound(WorkActor::mob_member(reviewer.clone(), seat(2)).expect("member"));
        let before = orders_shown(&seated_again, &accepted.order_id).await;
        assert_eq!(before.len(), 8, "{on}: every read was asked");
        assert!(
            before.iter().all(|(_, orders)| *orders == 0),
            "{on}: before the sever: {before:?}"
        );

        committed(
            graph
                .host()
                .sever_order(sever_of(&accepted.order_id, "withdrawal-7"))
                .await
                .expect("the host severs the half"),
        );
        let after = orders_shown(&seated_again, &accepted.order_id).await;
        assert_eq!(after, before, "{on}: after the sever");

        // The seat the order was made with reads it, as severed.
        let as_first_seat = read(&holder, &accepted.order_id).await;
        assert_eq!(as_first_seat.state, WorkOrderState::Severed, "{on}");
        assert_eq!(
            orders_shown(&holder, &accepted.order_id).await[0],
            ("get_order".to_string(), 1),
            "{on}"
        );
    }
}

/// The host's sever on a SQLite file: the decision of no party, with the
/// derived key as its identity and no key row, is stored and read back.
/// The repeat is answered with the first receipt from the file opened
/// again, the half's party reads the cause and no key there, and another
/// reference is refused.
#[tokio::test]
async fn the_host_s_sever_and_its_repeat_hold_on_a_sqlite_file_opened_again() {
    let dir = tempfile::tempdir().expect("directory");
    let path = dir.path().join("work.sqlite");
    let facts = Arc::new(RowFacts::default());
    facts.exchange(&exchange(), Some(4));
    let open = || -> Arc<dyn WorkGraphStore> {
        Arc::new(crate::SqliteWorkGraphStore::open(&path).expect("open the file"))
    };
    let service = |store: &Arc<dyn WorkGraphStore>| {
        WorkGraphService::with_scope(store.clone(), REALM, WorkNamespace::default())
    };
    let host = |store: &Arc<dyn WorkGraphStore>| {
        service(store).with_sever_origin(WorkOrderSeverOrigin::ThisHost, exchange())
    };
    let alice = |store: &Arc<dyn WorkGraphStore>| {
        let host_facts: Arc<dyn WorkOrderHostFacts> = facts.clone();
        service(store)
            .bound_to(principal_actor("alice"))
            .with_order_host_facts(host_facts)
    };

    let store = open();
    let offered = committed(
        alice(&store)
            .offer_order(
                OfferWorkOrderRequest::assign(
                    WorkOrderDesignation::counterpart(exchange(), other_side()),
                    ProposedWorkItem::new("look into the report"),
                ),
                key("out-1"),
            )
            .await
            .expect("alice offers to the other side"),
    );
    let request = sever_of(&offered.order_id, "withdrawal-7");
    let first = committed(
        host(&store)
            .sever_order(request.clone())
            .await
            .expect("the host severs the half"),
    );
    assert_eq!(
        (first.state, first.order_version, first.step),
        (WorkOrderState::Severed, 2, WorkOrderStep::Decision)
    );
    drop(store);

    // The file opened again.
    let store = open();
    match host(&store)
        .sever_order(request)
        .await
        .expect("the repeat is answered")
    {
        WorkOrderOutcome::Replayed { receipt } => assert_eq!(receipt, first),
        other => panic!("expected the first receipt again, got {other:?}"),
    }
    let as_offerer = read(&alice(&store), &offered.order_id).await;
    assert_eq!(
        (as_offerer.state, as_offerer.version),
        (WorkOrderState::Severed, 2)
    );
    let end = as_offerer.decisions.last().expect("the sever's decision");
    assert_eq!(
        end.sever_cause,
        Some(WorkOrderSeverCause::ExchangeWithdrawn)
    );
    assert!(end.actor.is_none());
    assert!(end.identity.is_none());
    let again = refusal(
        host(&store)
            .sever_order(sever_of(&offered.order_id, "withdrawal-8"))
            .await,
    );
    assert!(
        matches!(
            again,
            WorkOrderRefusal::OrderStateMismatch {
                state: WorkOrderState::Severed,
                ..
            }
        ),
        "{again:?}"
    );
    let events = store
        .list_order_events(WorkOrderEventQuery::new(REALM, WorkNamespace::default()))
        .await
        .expect("order ledger");
    assert_eq!(
        events.iter().map(|event| event.kind).collect::<Vec<_>>(),
        vec![WorkOrderEventKind::Offered, WorkOrderEventKind::Severed]
    );
}

/// A host that could not hold its answers across the write says so, and
/// that is "ask again", not "the authority is not live": the input is
/// answered `authority_not_known`, nothing is written, no key is recorded,
/// the order stays where it was at its version, and the same input under
/// the same key is admitted once the host can hold. A hold in which an
/// answer no longer stands is still answered `authority_not_live`. On the
/// Memory store and on a SQLite file.
#[tokio::test]
async fn a_hold_the_host_could_not_keep_is_answered_ask_again_and_a_hold_not_current_is_not_live() {
    for graph in SeverGraph::both(RowFacts::default) {
        let on = graph.on;
        let alice = graph.as_principal("alice");
        let other = graph.bound(WorkActor::counterpart(exchange(), 4, other_side()));

        // What a hold that ran nothing leaves: the orders, the ledger and
        // the notices as they were, and the hold was tried once.
        async fn refused_in_the_hold<Attempt, Answer>(
            graph: &SeverGraph,
            says: crate::WorkOrderHoldAnswer,
            step: &str,
            attempt: Attempt,
        ) -> WorkOrderRefusal
        where
            Attempt: Fn() -> Answer,
            Answer: Future<Output = Result<WorkOrderOutcome, WorkOrderError>>,
        {
            let on = graph.on;
            let orders = graph.stored_orders().await;
            let ledger = graph.ledger().await;
            let told = graph.facts.moved().len();
            let tried = graph.facts.holds_said();
            graph.facts.hold_says(Some(says));
            let refused = refusal(attempt().await);
            graph.facts.hold_says(None);
            assert_eq!(
                graph.facts.holds_said(),
                tried + 1,
                "{on}, {step}: the read was made and the hold was tried once"
            );
            assert_eq!(
                graph.stored_orders().await,
                orders,
                "{on}, {step}: nothing is written"
            );
            assert_eq!(graph.ledger().await, ledger, "{on}, {step}");
            assert_eq!(
                graph.facts.moved().len(),
                told,
                "{on}, {step}: no move was told"
            );
            refused
        }

        // An offer to the other side: not known, then the same key.
        assert_eq!(
            refused_in_the_hold(
                &graph,
                crate::WorkOrderHoldAnswer::CouldNotHold,
                "an offer to the other side",
                || alice.offer_order(to_the_other_side(), key("out-1")),
            )
            .await,
            WorkOrderRefusal::AuthorityNotKnown,
            "{on}"
        );
        assert!(graph.stored_orders().await.is_empty(), "{on}");
        committed(
            alice
                .offer_order(to_the_other_side(), key("out-1"))
                .await
                .expect("the same offer, under the same key, once the host can hold"),
        );

        // The acceptance of a receiving half.
        let received = committed(
            other
                .offer_order(
                    from_the_other_side(&principal("alice"), "their-order-1"),
                    key("in-1"),
                )
                .await
                .expect("the other side's offer"),
        );
        let pending = read(&alice, &received.order_id).await;
        assert_eq!(
            refused_in_the_hold(
                &graph,
                crate::WorkOrderHoldAnswer::CouldNotHold,
                "the acceptance of a receiving half",
                || alice.order_input(acceptance_of(&pending), key("accept-1")),
            )
            .await,
            WorkOrderRefusal::AuthorityNotKnown,
            "{on}"
        );
        let still = read(&alice, &received.order_id).await;
        assert_eq!(still.state, WorkOrderState::Offered, "{on}");
        assert_eq!(still.version, pending.version, "{on}");

        // An answer that no longer stands is not that: not live.
        assert_eq!(
            refused_in_the_hold(
                &graph,
                crate::WorkOrderHoldAnswer::NotCurrent,
                "an acceptance whose answer no longer stands",
                || alice.order_input(acceptance_of(&pending), key("accept-2")),
            )
            .await,
            WorkOrderRefusal::AuthorityNotLive,
            "{on}"
        );

        // The first acceptance, under its own key, once the host can hold:
        // no receipt was recorded for a hold that could not be kept.
        committed(
            alice
                .order_input(acceptance_of(&pending), key("accept-1"))
                .await
                .expect("the same acceptance, under the same key"),
        );
        assert_eq!(
            read(&alice, &received.order_id).await.state,
            WorkOrderState::Accepted,
            "{on}"
        );

        // A host that ran the commit and then says it could not hold: the
        // write is the fact. The step is the step's own outcome, the order
        // is stored and its move is told, whatever the host said after.
        let stored = graph.stored_orders().await.len();
        let told = graph.facts.moved().len();
        let tried = graph.facts.holds_said();
        graph
            .facts
            .hold_runs_the_commit_and_then_says(Some(crate::WorkOrderHoldAnswer::CouldNotHold));
        let written = committed(
            alice
                .offer_order(to_the_other_side(), key("out-2"))
                .await
                .expect("a commit the host ran is the step's own outcome"),
        );
        graph.facts.hold_runs_the_commit_and_then_says(None);
        assert_eq!(
            graph.facts.holds_said(),
            tried + 1,
            "{on}: the host answered \"could not hold\" after its commit"
        );
        assert_eq!(graph.stored_orders().await.len(), stored + 1, "{on}");
        assert_eq!(
            graph.facts.moved().len(),
            told + 1,
            "{on}: the move is told"
        );
        assert_eq!(
            read(&alice, &written.order_id).await.state,
            WorkOrderState::Offered,
            "{on}"
        );
    }
}

/// A host that could not read, now, whether the holder's seat ended says
/// "not known", and that is "ask again": the sever is answered
/// `authority_not_known`, nothing is written, no key is recorded, the order
/// stays accepted, and the same sever under the same key is admitted once
/// the host knows the seat ended. A host whose record does not say that the
/// seat ended ("cannot tell") is still answered `authority_not_live`. On the
/// Memory store and on a SQLite file.
#[tokio::test]
async fn a_seat_end_the_host_cannot_read_now_is_answered_ask_again_and_one_its_record_does_not_say_is_not_live()
 {
    let reviewer = member("reviewer");
    let facts = || {
        RowFacts::default()
            .with_member(&reviewer, Some(seat(1)))
            .with_apply(&reviewer, WorkOfferApplyFact::AppliedInThisLoad(seat(1)))
    };
    for graph in SeverGraph::both(facts) {
        let on = graph.on;
        let other = graph.bound(WorkActor::counterpart(exchange(), 4, other_side()));
        let holder = graph.bound(WorkActor::mob_member(reviewer.clone(), seat(1)).expect("member"));
        let offered = committed(
            other
                .offer_order(from_the_other_side(&reviewer, "their-order-1"), key("in-1"))
                .await
                .expect("the other side offers to the reviewer"),
        );
        let pending = read(&holder, &offered.order_id).await;
        let accepted = committed(
            holder
                .order_input(acceptance_of(&pending), key("accept-1"))
                .await
                .expect("the reviewer accepts"),
        );
        let ops = graph.as_principal("ops").as_order_operator();
        let order = read(&ops, &accepted.order_id).await;
        assert_eq!(order.state, WorkOrderState::Accepted, "{on}");

        let stored = graph.stored_orders().await;
        let ledger = graph.ledger().await;
        let told = graph.facts.moved().len();

        // The host cannot read its record of that seat now: ask again.
        graph.facts.seat_end_not_known(&reviewer, seat(1), true);
        assert_eq!(
            refusal(ops.order_input(sever_at(&order), key("sever-1")).await),
            WorkOrderRefusal::AuthorityNotKnown,
            "{on}"
        );
        graph.facts.seat_end_not_known(&reviewer, seat(1), false);
        assert_eq!(
            graph.stored_orders().await,
            stored,
            "{on}: nothing is written"
        );
        assert_eq!(graph.ledger().await, ledger, "{on}");
        assert_eq!(graph.facts.moved().len(), told, "{on}: no move was told");

        // The host read its record, and it does not say the seat ended:
        // that is not "ask again".
        assert_eq!(
            refusal(ops.order_input(sever_at(&order), key("sever-2")).await),
            WorkOrderRefusal::AuthorityNotLive,
            "{on}"
        );
        assert_eq!(
            graph.stored_orders().await,
            stored,
            "{on}: nothing is written"
        );

        // The member is seated anew and the host knows the first seat to
        // have ended: the first sever, under its own key, is admitted. No
        // receipt was recorded for a seat end that was not known.
        graph.facts.seat(&reviewer, Some(seat(2)));
        graph.facts.end_seat(&reviewer, seat(1));
        let severed = committed(
            ops.order_input(sever_at(&order), key("sever-1"))
                .await
                .expect("the same sever, under the same key"),
        );
        assert_eq!(severed.state, WorkOrderState::Severed, "{on}");
        assert_eq!(severed.input, WorkOrderInputKind::Sever, "{on}");
    }
}

/// The host answers of the rows of a seat the host cannot read now: the
/// reviewer sits in seat 1, and the operator's apply stands on that seat.
fn reviewer_seated() -> RowFacts {
    RowFacts::default()
        .with_member(&member("reviewer"), Some(seat(1)))
        .with_apply(
            &member("reviewer"),
            WorkOfferApplyFact::AppliedInThisLoad(seat(1)),
        )
}

/// One input made while the host cannot read the seat of `member`: it is
/// answered `authority_not_known`; the host was asked for the seat, and
/// for the apply as well where the input asks one (`asks_apply`), whatever
/// the seat's answer was; and nothing is written: the orders, the ledger
/// and the notices are as they were.
async fn refused_for_a_seat_not_known<Attempt, Answer>(
    graph: &SeverGraph,
    member: &WorkOwnerKey,
    asks_apply: bool,
    step: &str,
    attempt: Attempt,
) where
    Attempt: Fn() -> Answer,
    Answer: Future<Output = Result<WorkOrderOutcome, WorkOrderError>>,
{
    let on = graph.on;
    let orders = graph.stored_orders().await;
    let ledger = graph.ledger().await;
    let told = graph.facts.moved().len();
    let asked_before = graph.facts.asked().len();
    graph.facts.seat_not_known(member, true);
    let refused = refusal(attempt().await);
    graph.facts.seat_not_known(member, false);
    assert_eq!(
        refused,
        WorkOrderRefusal::AuthorityNotKnown,
        "{on}, {step}: a seat the host could not read is \"ask again\", never \"no seat\""
    );
    let asked = graph.facts.asked().split_off(asked_before);
    assert!(
        asked.contains(&format!("seat {}", member.canonical())),
        "{on}, {step}: the host was asked for the seat: {asked:?}"
    );
    assert_eq!(
        asked.contains(&format!("apply {}", member.canonical())),
        asks_apply,
        "{on}, {step}: the apply is asked where the input asks one, whatever the seat's answer \
         was: {asked:?}"
    );
    assert_eq!(
        graph.stored_orders().await,
        orders,
        "{on}, {step}: nothing is written"
    );
    assert_eq!(graph.ledger().await, ledger, "{on}, {step}");
    assert_eq!(
        graph.facts.moved().len(),
        told,
        "{on}, {step}: no move was told"
    );
}

/// The offer `request` of `offerer` to the reviewer: while the host cannot
/// read the reviewer's seat it is answered `authority_not_known`, with
/// both of the member's answers asked and nothing written; while the host
/// reads that it seats no reviewer it is answered `authority_not_live`;
/// and once the host reads the seat, the first offer, under its own key,
/// is admitted and pins the seat the host read.
async fn offered_while_the_acceptor_s_seat_is_not_known(
    graph: &SeverGraph,
    offerer: &WorkGraphService,
    request: &OfferWorkOrderRequest,
    what: &str,
) {
    let on = graph.on;
    let reviewer = member("reviewer");
    refused_for_a_seat_not_known(graph, &reviewer, true, what, || {
        offerer.offer_order(request.clone(), key("offer-1"))
    })
    .await;
    assert!(graph.stored_orders().await.is_empty(), "{on}, {what}");

    // The host read its record, and it seats no such member: that is not
    // "ask again".
    graph.facts.seat(&reviewer, None);
    assert_eq!(
        refusal(offerer.offer_order(request.clone(), key("offer-2")).await),
        WorkOrderRefusal::AuthorityNotLive,
        "{on}, {what}"
    );
    graph.facts.seat(&reviewer, Some(seat(1)));
    assert!(graph.stored_orders().await.is_empty(), "{on}, {what}");

    // The first offer, under its own key, once the host can read the seat:
    // no receipt was recorded for a seat that was not known.
    let offered = committed(
        offerer
            .offer_order(request.clone(), key("offer-1"))
            .await
            .expect("the same offer, under the same key"),
    );
    let seated = graph.bound(WorkActor::mob_member(reviewer, seat(1)).expect("member"));
    assert_eq!(
        read(&seated, &offered.order_id).await.acceptor.seat(),
        Some(seat(1)),
        "{on}, {what}: the offer pins the seat the host read"
    );
}

/// A host that could not read, now, which seat a member holds says "not
/// known", and that is "ask again", never "no seat": the member's own
/// input, here its accept, is answered `authority_not_known`, nothing is
/// written, no key is recorded, the order stays offered at its version,
/// and the same accept under the same key is admitted once the host can
/// read the seat. A host that read that it seats no such member is still
/// answered `authority_not_live`. On the Memory store and on a SQLite
/// file.
#[tokio::test]
async fn an_actor_s_own_seat_the_host_cannot_read_now_is_answered_ask_again() {
    for graph in SeverGraph::both(reviewer_seated) {
        let on = graph.on;
        let reviewer = member("reviewer");
        let alice = graph.as_principal("alice");
        let holder = graph.bound(WorkActor::mob_member(reviewer.clone(), seat(1)).expect("member"));
        let offered = committed(
            alice
                .offer_order(
                    OfferWorkOrderRequest::assign(
                        WorkOrderDesignation::local(reviewer.clone()),
                        ProposedWorkItem::new("look into the report"),
                    ),
                    key("offer-1"),
                )
                .await
                .expect("alice offers to the reviewer"),
        );
        let pending = read(&holder, &offered.order_id).await;

        // An accept asks the acceptor's own seat, and no apply.
        refused_for_a_seat_not_known(&graph, &reviewer, false, "the member's own accept", || {
            holder.order_input(acceptance_of(&pending), key("accept-1"))
        })
        .await;
        let still = read(&holder, &offered.order_id).await;
        assert_eq!(still.state, WorkOrderState::Offered, "{on}");
        assert_eq!(still.version, pending.version, "{on}");

        // The host read its record, and it seats no such member: that is
        // not "ask again".
        graph.facts.seat(&reviewer, None);
        assert_eq!(
            refusal(
                holder
                    .order_input(acceptance_of(&pending), key("accept-2"))
                    .await
            ),
            WorkOrderRefusal::AuthorityNotLive,
            "{on}"
        );
        graph.facts.seat(&reviewer, Some(seat(1)));

        // The first accept, under its own key, once the host can read the
        // seat: no receipt was recorded for a seat that was not known.
        let accepted = committed(
            holder
                .order_input(acceptance_of(&pending), key("accept-1"))
                .await
                .expect("the same accept, under the same key"),
        );
        assert_eq!(accepted.state, WorkOrderState::Accepted, "{on}");
    }
}

/// An offer of new work to a mob member whose seat the host cannot read
/// now is answered `authority_not_known`: the apply is asked all the same,
/// nothing is written, no key is recorded, and the same offer under the
/// same key is admitted once the host can read the seat. A member the host
/// read no seat for is still `authority_not_live`. On the Memory store and
/// on a SQLite file.
#[tokio::test]
async fn an_offer_to_a_member_whose_seat_the_host_cannot_read_now_is_answered_ask_again() {
    for graph in SeverGraph::both(reviewer_seated) {
        let alice = graph.as_principal("alice");
        let request = OfferWorkOrderRequest::assign(
            WorkOrderDesignation::local(member("reviewer")),
            ProposedWorkItem::new("look into the report"),
        );
        offered_while_the_acceptor_s_seat_is_not_known(
            &graph,
            &alice,
            &request,
            "an offer of new work to a member",
        )
        .await;
    }
}

/// The same for the transfer of an item to a mob member that would hold it
/// next: a successor whose seat the host cannot read now is answered
/// `authority_not_known`, and the item stays with its holder at its
/// revision, so the same transfer under the same key is admitted once the
/// host can read the seat. On the Memory store and on a SQLite file.
#[tokio::test]
async fn a_transfer_to_a_member_whose_seat_the_host_cannot_read_now_is_answered_ask_again() {
    for graph in SeverGraph::both(reviewer_seated) {
        let unbound = graph.unbound();
        let item = unbound.create(create("review")).await.expect("create item");
        let item = unbound
            .claim(ClaimWorkItemRequest {
                id: item.id,
                realm_id: None,
                namespace: None,
                expected_revision: item.revision,
                owner: WorkOwner::new(principal("alice")),
                lease_seconds: None,
                lease_expires_at: None,
            })
            .await
            .expect("claim item");
        let alice = graph.as_principal("alice");
        offered_while_the_acceptor_s_seat_is_not_known(
            &graph,
            &alice,
            &offer_to(&member("reviewer"), &item),
            "a transfer to a member",
        )
        .await;
    }
}

/// The same for the offer the other side of an exchange makes to a mob
/// member of this graph, the receiving half a host's carrier writes: a
/// member whose seat the host cannot read now is answered
/// `authority_not_known`, no half is written, and the same offer under the
/// same key is admitted once the host can read the seat. On the Memory
/// store and on a SQLite file.
#[tokio::test]
async fn the_other_side_s_offer_to_a_member_whose_seat_is_not_known_is_answered_ask_again() {
    for graph in SeverGraph::both(reviewer_seated) {
        let other = graph.bound(WorkActor::counterpart(exchange(), 4, other_side()));
        offered_while_the_acceptor_s_seat_is_not_known(
            &graph,
            &other,
            &from_the_other_side(&member("reviewer"), "their-order-1"),
            "the other side's offer to a member",
        )
        .await;
    }
}

/// One offer to `member` made while the host cannot read how the member
/// stands under its declaration: it is answered `authority_not_known`;
/// the host was asked for the seat and for the apply; and nothing is
/// written: the orders, the ledger and the notices are as they were.
async fn refused_for_an_apply_not_known<Attempt, Answer>(
    graph: &SeverGraph,
    member: &WorkOwnerKey,
    step: &str,
    attempt: Attempt,
) where
    Attempt: Fn() -> Answer,
    Answer: Future<Output = Result<WorkOrderOutcome, WorkOrderError>>,
{
    let on = graph.on;
    let orders = graph.stored_orders().await;
    let ledger = graph.ledger().await;
    let told = graph.facts.moved().len();
    let asked_before = graph.facts.asked().len();
    graph.facts.apply_not_known(member, true);
    let refused = refusal(attempt().await);
    graph.facts.apply_not_known(member, false);
    assert_eq!(
        refused,
        WorkOrderRefusal::AuthorityNotKnown,
        "{on}, {step}: an apply the host could not read is \"ask again\", never \"not applied\""
    );
    let asked = graph.facts.asked().split_off(asked_before);
    let seat_asked = asked
        .iter()
        .position(|question| *question == format!("seat {}", member.canonical()));
    let apply_asked = asked
        .iter()
        .position(|question| *question == format!("apply {}", member.canonical()));
    assert!(
        seat_asked.is_some() && seat_asked < apply_asked,
        "{on}, {step}: the host was asked for the seat and then for the apply: {asked:?}"
    );
    assert_eq!(
        graph.stored_orders().await,
        orders,
        "{on}, {step}: nothing is written"
    );
    assert_eq!(graph.ledger().await, ledger, "{on}, {step}");
    assert_eq!(
        graph.facts.moved().len(),
        told,
        "{on}, {step}: no move was told"
    );
}

/// The offer `request` of `offerer` to the reviewer: while the host cannot
/// read how the reviewer stands under its declaration it is answered
/// `authority_not_known`, with both of the member's answers asked and
/// nothing written; while the host reads that no apply stands it is
/// answered `authority_not_live`; and once the host reads the apply, the
/// first offer, under its own key, is admitted and pins the seat the apply
/// reached.
async fn offered_while_the_acceptor_s_apply_is_not_known(
    graph: &SeverGraph,
    offerer: &WorkGraphService,
    request: &OfferWorkOrderRequest,
    what: &str,
) {
    let on = graph.on;
    let reviewer = member("reviewer");
    refused_for_an_apply_not_known(graph, &reviewer, what, || {
        offerer.offer_order(request.clone(), key("offer-1"))
    })
    .await;
    assert!(graph.stored_orders().await.is_empty(), "{on}, {what}");

    // The host read its declaration, and no apply stands for the member:
    // that is not "ask again".
    graph.facts.apply(&reviewer, WorkOfferApplyFact::NotApplied);
    assert_eq!(
        refusal(offerer.offer_order(request.clone(), key("offer-2")).await),
        WorkOrderRefusal::AuthorityNotLive,
        "{on}, {what}"
    );
    graph
        .facts
        .apply(&reviewer, WorkOfferApplyFact::AppliedInThisLoad(seat(1)));
    assert!(graph.stored_orders().await.is_empty(), "{on}, {what}");

    // The first offer, under its own key, once the host can read the
    // apply: no receipt was recorded for an apply that was not known.
    let offered = committed(
        offerer
            .offer_order(request.clone(), key("offer-1"))
            .await
            .expect("the same offer, under the same key"),
    );
    let seated = graph.bound(WorkActor::mob_member(reviewer, seat(1)).expect("member"));
    assert_eq!(
        read(&seated, &offered.order_id).await.acceptor.seat(),
        Some(seat(1)),
        "{on}, {what}: the offer pins the seat the apply reached"
    );
}

/// A host that could not read, now, how a member stands under its
/// declaration says "not known", and that is "ask again", never "not
/// applied": an offer of new work to the member is answered
/// `authority_not_known`, nothing is written, no key is recorded, and the
/// same offer under the same key is admitted once the host can read the
/// apply. A member the host read no apply for is still
/// `authority_not_live`. On the Memory store and on a SQLite file.
#[tokio::test]
async fn an_offer_to_a_member_whose_apply_the_host_cannot_read_now_is_answered_ask_again() {
    for graph in SeverGraph::both(reviewer_seated) {
        let alice = graph.as_principal("alice");
        let request = OfferWorkOrderRequest::assign(
            WorkOrderDesignation::local(member("reviewer")),
            ProposedWorkItem::new("look into the report"),
        );
        offered_while_the_acceptor_s_apply_is_not_known(
            &graph,
            &alice,
            &request,
            "an offer of new work to a member",
        )
        .await;
    }
}

/// The same for the transfer of an item to a mob member that would hold it
/// next: a successor whose apply the host cannot read now is answered
/// `authority_not_known`, and the item stays with its holder at its
/// revision, so the same transfer under the same key is admitted once the
/// host can read the apply. On the Memory store and on a SQLite file.
#[tokio::test]
async fn a_transfer_to_a_member_whose_apply_the_host_cannot_read_now_is_answered_ask_again() {
    for graph in SeverGraph::both(reviewer_seated) {
        let unbound = graph.unbound();
        let item = unbound.create(create("review")).await.expect("create item");
        let item = unbound
            .claim(ClaimWorkItemRequest {
                id: item.id,
                realm_id: None,
                namespace: None,
                expected_revision: item.revision,
                owner: WorkOwner::new(principal("alice")),
                lease_seconds: None,
                lease_expires_at: None,
            })
            .await
            .expect("claim item");
        let alice = graph.as_principal("alice");
        offered_while_the_acceptor_s_apply_is_not_known(
            &graph,
            &alice,
            &offer_to(&member("reviewer"), &item),
            "a transfer to a member",
        )
        .await;
    }
}

/// The same for the offer the other side of an exchange makes to a mob
/// member of this graph, the receiving half a host's carrier writes: a
/// member whose apply the host cannot read now is answered
/// `authority_not_known`, no half is written, and the same offer under the
/// same key is admitted once the host can read the apply. On the Memory
/// store and on a SQLite file.
#[tokio::test]
async fn the_other_side_s_offer_to_a_member_whose_apply_is_not_known_is_answered_ask_again() {
    for graph in SeverGraph::both(reviewer_seated) {
        let other = graph.bound(WorkActor::counterpart(exchange(), 4, other_side()));
        offered_while_the_acceptor_s_apply_is_not_known(
            &graph,
            &other,
            &from_the_other_side(&member("reviewer"), "their-order-1"),
            "the other side's offer to a member",
        )
        .await;
    }
}

/// An apply the host cannot read now is answered alike for every key: an
/// offer to a member an apply reached, to a seated member no declaration
/// names, and to a key no member holds each get `authority_not_known`,
/// one value and one wire form, and nothing is written. "Ask again" says
/// nothing about the acceptor: not whether it is seated, and not whether a
/// declaration names it. Once the host reads the apply each is answered
/// by what the host read. On the Memory store and on a SQLite file.
#[tokio::test]
async fn an_apply_the_host_cannot_read_now_is_answered_alike_for_every_key() {
    let facts = || {
        reviewer_seated()
            .with_member(&member("helper"), Some(seat(4)))
            .with_apply(&member("helper"), WorkOfferApplyFact::NotDeclared)
    };
    for graph in SeverGraph::both(facts) {
        let on = graph.on;
        let alice = graph.as_principal("alice");
        let offer_to_the = |name: &str| {
            OfferWorkOrderRequest::assign(
                WorkOrderDesignation::local(member(name)),
                ProposedWorkItem::new("look into the report"),
            )
        };
        let mut answers = Vec::new();
        for name in ["reviewer", "helper", "ghost"] {
            graph.facts.apply_not_known(&member(name), true);
            let answer = refusal(
                alice
                    .offer_order(offer_to_the(name), key(&format!("to-{name}")))
                    .await,
            );
            graph.facts.apply_not_known(&member(name), false);
            assert_eq!(answer, WorkOrderRefusal::AuthorityNotKnown, "{on}, {name}");
            answers.push(serde_json::to_string(&answer).expect("refusal wire form"));
        }
        answers.dedup();
        assert_eq!(
            answers,
            vec![r#"{"code":"authority_not_known"}"#.to_string()],
            "{on}: one value on the wire, whatever the key names"
        );
        assert!(
            graph.stored_orders().await.is_empty(),
            "{on}: nothing is written"
        );
        assert!(graph.ledger().await.is_empty(), "{on}");

        // Once the host reads the apply: by what it read, under the same
        // keys. The two seated members are offered the work, and the key
        // no member holds is refused for good.
        for name in ["reviewer", "helper"] {
            committed(
                alice
                    .offer_order(offer_to_the(name), key(&format!("to-{name}")))
                    .await
                    .expect("the same offer, under the same key"),
            );
        }
        assert_eq!(
            refusal(
                alice
                    .offer_order(offer_to_the("ghost"), key("to-ghost"))
                    .await
            ),
            WorkOrderRefusal::AuthorityNotLive,
            "{on}"
        );
    }
}

/// Every page of what the host's sever service lists, a page of one entry
/// at a time: (order, generation, state).
async fn listed_by(host: &WorkGraphService) -> Vec<(WorkOrderId, u64, WorkOrderState)> {
    let mut all = Vec::new();
    let mut cursor = None;
    loop {
        let (page, next) = host
            .orders_of_the_withdrawn_exchange(Some(1), cursor)
            .await
            .expect("the host lists the halves of its exchange");
        assert!(page.len() <= 1, "a page holds at most its limit");
        all.extend(
            page.into_iter()
                .map(|half| (half.order_id, half.generation, half.state)),
        );
        match next {
            Some(next) => cursor = Some(next),
            None => return all,
        }
    }
}

/// The host's own sever service lists what it may sever: the live orders of
/// its graph that the exchange it withdraws carries, whoever the party on
/// the other side is, each with its id, its generation and its state, page
/// by page. It lists nothing of another exchange and nothing that ended, and
/// it is served to nobody but the host's own sever binding. On the Memory
/// store and on a SQLite file.
#[tokio::test]
async fn the_host_s_sever_service_lists_the_live_halves_of_its_exchange_and_nothing_else() {
    for graph in SeverGraph::both(RowFacts::default) {
        let on = graph.on;
        let sent = graph.offered_sending_half(&exchange()).await;
        let received = graph
            .accepted_receiving_half(&exchange(), &principal_actor("alice"))
            .await;
        let elsewhere = graph.offered_sending_half(&other_exchange()).await;

        let listed = listed_by(&graph.host()).await;
        assert_eq!(listed.len(), 2, "{on}: {listed:?}");
        assert!(
            listed.contains(&(sent.order_id.clone(), 4, WorkOrderState::Offered)),
            "{on}: {listed:?}"
        );
        assert!(
            listed.contains(&(received.order_id.clone(), 4, WorkOrderState::Accepted)),
            "{on}: {listed:?}"
        );
        assert_eq!(
            listed_by(&graph.host_withdrawing(other_exchange())).await,
            vec![(elsewhere.order_id.clone(), 4, WorkOrderState::Offered)],
            "{on}: another exchange lists its own half only"
        );

        // Served to the host's own sever binding and to nobody else.
        let others = [
            ("a party", graph.as_principal("alice")),
            ("an operator", graph.as_principal("ops").as_order_operator()),
            ("a service with no sever origin", graph.unbound()),
            (
                "a sever carried from the other host",
                graph
                    .unbound()
                    .with_sever_origin(WorkOrderSeverOrigin::carried(exchange(), 4), exchange()),
            ),
            (
                "the host's origin with an actor bound",
                graph.host().bound_to(principal_actor("alice")),
            ),
        ];
        for (who, service) in others {
            assert!(
                matches!(
                    service.orders_of_the_withdrawn_exchange(None, None).await,
                    Err(WorkOrderError::Refused(
                        WorkOrderRefusal::OperationNotServed { .. }
                    ))
                ),
                "{on}, {who}"
            );
        }

        // A half the host severed is live no longer: it is listed no more,
        // and an empty list is what "nothing of it is open here" reads as.
        committed(
            graph
                .host()
                .sever_order(sever_of(&sent.order_id, "withdrawal-9"))
                .await
                .expect("the host severs the sending half"),
        );
        assert_eq!(
            listed_by(&graph.host()).await,
            vec![(received.order_id.clone(), 4, WorkOrderState::Accepted)],
            "{on}"
        );
        committed(
            graph
                .host()
                .sever_order(sever_of(&received.order_id, "withdrawal-9"))
                .await
                .expect("the host severs the receiving half"),
        );
        assert!(listed_by(&graph.host()).await.is_empty(), "{on}");
    }
}

/// Every page of what the host's listing of carried orders answers, a page
/// of one entry at a time: (exchange, order, generation, state).
async fn carried_by_any(
    host: &WorkGraphService,
) -> Vec<(WorkExchangeId, WorkOrderId, u64, WorkOrderState)> {
    let mut all = Vec::new();
    let mut cursor = None;
    loop {
        let (page, next) = host
            .orders_carried_by_exchanges(Some(1), cursor)
            .await
            .expect("the host lists the orders exchanges carry");
        assert!(page.len() <= 1, "a page holds at most its limit");
        all.extend(
            page.into_iter()
                .map(|half| (half.exchange, half.order_id, half.generation, half.state)),
        );
        match next {
            Some(next) => cursor = Some(next),
            None => return all,
        }
    }
}

/// A host lists the live orders of its graph that ANY exchange carries,
/// without naming one: each entry names its exchange, its order, the
/// generation it was pinned under and its state, page by page. It reads the
/// stored orders alone, so it lists a half of an exchange the host answers
/// for no longer. It lists no order between two parties of this graph and
/// none that ended, and it is served to nobody but the host's own listing
/// binding. The per-exchange listing names the exchange of each entry too.
/// On the Memory store and on a SQLite file.
#[tokio::test]
async fn the_host_lists_the_live_orders_any_exchange_carries_and_nothing_else() {
    for graph in SeverGraph::both(RowFacts::default) {
        let on = graph.on;
        let sent = graph.offered_sending_half(&exchange()).await;
        let received = graph
            .accepted_receiving_half(&exchange(), &principal_actor("alice"))
            .await;
        let elsewhere = graph.offered_sending_half(&other_exchange()).await;
        // An order between two parties of this graph: no exchange carries
        // it.
        let local = committed(
            graph
                .as_principal("alice")
                .offer_order(
                    OfferWorkOrderRequest::assign(
                        WorkOrderDesignation::local(principal("bob")),
                        ProposedWorkItem::new("local work"),
                    ),
                    key("local-1"),
                )
                .await
                .expect("alice offers bob work"),
        );

        let host = graph.unbound().listing_carried_orders();
        let listed = carried_by_any(&host).await;
        assert_eq!(listed.len(), 3, "{on}: {listed:?}");
        for expected in [
            (
                exchange(),
                sent.order_id.clone(),
                4,
                WorkOrderState::Offered,
            ),
            (
                exchange(),
                received.order_id.clone(),
                4,
                WorkOrderState::Accepted,
            ),
            (
                other_exchange(),
                elsewhere.order_id.clone(),
                4,
                WorkOrderState::Offered,
            ),
        ] {
            assert!(listed.contains(&expected), "{on}: {listed:?}");
        }
        assert!(
            listed
                .iter()
                .all(|(_, order, _, _)| order != &local.order_id),
            "{on}: an order no exchange carries is not listed"
        );

        // The per-exchange listing names the exchange of each entry as
        // well.
        let (page, _) = graph
            .host()
            .orders_of_the_withdrawn_exchange(None, None)
            .await
            .expect("the host lists the halves of its exchange");
        assert!(
            page.iter().all(|half| half.exchange == exchange()),
            "{on}: {page:?}"
        );

        // The listing reads the stored orders alone: a host that answers
        // for the exchange no longer lists the same halves.
        graph.facts.exchange(&exchange(), None);
        assert_eq!(carried_by_any(&host).await, listed, "{on}");

        // Served to the host's own listing binding and to nobody else.
        let others = [
            ("a party", graph.as_principal("alice")),
            ("an operator", graph.as_principal("ops").as_order_operator()),
            ("a service with no listing mark", graph.unbound()),
            ("the host's sever binding", graph.host()),
            (
                "the listing mark with an actor bound",
                graph
                    .unbound()
                    .listing_carried_orders()
                    .bound_to(principal_actor("alice")),
            ),
        ];
        for (who, service) in others {
            assert!(
                matches!(
                    service.orders_carried_by_exchanges(None, None).await,
                    Err(WorkOrderError::Refused(
                        WorkOrderRefusal::OperationNotServed { .. }
                    ))
                ),
                "{on}, {who}"
            );
        }

        // A half the host severed is live no longer and is listed no more.
        committed(
            graph
                .host()
                .sever_order(sever_of(&sent.order_id, "withdrawal-9"))
                .await
                .expect("the host severs the sending half"),
        );
        let after = carried_by_any(&host).await;
        assert_eq!(after.len(), 2, "{on}: {after:?}");
        assert!(
            after.iter().all(|(_, order, _, _)| order != &sent.order_id),
            "{on}: {after:?}"
        );
    }
}

/// A half that was handed on lives on in its successors, which no exchange
/// carries. The host is told of their steps too: a step that writes an order
/// between two local parties, on the item on which an order an exchange
/// carries was closed as handed over, tells that exchange. An order between
/// two local parties on no such item tells nothing. On the Memory store and
/// on a SQLite file.
#[tokio::test]
async fn the_host_is_told_of_the_steps_of_a_handed_on_half_s_successors() {
    for graph in SeverGraph::both(RowFacts::default) {
        let on = graph.on;
        let alice = graph.as_principal("alice");
        let bob = graph.as_principal("bob");
        let carol = graph.as_principal("carol");
        let received = graph
            .accepted_receiving_half(&exchange(), &principal_actor("alice"))
            .await;
        let made = received
            .item
            .clone()
            .expect("the accepted assignment made its item");
        let item = graph
            .unbound()
            .get(None, None, made.item_id.clone())
            .await
            .expect("item");

        // Alice hands the item on to bob: the acceptance closes the
        // receiving half as handed over, and that step writes the half.
        let handed = committed(
            alice
                .offer_order(
                    OfferWorkOrderRequest::transfer(
                        WorkOrderDesignation::local(principal("bob")),
                        item.id.clone(),
                        item.revision,
                    ),
                    key("hand-1"),
                )
                .await
                .expect("alice offers the item on"),
        );
        let pending = read(&bob, &handed.order_id).await;
        committed(
            bob.order_input(acceptance_of(&pending), key("hand-accept-1"))
                .await
                .expect("bob accepts the item"),
        );
        let told = graph.facts.moved().len();

        // A further step of the successor chain writes only orders between
        // two local parties: the host is told all the same.
        let item = graph
            .unbound()
            .get(None, None, made.item_id.clone())
            .await
            .expect("item");
        let further = committed(
            bob.offer_order(
                OfferWorkOrderRequest::transfer(
                    WorkOrderDesignation::local(principal("carol")),
                    item.id.clone(),
                    item.revision,
                ),
                key("hand-2"),
            )
            .await
            .expect("bob offers the item on"),
        );
        let moved = graph.facts.moved();
        assert_eq!(moved.len(), told + 1, "{on}: {moved:?}");
        assert_eq!(
            moved.last().map(String::as_str),
            Some(exchange().as_str()),
            "{on}"
        );
        let offered_to_carol = read(&carol, &further.order_id).await;
        committed(
            carol
                .order_input(decline_of(&offered_to_carol), key("hand-decline-2"))
                .await
                .expect("carol declines"),
        );
        let moved = graph.facts.moved();
        assert_eq!(moved.len(), told + 2, "{on}: {moved:?}");
        assert_eq!(
            moved.last().map(String::as_str),
            Some(exchange().as_str()),
            "{on}"
        );

        // An order between two local parties that is on no such item tells
        // nothing.
        committed(
            graph
                .as_principal("dana")
                .offer_order(
                    OfferWorkOrderRequest::assign(
                        WorkOrderDesignation::local(principal("erin")),
                        ProposedWorkItem::new("something of their own"),
                    ),
                    key("plain-1"),
                )
                .await
                .expect("an offer between two principals"),
        );
        assert_eq!(graph.facts.moved().len(), told + 2, "{on}");
    }
}

/// Across an exchange a holder's ended seat ends the ORDER alone. The other
/// side, as the offerer of an accepted receiving half, severs it where the
/// host knows the holder's seat to have ended: the half reads severed with
/// the cause `party_seat_ended`, and the item, its claim and the attention
/// bound to it read exactly as before, so the holder's mob goes on under its
/// own lease and retirement rules. The same sever by an operator of the
/// host, a local act, still releases the claim and stops the attention.
/// On the Memory store and on a SQLite file.
#[tokio::test]
async fn the_other_side_ends_a_receiving_half_alone_at_an_ended_holder_seat_and_releases_nothing() {
    let reviewer = member("reviewer");
    let editor = member("editor");
    let facts = || {
        RowFacts::default()
            .with_member(&reviewer, Some(seat(1)))
            .with_apply(&reviewer, WorkOfferApplyFact::AppliedInThisLoad(seat(1)))
            .with_member(&editor, Some(seat(1)))
            .with_apply(&editor, WorkOfferApplyFact::AppliedInThisLoad(seat(1)))
    };
    for graph in SeverGraph::both(facts) {
        let on = graph.on;
        let other = graph.bound(WorkActor::counterpart(exchange(), 4, other_side()));
        for (asker, held_by) in [("the other side", &reviewer), ("an operator", &editor)] {
            let holder =
                graph.bound(WorkActor::mob_member(held_by.clone(), seat(1)).expect("member"));
            let offered = committed(
                other
                    .offer_order(
                        from_the_other_side(held_by, &format!("their order for {asker}")),
                        key(&format!("in for {asker}")),
                    )
                    .await
                    .expect("the other side offers to the reviewer"),
            );
            let pending = read(&holder, &offered.order_id).await;
            let accepted = committed(
                holder
                    .order_input(acceptance_of(&pending), key(&format!("accept for {asker}")))
                    .await
                    .expect("the reviewer accepts"),
            );
            let made = accepted
                .item
                .clone()
                .expect("the accepted assignment made its item");
            let item = graph
                .unbound()
                .get(None, None, made.item_id.clone())
                .await
                .expect("item");
            let bound = graph
                .unbound()
                .bind_goal_attention(GoalBindExistingRequest {
                    item_id: item.id.clone(),
                    expected_item_revision: item.revision,
                    realm_id: None,
                    namespace: None,
                    target: GoalAttentionTarget::Owner {
                        owner_key: principal(&format!("watcher of {asker}")),
                    },
                    mode: WorkAttentionMode::Pursue,
                    delegated_authority: Default::default(),
                    projection_policy: Default::default(),
                })
                .await
                .expect("bind attention")
                .attention;
            let item_and_attention = || async {
                let item = graph
                    .unbound()
                    .get(None, None, made.item_id.clone())
                    .await
                    .expect("item");
                let attention = graph
                    .unbound()
                    .attention_binding(AttentionBindingRequest {
                        binding_id: bound.binding_id.clone(),
                        realm_id: None,
                        namespace: None,
                    })
                    .await
                    .expect("binding")
                    .attention;
                (item, attention)
            };
            let (item_before, attention_before) = item_and_attention().await;
            assert_eq!(
                item_before.claim.as_ref().map(|claim| &claim.owner.key),
                Some(held_by),
                "{on}, {asker}"
            );
            assert_eq!(
                attention_before.status,
                WorkAttentionStatus::Active,
                "{on}, {asker}"
            );

            // The member is seated anew; the host knows the seat the order
            // was accepted in to have ended.
            graph.facts.seat(held_by, Some(seat(2)));
            graph.facts.end_seat(held_by, seat(1));
            let service = if asker == "the other side" {
                other.clone()
            } else {
                graph.as_principal("ops").as_order_operator()
            };
            let order = read(&service, &accepted.order_id).await;
            let severed = committed(
                service
                    .order_input(sever_at(&order), key(&format!("sever by {asker}")))
                    .await
                    .expect("the sever at the ended seat"),
            );
            assert_eq!(
                (severed.state, severed.input),
                (WorkOrderState::Severed, WorkOrderInputKind::Sever),
                "{on}, {asker}"
            );
            let ended = read(&service, &accepted.order_id).await;
            assert_eq!(
                ended.decisions.last().and_then(|end| end.sever_cause),
                Some(WorkOrderSeverCause::PartySeatEnded),
                "{on}, {asker}"
            );

            let (item_after, attention_after) = item_and_attention().await;
            if asker == "the other side" {
                // The order alone ended.
                assert_eq!(item_after, item_before, "{on}: the item and its claim");
                assert_eq!(attention_after, attention_before, "{on}: its attention");
            } else {
                // A local act: the gone holder's claim is released and the
                // item's attention stopped, as before.
                assert!(item_after.claim.is_none(), "{on}, {asker}");
                assert_ne!(
                    attention_after.status,
                    WorkAttentionStatus::Active,
                    "{on}, {asker}"
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The observer's read of the orders an exchange carries
// ---------------------------------------------------------------------------

/// The reference a party of the rows' graph reads under where the rows'
/// host names it by none.
fn this_side() -> WorkCounterpartPartyRef {
    WorkCounterpartPartyRef::new("our-desk").expect("party ref")
}

/// How the rows' host names a party of its graph to the other side: the
/// three it tells the other side of by their names, any other by nothing.
fn named_to_the_other_side(key: &WorkOwnerKey) -> Option<WorkCounterpartPartyRef> {
    [
        ("alice", principal("alice")),
        ("reviewer", member("reviewer")),
        ("editor", member("editor")),
    ]
    .into_iter()
    .find(|(_, known)| known == key)
    .map(|(name, _)| WorkCounterpartPartyRef::new(name).expect("party ref"))
}

/// A party of the rows' graph as the exchange names it under `name`.
fn named(name: &str) -> WorkOrderParty {
    WorkOrderParty::counterpart(
        exchange(),
        4,
        WorkCounterpartPartyRef::new(name).expect("party ref"),
    )
}

fn observation(
    of: WorkExchangeId,
    generation: u64,
    disclosure: crate::WorkOrderDisclosure,
) -> crate::WorkOrderObservation {
    crate::WorkOrderObservation::new(of, generation, disclosure, this_side())
        .with_party_names(named_to_the_other_side)
}

/// The offerer's words as a read shows them: the proposed item's title and
/// description, and the terms.
fn words(read: &WorkOrderRead) -> (Option<String>, Option<String>, WorkOrderTerms) {
    let (title, description) = match &read.subject {
        crate::order::WorkOrderSubject::Proposed(item) => {
            (Some(item.title.clone()), item.description.clone())
        }
        crate::order::WorkOrderSubject::Item { .. } => (None, None),
    };
    (title, description, read.terms.clone())
}

fn is_no_order(result: Result<WorkOrderRead, WorkOrderError>) -> bool {
    matches!(
        result,
        Err(WorkOrderError::Refused(
            WorkOrderRefusal::OrderNotFound { .. }
        ))
    )
}

fn ids(page: &[WorkOrderRead]) -> BTreeSet<WorkOrderId> {
    page.iter().map(|order| order.id.clone()).collect()
}

fn of_the_exchange() -> WorkOrderFilter {
    WorkOrderFilter {
        exchange: Some(exchange()),
        ..Default::default()
    }
}

/// What every reduced read holds, whatever the order: no parent, no
/// replaced or replacing order, no item of this graph, no evidence and no
/// successor, and of each decision no key, no digest, no item revision, no
/// party of this graph by its own name and no host fence reference.
fn assert_reduced(seen: &WorkOrderRead, what: &str) {
    assert_eq!(seen.parent, None, "{what}");
    assert_eq!(
        (&seen.supersedes, &seen.superseded_by),
        (&None, &None),
        "{what}"
    );
    assert_eq!(
        seen.subject.item_id(),
        None,
        "{what}: no item of this graph"
    );
    for party in [&seen.offerer, &seen.acceptor] {
        assert!(!party.is_local(), "{what}: a party by its own name");
    }
    if let Some(closure) = &seen.closure {
        assert!(closure.evidence.is_empty(), "{what}: evidence");
        assert_eq!(closure.successor, None, "{what}: successor");
    }
    for decision in &seen.decisions {
        assert_eq!(decision.identity, None, "{what}: a key or digest");
        assert_eq!(
            (decision.item_revision_before, decision.item_revision_after),
            (None, None),
            "{what}: an item revision"
        );
        assert!(
            decision
                .actor
                .as_ref()
                .is_none_or(|actor| !actor.party.is_local()
                    && actor.source == crate::order::WorkActorSource::Counterpart),
            "{what}: an actor by its own name"
        );
        assert!(
            !matches!(
                &decision.authority,
                crate::order::WorkAuthorityBasis::HostFence { reference } if !reference.is_empty()
            ),
            "{what}: a host fence reference"
        );
    }
}

/// An observer the host marked reads the halves this graph SENT under its
/// exchange, at the generation of the mark, by id and as the page that
/// names the exchange, and reads no more than the other side of the
/// exchange is told: the offerer's title, description and terms only where
/// the mark's disclosure says so; each party as the exchange names it; and
/// never the parent, an input's key or digest, or a reason of a party of
/// this graph. A half this graph RECEIVED answers the observer as an id no
/// order has, with nothing different but the id, and is on no observed
/// page. The read is the wire shape a party reads, with no key of its own.
/// Without the mark the same principal is nobody. On the Memory store and
/// on a SQLite file.
#[tokio::test]
async fn an_observer_the_host_marked_reads_the_orders_of_its_exchange_reduced_to_what_it_shows() {
    use crate::order::WorkOrderParent;
    use crate::{WorkOrderDisclosure, undisclosed_work_title};

    let reviewer = member("reviewer");
    let editor = member("editor");
    let facts = || {
        RowFacts::default()
            .with_member(&reviewer, Some(seat(1)))
            .with_apply(&reviewer, WorkOfferApplyFact::AppliedInThisLoad(seat(1)))
            .with_member(&editor, Some(seat(1)))
            .with_apply(&editor, WorkOfferApplyFact::AppliedInThisLoad(seat(1)))
    };
    for graph in SeverGraph::both(facts) {
        let on = graph.on;
        let alice = graph.as_principal("alice");
        let other = graph.bound(WorkActor::counterpart(exchange(), 4, other_side()));

        // alice holds the item she delegates children of.
        let parent = {
            let service = graph.unbound();
            let item = service
                .create(create("the quarterly review"))
                .await
                .expect("create item");
            service
                .claim(ClaimWorkItemRequest {
                    id: item.id,
                    realm_id: None,
                    namespace: None,
                    expected_revision: item.revision,
                    owner: WorkOwner::new(principal("alice")),
                    lease_seconds: None,
                    lease_expires_at: None,
                })
                .await
                .expect("claim item")
        };
        let terms = WorkOrderTerms::default()
            .with_holder_lease_seconds(600)
            .with_note("by Friday");
        let sending = |title: &str| {
            OfferWorkOrderRequest::assign(
                WorkOrderDesignation::counterpart(exchange(), other_side()),
                ProposedWorkItem::new(title).with_description("the figures of the third quarter"),
            )
            .with_terms(terms.clone())
            .with_parent(WorkOrderParent::new(parent.id.clone()))
        };

        // Two sending halves: the other side declines one, saying why, and
        // the other stands offered.
        let declined = committed(
            alice
                .offer_order(sending("look into the report"), key("out one"))
                .await
                .expect("alice offers to the other side"),
        )
        .order_id;
        let offered = committed(
            alice
                .offer_order(sending("look into the ledger"), key("out two"))
                .await
                .expect("alice offers again"),
        )
        .order_id;
        let pending = read(&other, &declined).await;
        committed(
            other
                .order_input(decline_of(&pending), key("their decline"))
                .await
                .expect("the other side declines"),
        );

        // Two receiving halves: the reviewer declines one, saying why, and
        // the editor accepts the other, which makes its item.
        let reviewer_service =
            graph.bound(WorkActor::mob_member(reviewer.clone(), seat(1)).expect("member"));
        let refused = committed(
            other
                .offer_order(
                    from_the_other_side(&reviewer, "their order one"),
                    key("in one"),
                )
                .await
                .expect("the other side offers to the reviewer"),
        )
        .order_id;
        let pending = read(&reviewer_service, &refused).await;
        committed(
            reviewer_service
                .order_input(decline_of(&pending), key("our decline"))
                .await
                .expect("the reviewer declines"),
        );
        let editor_service =
            graph.bound(WorkActor::mob_member(editor.clone(), seat(1)).expect("member"));
        let held = committed(
            other
                .offer_order(
                    from_the_other_side(&editor, "their order two"),
                    key("in two"),
                )
                .await
                .expect("the other side offers to the editor"),
        )
        .order_id;
        let pending = read(&editor_service, &held).await;
        committed(
            editor_service
                .order_input(acceptance_of(&pending), key("our accept"))
                .await
                .expect("the editor accepts"),
        );

        // An order of another exchange.
        let elsewhere = graph.offered_sending_half(&other_exchange()).await.order_id;

        let nothing = WorkOrderDisclosure::none();
        let everything = nothing.with_title().with_description().with_terms();
        let watcher = |disclosure: WorkOrderDisclosure| {
            graph
                .as_principal("watcher")
                .observing_orders(observation(exchange(), 4, disclosure))
        };
        let unmarked = graph.as_principal("watcher");

        // Without the mark the principal is nobody.
        assert!(is_no_order(unmarked.get_order(&declined).await), "{on}");
        assert!(page(&unmarked, of_the_exchange()).await.is_empty(), "{on}");

        // What a party reads, to compare with.
        let whole = read(&alice, &declined).await;
        assert!(whole.parent.is_some(), "{on}: the offerer reads the parent");
        assert!(
            whole
                .decisions
                .iter()
                .any(|decision| decision.identity.is_some()),
            "{on}: the offerer reads its own key"
        );

        // Nothing disclosed.
        let seen = read(&watcher(nothing), &declined).await;
        assert_reduced(&seen, on);
        assert_eq!(
            words(&seen),
            (
                Some(undisclosed_work_title(&exchange())),
                None,
                WorkOrderTerms::default()
            ),
            "{on}: nothing of the offerer's words"
        );
        assert_eq!(
            (
                seen.id.clone(),
                seen.kind,
                seen.state,
                seen.version,
                seen.standing
            ),
            (
                whole.id.clone(),
                whole.kind,
                whole.state,
                whole.version,
                whole.standing
            ),
            "{on}"
        );
        // Each party as the exchange names it: a party of this graph by the
        // reference the host names it by to the other side, the other side
        // as the order pinned it.
        assert_eq!(seen.offerer, named("alice"), "{on}");
        assert_eq!(seen.acceptor, whole.acceptor, "{on}");
        assert_eq!(seen.decisions.len(), whole.decisions.len(), "{on}");
        // The other side's reason crossed the exchange.
        assert_eq!(
            seen.decisions.last().and_then(|end| end.reason.clone()),
            Some(WorkOrderReason::new(WorkOrderReasonCode::Unspecified).with_note("no capacity")),
            "{on}"
        );

        // The rule shows a field or does not.
        let titled = read(&watcher(nothing.with_title()), &declined).await;
        assert_eq!(
            words(&titled),
            (
                Some("look into the report".to_string()),
                None,
                WorkOrderTerms::default()
            ),
            "{on}"
        );
        let shown = read(&watcher(everything), &declined).await;
        assert_reduced(&shown, on);
        assert_eq!(
            words(&shown),
            words(&whole),
            "{on}: everything the rule shows"
        );

        // The mark reaches the halves this graph SENT and no other: a half
        // it received answers the observer as an id no order has, with
        // nothing different but the id asked, and is on no observed page.
        // (The same order is read as the sending half in the graph that
        // offered it.)
        let reviewer_reads = read(&reviewer_service, &refused).await;
        assert_eq!(reviewer_reads.state, WorkOrderState::Declined, "{on}");
        let editor_reads = read(&editor_service, &held).await;
        assert!(editor_reads.subject.item_id().is_some(), "{on}");
        let no_such_order = WorkOrderId::generated();
        let answer = |id: &WorkOrderId| {
            let service = watcher(everything);
            let id = id.clone();
            async move {
                let refused = service.get_order(&id).await.expect_err("no order");
                format!("{refused:?} | {refused}").replace(id.as_str(), "<the id asked>")
            }
        };
        let absent = answer(&no_such_order).await;
        for (what, half) in [("a declined half", &refused), ("an accepted half", &held)] {
            assert!(
                is_no_order(watcher(everything).get_order(half).await),
                "{on}: {what}"
            );
            assert_eq!(answer(half).await, absent, "{on}: {what}");
        }

        // The wire shape is a party's read, with no key of its own, and it
        // reads back.
        let keys = |value: &serde_json::Value| {
            value
                .as_object()
                .expect("an object")
                .keys()
                .cloned()
                .collect::<BTreeSet<String>>()
        };
        let seen_wire = wire(&seen);
        assert!(keys(&seen_wire).is_subset(&keys(&wire(&whole))), "{on}");
        assert!(!keys(&seen_wire).contains("parent"), "{on}");
        for decision in seen_wire["decisions"].as_array().expect("decisions") {
            assert!(decision.get("identity").is_none(), "{on}");
        }
        let back: WorkOrderRead = serde_json::from_value(seen_wire).expect("the read reads back");
        assert_eq!(back, seen, "{on}");

        // The page that names the exchange: the halves this graph sent,
        // each read as by id.
        let listed = page(&watcher(nothing), of_the_exchange()).await;
        assert_eq!(
            ids(&listed),
            [&declined, &offered]
                .into_iter()
                .cloned()
                .collect::<BTreeSet<_>>(),
            "{on}"
        );
        for order in &listed {
            assert_eq!(order, &read(&watcher(nothing), &order.id).await, "{on}");
        }
        assert_eq!(
            ids(&page(
                &watcher(nothing),
                WorkOrderFilter {
                    states: std::iter::once(WorkOrderState::Offered).collect(),
                    ..of_the_exchange()
                }
            )
            .await),
            std::iter::once(offered.clone()).collect::<BTreeSet<_>>(),
            "{on}: the filter narrows the list"
        );
        // A page that names the other side's own order names a half this
        // graph received: it lists nothing, as a page with no such order.
        assert!(
            page(
                &watcher(nothing),
                WorkOrderFilter {
                    counterpart_order: Some(
                        WorkCounterpartOrderRef::new("their order two").expect("order ref")
                    ),
                    ..of_the_exchange()
                }
            )
            .await
            .is_empty(),
            "{on}: a received half is on no observed page"
        );
        // Every other page is the principal's own orders: none. A filter
        // that selects by something no observer is shown is one of them.
        let held_item = editor_reads.subject.item_id().cloned();
        for (what, filter) in [
            ("no exchange named", WorkOrderFilter::default()),
            (
                "another exchange",
                WorkOrderFilter {
                    exchange: Some(other_exchange()),
                    ..Default::default()
                },
            ),
            (
                "the actor's own part",
                WorkOrderFilter {
                    mine: Some(crate::WorkOrderRole::Offerer),
                    ..of_the_exchange()
                },
            ),
            (
                "the parent item",
                WorkOrderFilter {
                    parent_item_id: Some(parent.id.clone()),
                    ..of_the_exchange()
                },
            ),
            (
                "the subject item",
                WorkOrderFilter {
                    item_id: held_item,
                    ..of_the_exchange()
                },
            ),
            (
                "an acceptor by its own name",
                WorkOrderFilter {
                    acceptor: Some(WorkOrderDesignation::local(editor.clone())),
                    ..of_the_exchange()
                },
            ),
            (
                "an offerer by its own name",
                WorkOrderFilter {
                    offerer: Some(WorkOrderDesignation::local(principal("alice"))),
                    ..of_the_exchange()
                },
            ),
        ] {
            assert!(
                page(&watcher(everything), filter).await.is_empty(),
                "{on}: {what}"
            );
        }
        assert_eq!(
            ids(&page(
                &alice,
                WorkOrderFilter {
                    parent_item_id: Some(parent.id.clone()),
                    ..of_the_exchange()
                }
            )
            .await),
            [&declined, &offered]
                .into_iter()
                .cloned()
                .collect::<BTreeSet<_>>(),
            "{on}: the offerer lists by the parent"
        );
        assert!(
            is_no_order(watcher(everything).get_order(&elsewhere).await),
            "{on}: an order of another exchange"
        );

        // A party that carries a mark reads its own order as a party.
        let marked_party =
            graph
                .as_principal("alice")
                .observing_orders(observation(exchange(), 4, nothing));
        assert_eq!(read(&marked_party, &declined).await, whole, "{on}");
    }
}

/// The reduced read's own floor: it holds nothing the exchange does not
/// carry, on a record that holds every such thing: a member's seat, an
/// operator's own key, a host fence reference, an item of this graph with
/// its revision, evidence ids, a successor, a parent and the two
/// replacement links. No order the service reaches for an observer holds
/// them (it reaches the halves this graph sent), so the row calls the read
/// itself, on a stored half this graph received that the row then doctors:
/// each withheld thing is set to some value, not as one commit leaves them.
#[tokio::test]
async fn a_reduced_read_holds_nothing_the_exchange_does_not_carry() {
    use crate::WorkOrderDisclosure;
    use crate::order::{
        WorkActorRecord, WorkActorSource, WorkAuthorityBasis, WorkOrderCloseOutcome,
        WorkOrderClosure, WorkOrderEvidenceRef, WorkOrderParent, WorkOrderSubject,
    };

    let reviewer = member("reviewer");
    let rig = Rig::new(
        RowFacts::default()
            .with_member(&reviewer, Some(seat(1)))
            .with_apply(&reviewer, WorkOfferApplyFact::AppliedInThisLoad(seat(1))),
    );
    rig.facts.exchange(&exchange(), Some(4));
    let other = rig.bound(WorkActor::counterpart(exchange(), 4, other_side()));
    let holder = rig.bound(WorkActor::mob_member(reviewer.clone(), seat(1)).expect("member"));
    let offered = committed(
        other
            .offer_order(from_the_other_side(&reviewer, "their order"), key("in"))
            .await
            .expect("the other side offers"),
    );
    let pending = read(&holder, &offered.order_id).await;
    committed(
        holder
            .order_input(acceptance_of(&pending), key("accept"))
            .await
            .expect("the reviewer accepts"),
    );
    let mut order = rig
        .stored_orders()
        .await
        .into_iter()
        .find(|order| order.id == offered.order_id)
        .expect("the half");
    assert!(
        order.acceptor.seat().is_some(),
        "the holder's seat is on the record"
    );
    assert!(matches!(order.subject, WorkOrderSubject::Item { .. }));
    // What the read must withhold of a decision is on the record: an
    // input's key and digest, and an item revision.
    assert!(
        order
            .decisions
            .iter()
            .all(|decision| decision.identity.is_some()),
        "every stored decision holds its input's key and digest"
    );
    assert!(
        order
            .decisions
            .iter()
            .any(|decision| decision.item_revision_after.is_some()),
        "the acceptance holds the item's revision"
    );
    let other_order = WorkOrderId::generated();
    order.parent = Some(WorkOrderParent::new(
        WorkItemId::new("work_0000").expect("item id"),
    ));
    order.supersedes = Some(other_order.clone());
    order.superseded_by = Some(other_order.clone());
    order.closure = Some(WorkOrderClosure {
        file_result: None,
        outcome: WorkOrderCloseOutcome::HandedOver,
        evidence: vec![WorkOrderEvidenceRef::item("evidence-1")],
        successor: Some(other_order),
        result: Some("a result of a party of this graph".to_string()),
    });
    let last = order.decisions.last_mut().expect("the acceptance");
    last.authority = WorkAuthorityBasis::HostFence {
        reference: "seat 1 of mob-1".to_string(),
    };
    last.actor = Some(WorkActorRecord {
        party: WorkOrderParty::local(principal("ops")).expect("operator"),
        source: WorkActorSource::HostPrincipal,
    });
    last.reason = Some(WorkOrderReason::new(WorkOrderReasonCode::Unspecified).with_note("ours"));

    let everything = WorkOrderDisclosure::none()
        .with_title()
        .with_description()
        .with_terms();
    let seen = crate::order_read::read_for_observer(
        &observation(exchange(), 4, everything),
        order,
        rig.store_time().await,
    );
    assert_reduced(&seen, "a record that holds everything");
    assert_eq!(
        seen.closure.as_ref().map(|closure| closure.outcome),
        Some(WorkOrderCloseOutcome::HandedOver),
        "the closure's outcome is shown"
    );
    assert_eq!(
        seen.closure
            .as_ref()
            .and_then(|closure| closure.result.clone()),
        None,
        "a result no party of the other side stated is not shown, as a reason is not"
    );
    assert!(
        seen.decisions
            .iter()
            .all(|decision| decision.reason.is_none())
    );
    assert_eq!(seen.acceptor, named("reviewer"));
    // An actor the host names by nothing (an operator) reads under the
    // stand-in reference, not by its key.
    assert_eq!(
        seen.decisions
            .last()
            .and_then(|decision| decision.actor.as_ref())
            .map(|actor| &actor.party),
        Some(&WorkOrderParty::counterpart(exchange(), 4, this_side()))
    );
}

/// An observer's standing is derived from what it is shown. With the terms
/// withheld it does not turn at the offer's stated time, so reading twice
/// tells nothing of that time; with the terms shown it turns as a party's
/// does. It never tells a fact of this graph's item that no step recorded:
/// a holder that released its claim reads as lapsed to itself and as
/// current to the observer. On the Memory store, whose time a row moves.
#[tokio::test]
async fn an_observer_s_standing_tells_nothing_it_is_not_shown() {
    use crate::WorkOrderDisclosure;

    let reviewer = member("reviewer");
    let rig = Rig::new(
        RowFacts::default()
            .with_member(&reviewer, Some(seat(1)))
            .with_apply(&reviewer, WorkOfferApplyFact::AppliedInThisLoad(seat(1))),
    );
    rig.facts.exchange(&exchange(), Some(4));
    let alice = rig.as_principal("alice");
    let nothing = WorkOrderDisclosure::none();
    let watcher = |disclosure: WorkOrderDisclosure| {
        rig.as_principal("watcher")
            .observing_orders(observation(exchange(), 4, disclosure))
    };

    // An offer whose stated time runs out.
    let until = millis(rig.store_time().await + chrono::Duration::seconds(30));
    let timed = committed(
        alice
            .offer_order(
                to_the_other_side()
                    .with_terms(WorkOrderTerms::default().with_offer_expires_at(until)),
                key("out"),
            )
            .await
            .expect("alice offers to the other side"),
    )
    .order_id;
    for (when, expected) in [
        ("before the stated time", WorkOrderStanding::Current),
        ("after it", WorkOrderStanding::OfferExpiredUnobserved),
    ] {
        assert_eq!(read(&alice, &timed).await.standing, expected, "{when}");
        assert_eq!(
            read(&watcher(nothing.with_terms()), &timed).await.standing,
            expected,
            "{when}: the terms are shown"
        );
        assert_eq!(
            read(&watcher(nothing.with_title()), &timed).await.standing,
            WorkOrderStanding::Current,
            "{when}: the terms are withheld"
        );
        rig.store.advance_time(chrono::Duration::seconds(60));
    }

    // A holder that released its claim, which no step of the order
    // recorded.
    let other = rig.bound(WorkActor::counterpart(exchange(), 4, other_side()));
    let holder = rig.bound(WorkActor::mob_member(reviewer.clone(), seat(1)).expect("member"));
    let offered = committed(
        other
            .offer_order(from_the_other_side(&reviewer, "their order"), key("in"))
            .await
            .expect("the other side offers"),
    );
    let pending = read(&holder, &offered.order_id).await;
    let accepted = committed(
        holder
            .order_input(acceptance_of(&pending), key("accept"))
            .await
            .expect("the reviewer accepts"),
    );
    let item = accepted
        .item
        .expect("the accepted assignment made its item");
    let stored = rig
        .unbound()
        .get(None, None, item.item_id.clone())
        .await
        .expect("item");
    rig.unbound()
        .release(ReleaseWorkItemRequest {
            id: stored.id,
            realm_id: None,
            namespace: None,
            expected_revision: stored.revision,
        })
        .await
        .expect("release");
    assert_eq!(
        read(&holder, &offered.order_id).await.standing,
        WorkOrderStanding::HolderLapsedUnobserved
    );
    // The service reaches no half this graph received for an observer; the
    // read's own floor tells no fact of this graph's item either.
    assert!(is_no_order(
        watcher(nothing.with_terms())
            .get_order(&offered.order_id)
            .await
    ));
    let received = rig
        .stored_orders()
        .await
        .into_iter()
        .find(|order| order.id == offered.order_id)
        .expect("the half");
    assert_eq!(
        crate::order_read::read_for_observer(
            &observation(exchange(), 4, nothing.with_terms()),
            received,
            rig.store_time().await,
        )
        .standing,
        WorkOrderStanding::Current,
        "the observer is told no fact of this graph's item"
    );
}

/// The mark reaches nothing outside its exchange, its generation and its
/// binding: an order of another exchange and one no exchange carries do not
/// exist for the observer; after the exchange is declared again a mark of
/// the new generation reaches no order of the old one and a mark of the old
/// one no order of the new; binding again clears the mark; a member and the
/// other side of an exchange get nothing from one; a cursor of an observed
/// page carries nothing to a service without the mark; an observer makes no
/// input; and an operator's mark is what it was, with or without an
/// observer's beside it. On both stores.
#[tokio::test]
async fn an_observation_reaches_nothing_outside_its_exchange_its_generation_and_its_binding() {
    use crate::WorkOrderDisclosure;

    let reviewer = member("reviewer");
    let facts = || {
        RowFacts::default()
            .with_member(&reviewer, Some(seat(1)))
            .with_apply(&reviewer, WorkOfferApplyFact::AppliedInThisLoad(seat(1)))
    };
    for graph in SeverGraph::both(facts) {
        let on = graph.on;
        let alice = graph.as_principal("alice");
        let everything = WorkOrderDisclosure::none()
            .with_title()
            .with_description()
            .with_terms();
        let watcher = |generation: u64| {
            graph.as_principal("watcher").observing_orders(observation(
                exchange(),
                generation,
                everything,
            ))
        };
        let offer = |text: &str| {
            let request = OfferWorkOrderRequest::assign(
                WorkOrderDesignation::counterpart(exchange(), other_side()),
                ProposedWorkItem::new(format!("look into {text}")),
            );
            let key = key(&format!("out {text}"));
            let alice = alice.clone();
            async move {
                committed(
                    alice
                        .offer_order(request, key)
                        .await
                        .expect("alice offers to the other side"),
                )
                .order_id
            }
        };
        let first = offer("the report").await;
        let second = offer("the ledger").await;
        let elsewhere = graph.offered_sending_half(&other_exchange()).await.order_id;
        let item = {
            let service = graph.unbound();
            let item = service
                .create(create("a local matter"))
                .await
                .expect("create item");
            service
                .claim(ClaimWorkItemRequest {
                    id: item.id,
                    realm_id: None,
                    namespace: None,
                    expected_revision: item.revision,
                    owner: WorkOwner::new(principal("alice")),
                    lease_seconds: None,
                    lease_expires_at: None,
                })
                .await
                .expect("claim item")
        };
        let local = committed(
            alice
                .offer_order(offer_to(&principal("bob"), &item), key("to bob"))
                .await
                .expect("alice offers to bob"),
        )
        .order_id;

        // Another exchange, and no exchange.
        assert!(read(&watcher(4), &first).await.id == first, "{on}");
        for (what, order) in [("another exchange", &elsewhere), ("no exchange", &local)] {
            assert!(
                is_no_order(watcher(4).get_order(order).await),
                "{on}: {what}"
            );
        }
        assert_eq!(
            ids(&page(&watcher(4), of_the_exchange()).await),
            [&first, &second]
                .into_iter()
                .cloned()
                .collect::<BTreeSet<_>>(),
            "{on}"
        );

        // A generation the orders were not pinned under.
        assert!(is_no_order(watcher(3).get_order(&first).await), "{on}");
        assert!(
            page(&watcher(3), of_the_exchange()).await.is_empty(),
            "{on}"
        );

        // The exchange is declared again: each generation's mark reaches
        // its own orders and no other's.
        graph.facts.exchange(&exchange(), Some(5));
        let again = offer("the forecast").await;
        assert!(is_no_order(watcher(5).get_order(&first).await), "{on}");
        assert_eq!(read(&watcher(5), &again).await.id, again, "{on}");
        assert_eq!(
            ids(&page(&watcher(5), of_the_exchange()).await),
            std::iter::once(again.clone()).collect::<BTreeSet<_>>(),
            "{on}"
        );
        assert!(is_no_order(watcher(4).get_order(&again).await), "{on}");
        assert_eq!(
            ids(&page(&watcher(4), of_the_exchange()).await),
            [&first, &second]
                .into_iter()
                .cloned()
                .collect::<BTreeSet<_>>(),
            "{on}"
        );

        // Binding again clears the mark.
        let rebound = watcher(4).bound_to(principal_actor("watcher"));
        assert!(rebound.order_observation().is_none(), "{on}");
        assert!(is_no_order(rebound.get_order(&first).await), "{on}");
        assert!(page(&rebound, of_the_exchange()).await.is_empty(), "{on}");

        // The mark counts for a host principal only.
        let marked_member = graph
            .bound(WorkActor::mob_member(reviewer.clone(), seat(1)).expect("member"))
            .observing_orders(observation(exchange(), 4, everything));
        let marked_other_side = graph
            .bound(WorkActor::counterpart(
                exchange(),
                4,
                WorkCounterpartPartyRef::new("their-clerk").expect("party ref"),
            ))
            .observing_orders(observation(exchange(), 4, everything));
        for (who, service) in [
            ("a member", &marked_member),
            ("the other side", &marked_other_side),
        ] {
            assert!(service.order_observation().is_none(), "{on}: {who}");
            assert!(is_no_order(service.get_order(&first).await), "{on}: {who}");
            assert!(
                page(service, of_the_exchange()).await.is_empty(),
                "{on}: {who}"
            );
        }

        // A cursor of an observed page is a position and nothing more.
        let (one, cursor) = watcher(4)
            .orders_page(WorkOrderFilter {
                limit: Some(1),
                ..of_the_exchange()
            })
            .await
            .expect("page");
        assert_eq!(one.len(), 1, "{on}");
        let cursor = cursor.expect("more remain");
        let (rest, end) = watcher(4)
            .orders_page(WorkOrderFilter {
                limit: Some(1),
                cursor: Some(cursor.clone()),
                ..of_the_exchange()
            })
            .await
            .expect("page");
        assert_eq!(
            ids(&one)
                .union(&ids(&rest))
                .cloned()
                .collect::<BTreeSet<_>>(),
            [&first, &second]
                .into_iter()
                .cloned()
                .collect::<BTreeSet<_>>(),
            "{on}"
        );
        assert_eq!(end, None, "{on}");
        let (carried, more) = graph
            .as_principal("watcher")
            .orders_page(WorkOrderFilter {
                cursor: Some(cursor),
                ..of_the_exchange()
            })
            .await
            .expect("page");
        assert!(carried.is_empty() && more.is_none(), "{on}");

        // An observer makes no input, of any kind.
        let seen = read(&watcher(4), &first).await;
        for (what, input) in [
            ("a withdrawal", WorkOrderInput::withdraw()),
            ("an acceptance", WorkOrderInput::accept()),
            (
                "a decline",
                WorkOrderInput::decline(WorkOrderReason::new(WorkOrderReasonCode::Unspecified)),
            ),
            (
                "a closure",
                WorkOrderInput::close_because(
                    crate::order::WorkOrderCloseOutcome::Cancelled,
                    Vec::new(),
                    WorkOrderReason::new(WorkOrderReasonCode::Unspecified),
                ),
            ),
            ("a sever", WorkOrderInput::sever()),
        ] {
            let refused = refusal(
                watcher(4)
                    .order_input(
                        WorkOrderInputRequest::new(seen.id.clone(), seen.version, input),
                        key(&format!("observer: {what}")),
                    )
                    .await,
            );
            assert!(
                matches!(refused, WorkOrderRefusal::OrderNotFound { .. }),
                "{on}: {what}: {refused:?}"
            );
        }
        // An offer of the observer's own that names an observed order as
        // the order it replaces is refused, and that order is untouched.
        let replacement = watcher(4)
            .offer_order(
                OfferWorkOrderRequest::assign(
                    WorkOrderDesignation::counterpart(exchange(), other_side()),
                    ProposedWorkItem::new("look into it another way"),
                )
                .with_supersedes(first.clone()),
                key("observer: a replacement"),
            )
            .await;
        let refused = refusal(replacement);
        assert!(
            matches!(refused, WorkOrderRefusal::OrderNotFound { .. }),
            "{on}: {refused:?}"
        );
        let untouched = read(&alice, &first).await;
        assert_eq!(
            (
                untouched.version,
                untouched.state,
                untouched.superseded_by.clone()
            ),
            (seen.version, WorkOrderState::Offered, None),
            "{on}"
        );

        // An operator's mark is what it was: one order by its id, whole,
        // and no list of its own. An operator that is also an observer
        // reads by id as an operator and lists as an observer.
        let operator = graph.as_principal("ops").as_order_operator();
        assert_eq!(
            words(&read(&operator, &first).await),
            words(&read(&alice, &first).await),
            "{on}"
        );
        assert!(page(&operator, of_the_exchange()).await.is_empty(), "{on}");
        let both = graph
            .as_principal("ops")
            .as_order_operator()
            .observing_orders(observation(exchange(), 4, WorkOrderDisclosure::none()));
        assert!(read(&both, &first).await.offerer.is_local(), "{on}");
        let listed = page(&both, of_the_exchange()).await;
        assert_eq!(listed.len(), 2, "{on}");
        for order in &listed {
            assert_reduced(order, on);
        }
    }
}

/// An observer reads no more than the other side of the exchange is told.
/// The row's carrier writes the receiving half in the other graph as a
/// host's carrier does, under the declaration's rule and in its own words:
/// the offerer by the reference this side is named by, the title or the
/// stand-in that names the exchange, the description and the terms where
/// the rule shows them; and it mirrors the holder's acceptance and closure
/// back. Under each rule, at each step, the observer of the sending half
/// reads the offerer, the words, the state and the closure's outcome as the
/// holder of the receiving half reads them, and nothing the holder is not
/// told. On both stores.
#[tokio::test]
async fn an_observer_reads_of_a_sending_half_what_a_party_reads_of_its_receiving_half() {
    use crate::WorkOrderDisclosure;
    use crate::order::{WorkOrderCloseOutcome, WorkOrderSubject};

    let reviewer = member("reviewer");
    let facts = || {
        RowFacts::default()
            .with_member(&reviewer, Some(seat(1)))
            .with_apply(&reviewer, WorkOfferApplyFact::AppliedInThisLoad(seat(1)))
    };
    let nothing = WorkOrderDisclosure::none();
    for (ours, theirs) in SeverGraph::both(RowFacts::default)
        .into_iter()
        .zip(SeverGraph::both(facts))
    {
        let on = ours.on;
        let alice = ours.as_principal("alice");
        // The carrier: in their graph it is alice, by the name the exchange
        // tells them of her; in ours it is their side.
        let carrier_there = theirs.bound(WorkActor::counterpart(
            exchange(),
            4,
            WorkCounterpartPartyRef::new("alice").expect("party ref"),
        ));
        let carrier_here = ours.bound(WorkActor::counterpart(exchange(), 4, other_side()));
        let holder =
            theirs.bound(WorkActor::mob_member(reviewer.clone(), seat(1)).expect("member"));
        let terms = WorkOrderTerms::default()
            .with_holder_lease_seconds(600)
            .with_note("by Friday");
        for (rule, disclosure) in [
            nothing,
            nothing.with_title(),
            nothing.with_title().with_description(),
            nothing.with_terms(),
            nothing.with_title().with_description().with_terms(),
        ]
        .into_iter()
        .enumerate()
        {
            let sent = committed(
                alice
                    .offer_order(
                        OfferWorkOrderRequest::assign(
                            WorkOrderDesignation::counterpart(exchange(), other_side()),
                            ProposedWorkItem::new(format!("look into report {rule}"))
                                .with_description("the figures of the third quarter"),
                        )
                        .with_terms(terms.clone()),
                        key(&format!("out {rule}")),
                    )
                    .await
                    .expect("alice offers to the other side"),
            )
            .order_id;

            // The carrier writes the receiving half, in its own words.
            let stored = ours
                .stored_orders()
                .await
                .into_iter()
                .find(|order| order.id == sent)
                .expect("the sending half");
            let WorkOrderSubject::Proposed(theirs_item) = stored.subject else {
                panic!("{on}: a sending half proposes an item");
            };
            let mut item = ProposedWorkItem::new(if disclosure.title {
                theirs_item.title
            } else {
                format!("Work offered under {}", exchange())
            });
            if let Some(description) = theirs_item.description.filter(|_| disclosure.description) {
                item = item.with_description(description);
            }
            let mut request =
                OfferWorkOrderRequest::assign(WorkOrderDesignation::local(reviewer.clone()), item)
                    .with_counterpart_order(
                        WorkCounterpartOrderRef::new(sent.to_string()).expect("order ref"),
                    );
            if disclosure.terms {
                request = request.with_terms(stored.terms);
            }
            let received = committed(
                carrier_there
                    .offer_order(request, key(&format!("in {rule}")))
                    .await
                    .expect("the carrier writes the receiving half"),
            )
            .order_id;

            let watcher = ours.as_principal("watcher").observing_orders(observation(
                exchange(),
                4,
                disclosure,
            ));
            let compare = |step: &'static str| {
                let watcher = watcher.clone();
                let holder = holder.clone();
                let sent = sent.clone();
                let received = received.clone();
                async move {
                    let seen = read(&watcher, &sent).await;
                    let held = read(&holder, &received).await;
                    let at = format!("{on}, rule {rule}, {step}");
                    assert_reduced(&seen, &at);
                    assert_eq!(seen.offerer, held.offerer, "{at}: the offerer");
                    assert_eq!((seen.kind, seen.state), (held.kind, held.state), "{at}");
                    assert_eq!(
                        seen.closure.as_ref().map(|closure| closure.outcome),
                        held.closure.as_ref().map(|closure| closure.outcome),
                        "{at}: the closure's outcome"
                    );
                    (seen, held)
                }
            };

            // Offered: the same words.
            let (seen, held) = compare("offered").await;
            assert_eq!(words(&seen), words(&held), "{on}, rule {rule}");
            let offered_words = words(&seen);

            // The holder accepts; the carrier mirrors it.
            committed(
                holder
                    .order_input(acceptance_of(&held), key(&format!("accept {rule}")))
                    .await
                    .expect("the holder accepts"),
            );
            let pending = read(&carrier_here, &sent).await;
            committed(
                carrier_here
                    .order_input(
                        acceptance_of(&pending),
                        key(&format!("mirror accept {rule}")),
                    )
                    .await
                    .expect("the carrier mirrors the acceptance"),
            );
            let (seen, held) = compare("accepted").await;
            assert_eq!(
                words(&seen),
                offered_words,
                "{on}, rule {rule}: the words do not change"
            );
            assert!(
                held.subject.item_id().is_some(),
                "{on}, rule {rule}: the holder reads its own item"
            );

            // The holder closes; the carrier mirrors it.
            let close = || {
                WorkOrderInput::close_because(
                    WorkOrderCloseOutcome::Cancelled,
                    Vec::new(),
                    WorkOrderReason::new(WorkOrderReasonCode::Unspecified).with_note("not ours"),
                )
            };
            committed(
                holder
                    .order_input(
                        WorkOrderInputRequest::new(held.id.clone(), held.version, close()),
                        key(&format!("close {rule}")),
                    )
                    .await
                    .expect("the holder closes"),
            );
            // The carrier mirrors the closure with the holder's evidence by
            // digest (the other side's evidence ids name nothing here).
            let digest =
                crate::order::WorkOrderEvidenceRef::counterpart_digest("report", "sha256:cc");
            let accepted = read(&carrier_here, &sent).await;
            committed(
                carrier_here
                    .order_input(
                        WorkOrderInputRequest::new(
                            accepted.id.clone(),
                            accepted.version,
                            WorkOrderInput::close_because(
                                WorkOrderCloseOutcome::Cancelled,
                                vec![digest.clone()],
                                WorkOrderReason::new(WorkOrderReasonCode::Unspecified)
                                    .with_note("not ours"),
                            ),
                        ),
                        key(&format!("mirror close {rule}")),
                    )
                    .await
                    .expect("the carrier mirrors the closure"),
            );
            let (seen, _) = compare("closed").await;
            assert_eq!(seen.state, WorkOrderState::Closed, "{on}, rule {rule}");
            // The mirrored digest stays in this graph's record: the offerer
            // reads it, an observer reads no evidence at all.
            let own = read(&alice, &sent).await;
            assert_eq!(
                own.closure.as_ref().map(|closure| closure.evidence.clone()),
                Some(vec![digest]),
                "{on}, rule {rule}: the offerer reads the mirrored digest"
            );
            assert_eq!(
                seen.closure.as_ref().map(|closure| closure.evidence.len()),
                Some(0),
                "{on}, rule {rule}: an observer reads no evidence digest"
            );
        }
    }
}

/// A completed order's result for the other party: the holder states a
/// short text on its completed closure, the closure keeps it, and the
/// carrier's mirrored closure brings it to the offerer's half, where the
/// offerer reads it beside the evidence's digest. The evidence itself stays
/// in the holder's graph. An observer of the exchange is shown the text on
/// the sending half, where the other side brought it; a closure without
/// success takes no result, and a result is part of what a key stands for.
#[tokio::test]
async fn a_completed_close_states_the_result_for_the_other_party_and_the_mirror_carries_it() {
    use crate::WorkOrderDisclosure;
    use crate::order::{WORK_ORDER_NOTE_MAX_BYTES, WorkOrderCloseOutcome, WorkOrderEvidenceRef};

    const RESULT: &str =
        "the third quarter closed at 4 812 units; the gap is the returns of week 37";
    let reviewer = member("reviewer");
    let facts = || {
        RowFacts::default()
            .with_member(&reviewer, Some(seat(1)))
            .with_apply(&reviewer, WorkOfferApplyFact::AppliedInThisLoad(seat(1)))
    };
    for (ours, theirs) in SeverGraph::both(RowFacts::default)
        .into_iter()
        .zip(SeverGraph::both(facts))
    {
        let on = ours.on;
        let alice = ours.as_principal("alice");
        let carrier_there = theirs.bound(WorkActor::counterpart(
            exchange(),
            4,
            WorkCounterpartPartyRef::new("alice").expect("party ref"),
        ));
        let carrier_here = ours.bound(WorkActor::counterpart(exchange(), 4, other_side()));
        let holder =
            theirs.bound(WorkActor::mob_member(reviewer.clone(), seat(1)).expect("member"));

        // An order across: alice offers, the carrier writes the receiving
        // half, the holder accepts and the carrier mirrors the acceptance.
        let sent = committed(
            alice
                .offer_order(
                    OfferWorkOrderRequest::assign(
                        WorkOrderDesignation::counterpart(exchange(), other_side()),
                        ProposedWorkItem::new("count the units of the third quarter"),
                    ),
                    key("out"),
                )
                .await
                .expect("alice offers to the other side"),
        )
        .order_id;
        let received = committed(
            carrier_there
                .offer_order(
                    OfferWorkOrderRequest::assign(
                        WorkOrderDesignation::local(reviewer.clone()),
                        ProposedWorkItem::new("count the units of the third quarter"),
                    )
                    .with_counterpart_order(
                        WorkCounterpartOrderRef::new(sent.to_string()).expect("order ref"),
                    ),
                    key("in"),
                )
                .await
                .expect("the carrier writes the receiving half"),
        )
        .order_id;
        let offered = read(&holder, &received).await;
        committed(
            holder
                .order_input(acceptance_of(&offered), key("accept"))
                .await
                .expect("the holder accepts"),
        );
        let pending = read(&carrier_here, &sent).await;
        committed(
            carrier_here
                .order_input(acceptance_of(&pending), key("mirror accept"))
                .await
                .expect("the carrier mirrors the acceptance"),
        );

        // The holder records its evidence on its own item.
        let held = read(&holder, &received).await;
        let item_id = held.subject.item_id().expect("the holder's item").clone();
        let item = theirs
            .store
            .get_item(REALM, &WorkNamespace::default(), &item_id)
            .await
            .expect("read item")
            .expect("the item");
        theirs
            .unbound()
            .add_evidence(crate::AddEvidenceRequest {
                id: item.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: item.revision,
                evidence: crate::WorkEvidenceRef::new("report", "ev-1"),
            })
            .await
            .expect("the evidence");
        let evidence = || vec![WorkOrderEvidenceRef::item("ev-1")];
        let close = |outcome, evidence, result: Option<&str>| {
            WorkOrderInputRequest::new(
                held.id.clone(),
                held.version,
                WorkOrderInput::close_with(outcome, evidence, None, result.map(str::to_string)),
            )
        };
        let before = theirs.stored_orders().await;

        // A closure without success states its reason and takes no result;
        // an empty and an oversized result are no result. Nothing is
        // written and no key is recorded.
        for (what, request) in [
            (
                "a failed closure with a result",
                close(WorkOrderCloseOutcome::Failed, Vec::new(), Some(RESULT)),
            ),
            (
                "a cancelled closure with a result",
                close(WorkOrderCloseOutcome::Cancelled, Vec::new(), Some(RESULT)),
            ),
            (
                "an empty result",
                close(WorkOrderCloseOutcome::Completed, evidence(), Some("")),
            ),
            (
                "an oversized result",
                close(
                    WorkOrderCloseOutcome::Completed,
                    evidence(),
                    Some(&"r".repeat(WORK_ORDER_NOTE_MAX_BYTES + 1)),
                ),
            ),
        ] {
            let refused = holder.order_input(request, key("close")).await;
            assert!(
                matches!(
                    refused,
                    Err(WorkOrderError::Graph(WorkGraphError::InvalidInput(_)))
                ),
                "{on}: {what} is invalid input, got {refused:?}"
            );
        }
        assert_eq!(
            theirs.stored_orders().await,
            before,
            "{on}: nothing written"
        );

        // The bound itself is a result: only a byte more is refused.
        close(
            WorkOrderCloseOutcome::Completed,
            evidence(),
            Some(&"r".repeat(WORK_ORDER_NOTE_MAX_BYTES)),
        )
        .validate()
        .expect("a result of exactly the bound is valid input");

        // The completed closure with the result.
        let stated = close(WorkOrderCloseOutcome::Completed, evidence(), Some(RESULT));
        let closed = committed(
            holder
                .order_input(stated.clone(), key("close"))
                .await
                .expect("the holder closes with its result"),
        );
        // The key stands for this input, its result included: the same
        // input again is the same receipt, another result under it is not.
        let again = holder
            .order_input(stated, key("close"))
            .await
            .expect("the same input again");
        assert!(
            matches!(&again, WorkOrderOutcome::Replayed { receipt } if receipt == &closed),
            "{on}: a replay of the closure with its result, got {again:?}"
        );
        let other = holder
            .order_input(
                close(
                    WorkOrderCloseOutcome::Completed,
                    evidence(),
                    Some("another answer"),
                ),
                key("close"),
            )
            .await;
        assert!(
            matches!(other, Ok(WorkOrderOutcome::Conflict { .. })),
            "{on}: another result under the same key is another input, got {other:?}"
        );
        let without = holder
            .order_input(
                close(WorkOrderCloseOutcome::Completed, evidence(), None),
                key("close"),
            )
            .await;
        assert!(
            matches!(without, Ok(WorkOrderOutcome::Conflict { .. })),
            "{on}: the closure without the result is another input, got {without:?}"
        );

        // The holder's half keeps the text on the closure, beside the
        // evidence by its id.
        let held = read(&holder, &received).await;
        let closure = held.closure.as_ref().expect("the holder's closure");
        assert_eq!(closure.result.as_deref(), Some(RESULT), "{on}");
        assert_eq!(closure.evidence, evidence(), "{on}");
        assert_eq!(
            wire(&held)["closure"]["result"],
            serde_json::json!(RESULT),
            "{on}: the read's wire form holds the member"
        );

        // The carrier mirrors the closure as it was made: the evidence by
        // digest, the result as stated.
        let digest = WorkOrderEvidenceRef::counterpart_digest("report", "sha256:cc");
        let accepted = read(&carrier_here, &sent).await;
        committed(
            carrier_here
                .order_input(
                    WorkOrderInputRequest::new(
                        accepted.id.clone(),
                        accepted.version,
                        WorkOrderInput::close_with(
                            WorkOrderCloseOutcome::Completed,
                            vec![digest.clone()],
                            None,
                            closure.result.clone(),
                        ),
                    ),
                    key("mirror close"),
                )
                .await
                .expect("the carrier mirrors the closure"),
        );

        // The offerer reads the result on its own half; of the evidence it
        // reads the digest and nothing else.
        let own = read(&alice, &sent).await;
        let mirrored = own.closure.as_ref().expect("the offerer's closure");
        assert_eq!(own.state, WorkOrderState::Closed, "{on}");
        assert_eq!(
            mirrored.result.as_deref(),
            Some(RESULT),
            "{on}: the offerer reads the result the holder stated"
        );
        assert_eq!(
            mirrored.evidence,
            vec![digest],
            "{on}: the evidence crosses by digest only"
        );

        // An observer of the exchange is shown what the other side brought
        // back on the sending half, the result included, and no evidence.
        let watcher = ours.as_principal("watcher").observing_orders(observation(
            exchange(),
            4,
            WorkOrderDisclosure::none(),
        ));
        let seen = read(&watcher, &sent).await;
        let shown = seen
            .closure
            .as_ref()
            .expect("the closure an observer reads");
        assert_eq!(
            shown.result.as_deref(),
            Some(RESULT),
            "{on}: an observer reads the result that crossed the exchange"
        );
        assert!(shown.evidence.is_empty(), "{on}: and no evidence");

        // A closure with no result reads as before the member existed.
        let plain = committed(
            alice
                .offer_order(
                    OfferWorkOrderRequest::assign(
                        WorkOrderDesignation::counterpart(exchange(), other_side()),
                        ProposedWorkItem::new("a second count"),
                    ),
                    key("out 2"),
                )
                .await
                .expect("a second offer"),
        )
        .order_id;
        let pending = read(&carrier_here, &plain).await;
        committed(
            carrier_here
                .order_input(acceptance_of(&pending), key("mirror accept 2"))
                .await
                .expect("the carrier mirrors an acceptance"),
        );
        let accepted = read(&carrier_here, &plain).await;
        committed(
            carrier_here
                .order_input(
                    WorkOrderInputRequest::new(
                        accepted.id.clone(),
                        accepted.version,
                        WorkOrderInput::close(
                            WorkOrderCloseOutcome::Completed,
                            vec![WorkOrderEvidenceRef::counterpart_digest(
                                "report",
                                "sha256:dd",
                            )],
                        ),
                    ),
                    key("mirror close 2"),
                )
                .await
                .expect("a mirrored closure without a result"),
        );
        let own = read(&alice, &plain).await;
        assert_eq!(
            own.closure
                .as_ref()
                .and_then(|closure| closure.result.clone()),
            None,
            "{on}: no result where none was stated"
        );
        assert!(
            wire(&own)["closure"].get("result").is_none(),
            "{on}: and no member on the wire"
        );
    }
}

// ---------------------------------------------------------------------------
// Taking an offer back from the other side of an exchange
// ---------------------------------------------------------------------------

fn take_back_reason() -> WorkOrderReason {
    WorkOrderReason::new(WorkOrderReasonCode::Unspecified).with_note("we do it ourselves")
}

/// The kinds of one order's ledger entries, in the ledger's order.
fn ledger_kinds_of(
    ledger: &[(WorkOrderEventKind, WorkOrderId)],
    order: &WorkOrderId,
) -> Vec<WorkOrderEventKind> {
    ledger
        .iter()
        .filter(|(_, id)| id == order)
        .map(|(kind, _)| *kind)
        .collect()
}

fn take_back_of(order_id: &WorkOrderId, version: u64) -> WorkOrderInputRequest {
    WorkOrderInputRequest::new(
        order_id.clone(),
        version,
        WorkOrderInput::withdraw_because(take_back_reason()),
    )
}

/// An offer to the other side of an exchange is decided there, so its
/// offerer cannot withdraw it; it can ask. The offerer's withdraw of a
/// still-offered sending half is a keyed step of its own that ends nothing:
/// the half stays offered, one version on, and holds the request (who asked,
/// when, why), the ledger names it, and the host is told. The same key
/// again is the first receipt; another key is `counterpart_decides`. The
/// other side reads the request and never its note (an observer of the
/// exchange reads the same), and honours
/// it by its own withdraw at the version it read: the half ends withdrawn.
/// On the Memory store and on a SQLite file.
#[tokio::test]
async fn an_offerer_asks_to_take_an_offer_back_and_the_other_side_honours_it() {
    for graph in SeverGraph::both(RowFacts::default) {
        let on = graph.on;
        let alice = graph.as_principal("alice");
        let other = graph.bound(WorkActor::counterpart(exchange(), 4, other_side()));
        let half = graph.offered_sending_half(&exchange()).await.order_id;
        let told_before = graph.facts.moved().len();

        // The request.
        let asked = committed(
            alice
                .order_input(take_back_of(&half, 1), key("take back"))
                .await
                .expect("alice asks to take the offer back"),
        );
        assert_eq!(
            (asked.step, asked.input, asked.state, asked.order_version),
            (
                WorkOrderStep::TakeBack,
                WorkOrderInputKind::TakeBack,
                WorkOrderState::Offered,
                2
            ),
            "{on}: the request is a step of its own and ends nothing"
        );
        let stored = graph
            .stored_orders()
            .await
            .into_iter()
            .find(|order| order.id == half)
            .expect("the half");
        assert_eq!(
            (stored.state, stored.version, stored.terminal_at),
            (WorkOrderState::Offered, 2, None),
            "{on}"
        );
        assert_eq!(
            graph.ledger().await.last(),
            Some(&(WorkOrderEventKind::TakeBackRequested, half.clone())),
            "{on}: the ledger names the request"
        );
        assert_eq!(
            graph.facts.moved().len(),
            told_before + 1,
            "{on}: the host is told of the request"
        );

        // The offerer reads its own request whole.
        let own = read(&alice, &half).await;
        let request = own
            .decision(WorkOrderStep::TakeBack)
            .expect("the request's entry");
        assert_eq!(request.input, WorkOrderInputKind::TakeBack, "{on}");
        assert_eq!(request.reason, Some(take_back_reason()), "{on}");
        assert!(request.identity.is_some(), "{on}");
        assert_eq!(own.state, WorkOrderState::Offered, "{on}");

        // The same key again is the first receipt; another key is the
        // other side's to decide.
        match alice
            .order_input(take_back_of(&half, 1), key("take back"))
            .await
            .expect("the same key again")
        {
            WorkOrderOutcome::Replayed { receipt } => assert_eq!(receipt, asked, "{on}"),
            other => panic!("{on}: expected the first receipt, got {other:?}"),
        }
        let again = refusal(
            alice
                .order_input(take_back_of(&half, 2), key("take back again"))
                .await,
        );
        assert!(
            matches!(again, WorkOrderRefusal::CounterpartDecides { .. }),
            "{on}: {again:?}"
        );

        // The other side reads the request and not its note. The request
        // states no typed cause, so the other side is told no reason at
        // all (the row on the note holds every case of it).
        let seen = read(&other, &half).await;
        assert!(seen.take_back_requested(), "{on}");
        let request = seen
            .decision(WorkOrderStep::TakeBack)
            .expect("the request's entry");
        assert_eq!(request.reason, None, "{on}: the note is the offerer's own");
        assert_eq!(request.identity, None, "{on}");

        // An observer of the exchange reads what the other side is told:
        // the request and its code, never the note.
        let watcher = graph.as_principal("watcher").observing_orders(observation(
            exchange(),
            4,
            crate::WorkOrderDisclosure::none(),
        ));
        let watched = read(&watcher, &half).await;
        let request = watched
            .decision(WorkOrderStep::TakeBack)
            .expect("the request's entry");
        assert_eq!(
            (
                request.input,
                request.reason.clone(),
                request.identity.clone()
            ),
            (WorkOrderInputKind::TakeBack, None, None),
            "{on}: an observer reads the request as the other side does"
        );
        assert_eq!(
            (watched.state, watched.version),
            (WorkOrderState::Offered, 2),
            "{on}"
        );

        // It honours the request at the version it read, and only there.
        let stale = refusal(
            other
                .order_input(
                    WorkOrderInputRequest::new(half.clone(), 1, WorkOrderInput::withdraw()),
                    key("honour, stale"),
                )
                .await,
        );
        assert!(
            matches!(stale, WorkOrderRefusal::StaleOrderVersion { .. }),
            "{on}: {stale:?}"
        );
        let honoured = committed(
            other
                .order_input(withdrawal_of(&seen), key("honour"))
                .await
                .expect("the other side honours the request"),
        );
        assert_eq!(
            (
                honoured.step,
                honoured.input,
                honoured.state,
                honoured.order_version
            ),
            (
                WorkOrderStep::Decision,
                WorkOrderInputKind::Withdraw,
                WorkOrderState::Withdrawn,
                3
            ),
            "{on}"
        );
        let ended = read(&alice, &half).await;
        assert_eq!(ended.state, WorkOrderState::Withdrawn, "{on}");
        assert_eq!(ended.decisions.len(), 3, "{on}");
        assert!(ended.terminal_at.is_some(), "{on}");
        assert_eq!(
            graph.ledger().await.last(),
            Some(&(WorkOrderEventKind::Withdrawn, half.clone())),
            "{on}"
        );
        assert_eq!(
            ledger_kinds_of(&graph.ledger().await, &half),
            [
                WorkOrderEventKind::Offered,
                WorkOrderEventKind::TakeBackRequested,
                WorkOrderEventKind::Withdrawn
            ],
            "{on}: the half's ledger, in order"
        );
        // A withdrawn half takes nothing more.
        let after = refusal(
            other
                .order_input(withdrawal_of(&ended), key("honour twice"))
                .await,
        );
        assert!(
            matches!(after, WorkOrderRefusal::OrderStateMismatch { .. }),
            "{on}: {after:?}"
        );
    }
}

/// A request to take an offer back changes nothing but the request. Where
/// the other side accepts or declines first, or the host severs the half,
/// that is admitted as ever, one version on, and the request's entry stays
/// on the record, and the ledger names that later step as what it is (the
/// entry of the request is named once, by the request). Without a request
/// the other side's withdraw is no input
/// of an acceptor; an order between two parties of this graph is withdrawn
/// by its offerer as ever; and a request names its version. On both stores.
#[tokio::test]
async fn a_request_to_take_an_offer_back_ends_nothing_and_is_overtaken_by_a_decision() {
    for graph in SeverGraph::both(RowFacts::default) {
        let on = graph.on;
        let alice = graph.as_principal("alice");
        let other = graph.bound(WorkActor::counterpart(exchange(), 4, other_side()));
        let offer = |text: &str| {
            let request = OfferWorkOrderRequest::assign(
                WorkOrderDesignation::counterpart(exchange(), other_side()),
                ProposedWorkItem::new(format!("look into {text}")),
            );
            let key = key(&format!("out {text}"));
            let alice = alice.clone();
            async move {
                committed(
                    alice
                        .offer_order(request, key)
                        .await
                        .expect("alice offers to the other side"),
                )
                .order_id
            }
        };
        let ask = |half: &WorkOrderId, text: &str| {
            let request = take_back_of(half, 1);
            let key = key(&format!("take back {text}"));
            let alice = alice.clone();
            async move {
                let asked = committed(
                    alice
                        .order_input(request, key)
                        .await
                        .expect("alice asks to take the offer back"),
                );
                assert_eq!(
                    (asked.input, asked.state, asked.order_version),
                    (WorkOrderInputKind::TakeBack, WorkOrderState::Offered, 2),
                    "{on}: a request is recorded as a request"
                );
            }
        };

        // A request states the version it read.
        let plain = offer("the report").await;
        let stale = refusal(
            alice
                .order_input(take_back_of(&plain, 2), key("take back, stale"))
                .await,
        );
        assert!(
            matches!(stale, WorkOrderRefusal::StaleOrderVersion { .. }),
            "{on}: {stale:?}"
        );
        // Without a request the acceptor on the other side withdraws
        // nothing.
        let pending = read(&other, &plain).await;
        let unasked = refusal(
            other
                .order_input(withdrawal_of(&pending), key("unasked"))
                .await,
        );
        assert!(
            matches!(unasked, WorkOrderRefusal::NotOfferer),
            "{on}: {unasked:?}"
        );
        assert_eq!(read(&alice, &plain).await.version, 1, "{on}");

        // Accepted first: admitted at the version read, and the withdraw
        // that would have honoured the request is refused.
        let accepted = offer("the ledger").await;
        ask(&accepted, "the ledger").await;
        let seen = read(&other, &accepted).await;
        assert_eq!(
            (seen.state, seen.version),
            (WorkOrderState::Offered, 2),
            "{on}"
        );
        let receipt = committed(
            other
                .order_input(acceptance_of(&seen), key("their accept"))
                .await
                .expect("the other side accepts first"),
        );
        assert_eq!(
            (receipt.state, receipt.order_version),
            (WorkOrderState::Accepted, 3),
            "{on}"
        );
        let held = read(&alice, &accepted).await;
        assert!(
            held.decision(WorkOrderStep::TakeBack).is_some(),
            "{on}: the request stays on the record"
        );
        let late = refusal(
            other
                .order_input(
                    withdrawal_of(&read(&other, &accepted).await),
                    key("too late"),
                )
                .await,
        );
        assert!(
            matches!(late, WorkOrderRefusal::OrderStateMismatch { .. }),
            "{on}: {late:?}"
        );
        assert_eq!(
            ledger_kinds_of(&graph.ledger().await, &accepted),
            [
                WorkOrderEventKind::Offered,
                WorkOrderEventKind::TakeBackRequested,
                WorkOrderEventKind::Accepted
            ],
            "{on}: the accept is named as an accept"
        );
        // The other side closes the half it accepted, one version on again.
        let held = read(&other, &accepted).await;
        let receipt = committed(
            other
                .order_input(
                    WorkOrderInputRequest::new(
                        held.id.clone(),
                        held.version,
                        WorkOrderInput::close_because(
                            crate::order::WorkOrderCloseOutcome::Cancelled,
                            Vec::new(),
                            WorkOrderReason::new(WorkOrderReasonCode::Unspecified),
                        ),
                    ),
                    key("their closure"),
                )
                .await
                .expect("the other side closes"),
        );
        assert_eq!(
            (receipt.step, receipt.state, receipt.order_version),
            (WorkOrderStep::Closure, WorkOrderState::Closed, 4),
            "{on}"
        );
        assert_eq!(
            ledger_kinds_of(&graph.ledger().await, &accepted),
            [
                WorkOrderEventKind::Offered,
                WorkOrderEventKind::TakeBackRequested,
                WorkOrderEventKind::Accepted,
                WorkOrderEventKind::Closed
            ],
            "{on}"
        );

        // Declined first.
        let declined = offer("the forecast").await;
        ask(&declined, "the forecast").await;
        let seen = read(&other, &declined).await;
        let receipt = committed(
            other
                .order_input(decline_of(&seen), key("their decline"))
                .await
                .expect("the other side declines first"),
        );
        assert_eq!(
            (receipt.state, receipt.order_version),
            (WorkOrderState::Declined, 3),
            "{on}"
        );
        assert_eq!(
            ledger_kinds_of(&graph.ledger().await, &declined),
            [
                WorkOrderEventKind::Offered,
                WorkOrderEventKind::TakeBackRequested,
                WorkOrderEventKind::Declined
            ],
            "{on}: the decline is named as a decline"
        );

        // The host severs a half that holds a request as any offered half.
        let severed = offer("the audit").await;
        ask(&severed, "the audit").await;
        let receipt = committed(
            graph
                .host()
                .sever_order(sever_of(&severed, "the pair is withdrawn"))
                .await
                .expect("the host severs the half"),
        );
        assert_eq!(
            (receipt.state, receipt.order_version),
            (WorkOrderState::Severed, 3),
            "{on}"
        );
        assert_eq!(
            ledger_kinds_of(&graph.ledger().await, &severed),
            [
                WorkOrderEventKind::Offered,
                WorkOrderEventKind::TakeBackRequested,
                WorkOrderEventKind::Severed
            ],
            "{on}: the host's sever is named as a sever"
        );

        // A half accepted after a request ends as any accepted sending half
        // does, one version on: by the other side's report that its holder's
        // seat ended, and by the host's sever.
        let reported = offer("the survey").await;
        ask(&reported, "the survey").await;
        committed(
            other
                .order_input(
                    acceptance_of(&read(&other, &reported).await),
                    key("their accept of the survey"),
                )
                .await
                .expect("the other side accepts"),
        );
        let held = read(&other, &reported).await;
        assert!(held.take_back_requested(), "{on}");
        let receipt = committed(
            other
                .order_input(
                    WorkOrderInputRequest::new(
                        held.id.clone(),
                        held.version,
                        WorkOrderInput::sever(),
                    ),
                    key("their holder is gone"),
                )
                .await
                .expect("the other side severs its half"),
        );
        assert_eq!(
            (receipt.state, receipt.order_version),
            (WorkOrderState::Severed, 4),
            "{on}"
        );
        let cut = offer("the census").await;
        ask(&cut, "the census").await;
        committed(
            other
                .order_input(
                    acceptance_of(&read(&other, &cut).await),
                    key("their accept of the census"),
                )
                .await
                .expect("the other side accepts"),
        );
        let receipt = committed(
            graph
                .host()
                .sever_order(sever_of(&cut, "the pair is withdrawn"))
                .await
                .expect("the host severs the accepted half"),
        );
        assert_eq!(
            (receipt.state, receipt.order_version),
            (WorkOrderState::Severed, 4),
            "{on}"
        );

        // Between two parties of this graph a withdraw is a withdrawal.
        let item = {
            let service = graph.unbound();
            let item = service
                .create(create("a local matter"))
                .await
                .expect("create item");
            service
                .claim(ClaimWorkItemRequest {
                    id: item.id,
                    realm_id: None,
                    namespace: None,
                    expected_revision: item.revision,
                    owner: WorkOwner::new(principal("alice")),
                    lease_seconds: None,
                    lease_expires_at: None,
                })
                .await
                .expect("claim item")
        };
        let local = committed(
            alice
                .offer_order(offer_to(&principal("bob"), &item), key("to bob"))
                .await
                .expect("alice offers to bob"),
        )
        .order_id;
        let receipt = committed(
            alice
                .order_input(take_back_of(&local, 1), key("withdraw from bob"))
                .await
                .expect("alice withdraws"),
        );
        assert_eq!(
            (
                receipt.step,
                receipt.input,
                receipt.state,
                receipt.order_version
            ),
            (
                WorkOrderStep::Decision,
                WorkOrderInputKind::Withdraw,
                WorkOrderState::Withdrawn,
                2
            ),
            "{on}"
        );
    }
}

/// Only the party that made a request to take an offer back reads its note.
/// Everyone else who reads it (the other side, an observer of the exchange,
/// an operator of the offerer's own graph) is told the request's typed cause
/// where it states one and no reason otherwise. So its read of a request
/// that states only a note is its read of a request that states no reason
/// at all, and its read of a typed cause with a note is its read of the
/// typed cause alone: no read but the writer's tells whether a note exists.
/// On both stores.
#[tokio::test]
async fn only_its_writer_reads_the_note_of_a_request_and_no_other_read_tells_whether_one_exists() {
    for graph in SeverGraph::both(RowFacts::default) {
        let on = graph.on;
        let alice = graph.as_principal("alice");
        let other = graph.bound(WorkActor::counterpart(exchange(), 4, other_side()));
        let watcher = graph.as_principal("watcher").observing_orders(observation(
            exchange(),
            4,
            crate::WorkOrderDisclosure::none(),
        ));
        let operator = graph.as_principal("ops").as_order_operator();
        let typed = WorkOrderReasonCode::ProtocolUnsupported;
        let note = "we do it ourselves";
        let stated = [
            (
                "a note alone",
                Some(WorkOrderReason::new(WorkOrderReasonCode::Unspecified).with_note(note)),
            ),
            ("no reason", None),
            (
                "a typed cause and a note",
                Some(WorkOrderReason::new(typed).with_note(note)),
            ),
            ("a typed cause alone", Some(WorkOrderReason::new(typed))),
        ];
        let mut halves = Vec::new();
        for (what, reason) in &stated {
            let half = committed(
                alice
                    .offer_order(
                        OfferWorkOrderRequest::assign(
                            WorkOrderDesignation::counterpart(exchange(), other_side()),
                            ProposedWorkItem::new(format!("look into {what}")),
                        ),
                        key(&format!("out: {what}")),
                    )
                    .await
                    .expect("alice offers to the other side"),
            )
            .order_id;
            let input = match reason {
                Some(reason) => WorkOrderInput::withdraw_because(reason.clone()),
                None => WorkOrderInput::withdraw(),
            };
            committed(
                alice
                    .order_input(
                        WorkOrderInputRequest::new(half.clone(), 1, input),
                        key(&format!("take back: {what}")),
                    )
                    .await
                    .expect("alice asks to take the offer back"),
            );
            // The writer reads what it stated, whole.
            let own = read(&alice, &half).await;
            assert_eq!(
                own.decision(WorkOrderStep::TakeBack)
                    .expect("the request's entry")
                    .reason,
                *reason,
                "{on}: {what}"
            );
            halves.push(half);
        }

        for (who, reader) in [
            ("the other side", &other),
            ("an observer", &watcher),
            ("an operator", &operator),
        ] {
            let mut told = Vec::new();
            for half in &halves {
                let seen = read(reader, half).await;
                assert!(seen.take_back_requested(), "{on}: {who}");
                let request = seen
                    .decision(WorkOrderStep::TakeBack)
                    .expect("the request's entry");
                assert_eq!(request.identity, None, "{on}: {who}");
                told.push(request.reason.clone());
            }
            assert_eq!(
                told,
                [
                    None,
                    None,
                    Some(WorkOrderReason::new(typed)),
                    Some(WorkOrderReason::new(typed))
                ],
                "{on}: {who} is told the typed cause and never the note, and nothing where only a note was stated"
            );
        }
    }
}

/// The records of the item ledger in the row's scope, as the store wrote
/// them: each event with who wrote it.
async fn item_records(graph: &SeverGraph) -> Vec<crate::WorkGraphEventRecord> {
    graph
        .unbound()
        .events_page_in_feed(
            crate::WorkGraphEventFilter::default(),
            &crate::WorkGraphFeedFilter::default(),
        )
        .await
        .expect("the item ledger's records")
        .events
}

/// An order step that changes this graph's work appends its events of the
/// item ledger as somebody's: as the caller the host bound on the service
/// (`for_caller`) where it bound one, and otherwise as the actor it bound
/// for orders, by that actor's own owner key. No event of such a step is
/// nobody's own. On the Memory store and on a SQLite file.
#[tokio::test]
async fn the_item_events_an_order_step_appends_say_who_wrote_them() {
    for graph in SeverGraph::both(RowFacts::default) {
        let on = graph.on;

        // No caller bound: bob accepts an assignment of the other side. The
        // item it makes, its claim and what else the step writes are bob's.
        let before = item_records(&graph).await.len();
        graph
            .accepted_receiving_half(&exchange(), &principal_actor("bob"))
            .await;
        let written = item_records(&graph).await.split_off(before);
        assert!(
            !written.is_empty(),
            "{on}: the accepted assignment wrote to the item ledger"
        );
        for record in &written {
            assert_eq!(
                record.actor.as_ref(),
                Some(&principal("bob")),
                "{on}: {:?} is the acceptor's own",
                record.event.kind
            );
        }

        // A caller bound by the host: the step is written for that caller,
        // whoever the order's actor is.
        let unbound = graph.unbound();
        let item = unbound.create(create("review")).await.expect("create item");
        let item = unbound
            .claim(ClaimWorkItemRequest {
                id: item.id,
                realm_id: None,
                namespace: None,
                expected_revision: item.revision,
                owner: WorkOwner::new(principal("alice")),
                lease_seconds: None,
                lease_expires_at: None,
            })
            .await
            .expect("claim item");
        let offered = committed(
            graph
                .as_principal("alice")
                .offer_order(offer_to(&principal("carol"), &item), key("transfer-1"))
                .await
                .expect("alice offers carol the item"),
        );
        let session = WorkOwnerKey::session("session-of-carol").expect("session key");
        let carol = graph
            .as_principal("carol")
            .for_caller(session.clone())
            .await
            .expect("a service bound to the caller");
        let pending = read(&carol, &offered.order_id).await;
        let before = item_records(&graph).await.len();
        committed(
            carol
                .order_input(acceptance_of(&pending), key("accept-transfer-1"))
                .await
                .expect("carol accepts"),
        );
        let written = item_records(&graph).await.split_off(before);
        assert!(
            !written.is_empty(),
            "{on}: the accepted transfer wrote to the item ledger"
        );
        for record in &written {
            assert_eq!(
                record.actor.as_ref(),
                Some(&session),
                "{on}: {:?} is the bound caller's own",
                record.event.kind
            );
        }

        // The feed without carol's own events leaves the transfer's out and
        // keeps bob's.
        let others = carol
            .events_page_in_feed(
                crate::WorkGraphEventFilter::default(),
                &crate::WorkGraphFeedFilter::default().excluding_own(true),
            )
            .await
            .expect("the feed without the caller's own events")
            .events;
        assert!(
            others
                .iter()
                .all(|record| record.actor.as_ref() != Some(&session)),
            "{on}"
        );
        assert!(
            others
                .iter()
                .any(|record| record.actor.as_ref() == Some(&principal("bob"))),
            "{on}"
        );
    }
}

/// Time alone can change the standing shown on a page. Move the Memory
/// store's clock inside the delivery read without recording an expiry.
#[tokio::test]
async fn a_page_rechecks_standing_at_the_store_time_after_the_delivery_answer() {
    let rig = Rig::new(RowFacts::default());
    rig.facts.exchange(&exchange(), Some(4));
    let alice = rig.as_principal("alice");
    let until = millis(rig.store_time().await + chrono::Duration::days(1));
    let request =
        to_the_other_side().with_terms(WorkOrderTerms::default().with_offer_expires_at(until));
    let receipt = committed(
        alice
            .offer_order(request, key("timed-offer"))
            .await
            .unwrap(),
    );
    let store = rig.store.clone();
    rig.facts.during_delivery_of(
        &receipt.order_id,
        Box::pin(async move {
            store.advance_time(chrono::Duration::days(2));
        }),
    );
    assert!(matches!(
        alice.orders_page(WorkOrderFilter::default()).await,
        Err(WorkOrderError::Graph(WorkGraphError::Conflict(_)))
    ));
    assert_eq!(
        rig.facts.take_delivery_questions().as_slice(),
        std::slice::from_ref(&receipt.order_id)
    );
    let rows = page(&alice, WorkOrderFilter::default()).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, receipt.order_id);
    assert_eq!(rows[0].version, receipt.order_version);
    assert_eq!(rows[0].standing, WorkOrderStanding::OfferExpiredUnobserved);
    assert_eq!(
        rig.ledger().await,
        [(WorkOrderEventKind::Offered, receipt.order_id)]
    );
}

/// Even an assignment with no local parent or subject item can change
/// while the host answers. Its old delivery fact must not accompany the
/// new decision or turn the old offer into the result of a by-id read.
#[tokio::test]
async fn a_by_id_delivery_answer_belongs_to_the_unchanged_offer() {
    for graph in SeverGraph::both(RowFacts::default) {
        let id = graph.offered_sending_half(&exchange()).await.order_id;
        let alice = graph.as_principal("alice");
        let other = graph.bound(WorkActor::counterpart(exchange(), 4, other_side()));
        let decline = decline_of(&read(&other, &id).await);
        graph.facts.during_delivery_of(
            &id,
            Box::pin(async move {
                committed(other.order_input(decline, key("decline")).await.unwrap());
            }),
        );
        assert!(matches!(
            alice.get_order(&id).await,
            Err(WorkOrderError::Graph(WorkGraphError::Conflict(_)))
        ));
        let current = read(&alice, &id).await;
        assert_eq!(current.state, WorkOrderState::Declined);
        assert_eq!(current.carried, None);
        assert_eq!(graph.facts.take_delivery_questions(), [id]);
    }
}

/// A delivery answer does not keep a grant on the local parent of a sending
/// half. The same by-id rule applies to its offerer and to a marked operator.
#[tokio::test]
async fn a_delivery_answer_does_not_keep_a_parent_visible() {
    use crate::{WorkAudience, WorkGraphAudienceGrant, WorkOrderParent};

    for operator in [false, true] {
        for graph in SeverGraph::both(RowFacts::default) {
            graph.store.opt_into_named_audiences().await.unwrap();
            let team = WorkAudience::new("reviewers").unwrap();
            let host = graph
                .unbound()
                .with_audience_grant(WorkGraphAudienceGrant::host().assigning([team.clone()]));
            let parent = claim_for_order(&host, &principal("alice"), "parent").await;
            let alice = graph.as_principal("alice");
            let request = to_the_other_side().with_parent(WorkOrderParent::new(parent.id.clone()));
            let id =
                committed(alice.offer_order(request, key("send-child")).await.unwrap()).order_id;
            let reader = if operator {
                graph.as_principal("ops").as_order_operator()
            } else {
                alice
            }
            .with_audience_grant(WorkGraphAudienceGrant::outside_every_audience());
            assert_eq!(
                read(&reader, &id).await.carried,
                Some(crate::WorkOrderCarried::NotKnown)
            );
            assert_eq!(
                graph.facts.take_delivery_questions().as_slice(),
                std::slice::from_ref(&id)
            );
            let ledger = graph.ledger().await;
            graph.facts.during_delivery_of(
                &id,
                Box::pin(async move {
                    host.set_audience(None, None, parent.id, parent.revision, Some(team))
                        .await
                        .expect("change only the parent's audience");
                }),
            );
            for _ in 0..2 {
                assert!(
                    matches!(reader.get_order(&id).await,
                    Err(WorkOrderError::Refused(WorkOrderRefusal::OrderNotFound { order_id }))
                        if order_id == id),
                    "{}",
                    graph.on
                );
            }
            assert_eq!(graph.facts.take_delivery_questions(), [id]);
            assert_eq!(graph.ledger().await, ledger);
        }
    }
}

/// Start after a real cursor. While the host answers for the last emitted
/// row, the counterpart decides either an already buffered row or the only
/// offered lookahead. Neither the old row nor the old cursor may be served.
#[tokio::test]
async fn an_order_page_rechecks_its_rows_and_lookahead_after_the_last_delivery_answer() {
    for change_buffered in [true, false] {
        for graph in SeverGraph::both(RowFacts::default) {
            let alice = graph.as_principal("alice");
            for k in ["one", "two", "three", "four"] {
                committed(
                    alice
                        .offer_order(to_the_other_side(), key(k))
                        .await
                        .unwrap(),
                );
            }
            // Store order, not creation-loop order: timestamps can tie.
            let sorted = graph.stored_orders().await;
            let [prefix, first, second, lookahead] = sorted.as_slice() else {
                panic!("{}: expected four offers", graph.on);
            };
            let mut filter = WorkOrderFilter {
                exchange: Some(exchange()),
                states: [WorkOrderState::Offered].into_iter().collect(),
                limit: Some(1),
                ..Default::default()
            };
            let (start, cursor) = alice.orders_page(filter.clone()).await.unwrap();
            assert_eq!(start.len(), 1);
            assert_eq!(start[0].id, prefix.id);
            assert_eq!(
                graph.facts.take_delivery_questions().as_slice(),
                std::slice::from_ref(&prefix.id)
            );
            filter.cursor = Some(cursor.expect("three more offered orders"));
            filter.limit = Some(2);

            let other = graph.bound(WorkActor::counterpart(exchange(), 4, other_side()));
            let target = if change_buffered { first } else { lookahead };
            let decline = decline_of(&read(&other, &target.id).await);
            graph.facts.during_delivery_of(
                &second.id,
                Box::pin(async move {
                    committed(other.order_input(decline, key("decide")).await.unwrap());
                }),
            );
            let answer = alice.orders_page(filter.clone()).await;
            assert_eq!(
                graph.facts.take_delivery_questions(),
                [first.id.clone(), second.id.clone()]
            );
            let (rows, cursor) = if change_buffered {
                assert!(matches!(
                    answer,
                    Err(WorkOrderError::Graph(WorkGraphError::Conflict(_)))
                ));
                alice
                    .orders_page(filter)
                    .await
                    .expect("fresh page after the changed row")
            } else {
                answer.expect("unchanged emitted rows, recomputed lookahead")
            };
            let expected = if change_buffered {
                [&second.id, &lookahead.id]
            } else {
                [&first.id, &second.id]
            };
            assert!(rows.iter().map(|row| &row.id).eq(expected));
            assert!(
                cursor.is_none(),
                "{}: no more offered orders after these two",
                graph.on
            );
        }
    }
}

/// The offerer of an order sent to the other side of an exchange is told,
/// on its read, whether that side has the offer yet: the host's answer as
/// it is given, one of three values and no cause. Nobody else is told,
/// nothing else is asked, and an absent member never says "carried".
#[tokio::test]
async fn the_offerer_reads_whether_the_other_side_has_its_offer_yet_and_nobody_else_is_told() {
    use crate::WorkOrderCarried;

    let rig = Rig::new(RowFacts::default());
    rig.facts.exchange(&exchange(), Some(4));
    let alice = rig.as_principal("alice");
    let sent = committed(
        alice
            .offer_order(to_the_other_side(), key("offer-1"))
            .await
            .expect("the offer to the other side"),
    )
    .order_id;
    let asked = || {
        rig.facts
            .carried_asked
            .lock()
            .expect("carried asked")
            .clone()
    };
    let says = |answer: WorkOrderCarried| {
        *rig.facts.carried.lock().expect("carried") = Some(answer);
    };
    let question = (exchange().as_str().to_string(), 4, sent.clone());
    assert!(asked().is_empty(), "an offer asks nothing of it");

    // The host's answer is shown as it is given, on the read by id and on
    // the page, and each read asks once: it names the exchange, the
    // generation the other side is pinned under, and the order.
    for (answer, name) in [
        (WorkOrderCarried::NotYet, "not_yet"),
        (WorkOrderCarried::Carried, "carried"),
        (WorkOrderCarried::NotKnown, "not_known"),
    ] {
        says(answer);
        let before = asked().len();
        let by_id = read(&alice, &sent).await;
        assert_eq!(by_id.state, WorkOrderState::Offered, "{name}");
        assert_eq!(by_id.carried, Some(answer), "{name}: the read by id");
        assert_eq!(
            wire(&by_id)["carried"],
            serde_json::json!(name),
            "{name}: the read's wire form"
        );
        assert_eq!(answer.as_str(), name);
        let listed = page(&alice, WorkOrderFilter::default()).await;
        assert_eq!(listed.len(), 1, "{name}");
        assert_eq!(listed[0].carried, Some(answer), "{name}: the page");
        assert_eq!(
            asked()[before..],
            [question.clone(), question.clone()],
            "{name}: each read asks once, about this order"
        );
    }

    // A host that implements no such answer cannot tell, and says so: it
    // is never read as "carried". A service with no host answers asks
    // nobody and says nothing, and an absent member is left out of the
    // wire form.
    let quiet: Arc<dyn WorkOrderHostFacts> = Arc::new(AnswersOnly(RowFacts::default()));
    let on_a_quiet_host = rig
        .unbound()
        .bound_to(principal_actor("alice"))
        .with_order_host_facts(quiet);
    assert_eq!(
        read(&on_a_quiet_host, &sent).await.carried,
        Some(WorkOrderCarried::NotKnown),
        "a host without the answer"
    );
    let without_a_host = rig.unbound().bound_to(principal_actor("alice"));
    let unasked = read(&without_a_host, &sent).await;
    assert_eq!(unasked.carried, None, "no host answers");
    assert!(
        wire(&unasked).get("carried").is_none(),
        "an absent member is left out"
    );

    // An operator the host marked reads the order as a party does, so it
    // is told what the offerer is told.
    says(WorkOrderCarried::NotYet);
    let ops = rig.as_principal("ops").as_order_operator();
    assert_eq!(
        read(&ops, &sent).await.carried,
        Some(WorkOrderCarried::NotYet),
        "an operator"
    );

    // Nobody else is told, and the host is not asked for them: the party
    // on the other side, which reads the order as its acceptor, and an
    // observer of the exchange.
    let before = asked().len();
    let other = rig.bound(WorkActor::counterpart(exchange(), 4, other_side()));
    assert_eq!(read(&other, &sent).await.carried, None, "the other side");
    let theirs = page(&other, WorkOrderFilter::default()).await;
    assert_eq!(theirs.len(), 1);
    assert_eq!(theirs[0].carried, None, "the other side's page");
    let watcher = rig.as_principal("watcher").observing_orders(observation(
        exchange(),
        4,
        crate::WorkOrderDisclosure::none(),
    ));
    let observed = read(&watcher, &sent).await;
    assert_eq!(observed.carried, None, "an observer");
    assert!(wire(&observed).get("carried").is_none(), "an observer");
    assert_eq!(asked().len(), before, "nobody but the offerer is asked for");

    // An order that is no sending half asks nothing: one between two
    // parties of this graph, and one the other side offered.
    let item = rig.item_held_by(&principal("alice"), "the report").await;
    let local = committed(
        alice
            .offer_order(offer_to(&principal("bob"), &item), key("offer-2"))
            .await
            .expect("an offer to a party of this graph"),
    )
    .order_id;
    let received = committed(
        other
            .offer_order(
                from_the_other_side(&principal("alice"), "their-order-1"),
                key("in-1"),
            )
            .await
            .expect("the other side's offer"),
    )
    .order_id;
    for (what, order) in [("a local order", &local), ("a receiving half", &received)] {
        assert_eq!(read(&alice, order).await.carried, None, "{what}");
    }
    assert_eq!(
        read(&rig.as_principal("bob"), &local).await.carried,
        None,
        "the acceptor of a local order"
    );
    assert_eq!(asked().len(), before, "no sending half, no question");
    // A page of all three asks for the sending half alone.
    let listed = page(&alice, WorkOrderFilter::default()).await;
    assert_eq!(listed.len(), 3);
    for order in &listed {
        assert_eq!(
            order.carried,
            (order.id == sent).then_some(WorkOrderCarried::NotYet),
            "{:?}",
            order.id
        );
    }
    assert_eq!(asked().len(), before + 1, "one question for the page");

    // Once the other side has decided, the order's own state says what
    // came of the offer: nothing is asked and nothing is said.
    let offered = read(&other, &sent).await;
    committed(
        other
            .order_input(acceptance_of(&offered), key("accept"))
            .await
            .expect("the other side accepts"),
    );
    let before = asked().len();
    let accepted = read(&alice, &sent).await;
    assert_eq!(accepted.state, WorkOrderState::Accepted);
    assert_eq!(accepted.carried, None, "an accepted order");
    assert_eq!(read(&ops, &sent).await.carried, None, "an operator, later");
    assert!(
        page(&alice, WorkOrderFilter::default())
            .await
            .iter()
            .all(|order| order.carried.is_none()),
        "a page with no offered sending half"
    );
    assert_eq!(asked().len(), before, "a decided order asks nothing");
}

/// The page of every order of the scope, as `service`'s actor is listed
/// it ([`WorkGraphService::operator_orders_page`]).
async fn operator_page(service: &WorkGraphService, filter: WorkOrderFilter) -> Vec<WorkOrderRead> {
    let (page, _) = service
        .operator_orders_page(filter)
        .await
        .expect("the page of every order");
    page
}

/// Three orders `alice` offered `bob`, in the order they were made: one
/// still offered, one `bob` accepted, one `bob` declined.
async fn three_orders_of_two_others(graph: &SeverGraph) -> Vec<WorkOrderId> {
    let alice = graph.as_principal("alice");
    let bob = graph.as_principal("bob");
    let mut made = Vec::new();
    for (n, decided) in [None, Some(true), Some(false)].into_iter().enumerate() {
        let item = claim_for_order(
            &graph.unbound(),
            &principal("alice"),
            &format!("report {n}"),
        )
        .await;
        let offer = committed(
            alice
                .offer_order(
                    offer_to(&principal("bob"), &item),
                    key(&format!("offer-{n}")),
                )
                .await
                .expect("offer"),
        );
        let seen = read(&bob, &offer.order_id).await;
        let decision = match decided {
            None => None,
            Some(true) => Some(acceptance_of(&seen)),
            Some(false) => Some(decline_of(&seen)),
        };
        if let Some(decision) = decision {
            committed(
                bob.order_input(decision, key(&format!("decision-{n}")))
                    .await
                    .expect("the acceptor's decision"),
            );
        }
        made.push(offer.order_id);
    }
    made
}

/// An operator the host marked is listed every order of its scope, and each
/// row is the order as the operator reads it by its id: the page is that
/// read made for every order, and nothing wider. The operator's own page
/// still holds nothing it is no party of. A filter narrows the page and a
/// cursor continues it as for a party's own.
#[tokio::test]
async fn an_operator_s_page_is_its_read_by_id_of_every_order_of_the_scope() {
    for graph in SeverGraph::both(RowFacts::default) {
        let made = three_orders_of_two_others(&graph).await;
        let ops = graph.as_principal("ops").as_order_operator();

        let mut one_by_one = BTreeMap::new();
        for id in &made {
            one_by_one.insert(id.clone(), read(&ops, id).await);
        }
        let listed = operator_page(&ops, WorkOrderFilter::default()).await;
        assert_eq!(listed.len(), made.len(), "{}", graph.on);
        for order in &listed {
            assert_eq!(
                Some(order),
                one_by_one.get(&order.id),
                "{}: a row is the order as the operator reads it by its id",
                graph.on
            );
            assert!(
                order
                    .decisions
                    .iter()
                    .all(|decision| decision.identity.is_none()),
                "{}: the operator made no input, and is shown no party's key",
                graph.on
            );
        }
        assert_eq!(ids(&listed), made.iter().cloned().collect(), "{}", graph.on);

        // The actor's own page is unchanged by the mark: nothing the
        // operator is no party of.
        assert_eq!(
            page(&ops, WorkOrderFilter::default()).await,
            Vec::new(),
            "{}: the operator's own page",
            graph.on
        );
        // `mine` asks for the actor's own part, on either page.
        let own_part = WorkOrderFilter {
            mine: Some(crate::order::WorkOrderRole::Offerer),
            ..Default::default()
        };
        assert_eq!(
            operator_page(&ops, own_part).await,
            Vec::new(),
            "{}: a page that asks for the operator's own part",
            graph.on
        );

        // A filter narrows the page.
        let accepted = WorkOrderFilter {
            states: [WorkOrderState::Accepted].into_iter().collect(),
            ..Default::default()
        };
        assert_eq!(
            ids(&operator_page(&ops, accepted).await),
            [made[1].clone()].into_iter().collect(),
            "{}: the accepted order alone",
            graph.on
        );
        let to_bob = WorkOrderFilter {
            acceptor: Some(WorkOrderDesignation::local(principal("bob"))),
            ..Default::default()
        };
        assert_eq!(
            operator_page(&ops, to_bob).await.len(),
            3,
            "{}: by a party",
            graph.on
        );
        let to_nobody = WorkOrderFilter {
            acceptor: Some(WorkOrderDesignation::local(principal("carol"))),
            ..Default::default()
        };
        assert_eq!(
            operator_page(&ops, to_nobody).await,
            Vec::new(),
            "{}",
            graph.on
        );

        // A page of two, and the page its cursor continues: the three
        // orders, each once, in the order of the whole page.
        let mut paged = WorkOrderFilter {
            limit: Some(2),
            ..Default::default()
        };
        let (first, cursor) = ops
            .operator_orders_page(paged.clone())
            .await
            .expect("the first page");
        assert_eq!(first.len(), 2, "{}", graph.on);
        paged.cursor = Some(cursor.expect("a third order remains"));
        let (second, end) = ops
            .operator_orders_page(paged)
            .await
            .expect("the second page");
        assert!(end.is_none(), "{}: no fourth order", graph.on);
        let in_pages: Vec<_> = first.into_iter().chain(second).collect();
        assert_eq!(in_pages, listed, "{}: the pages are the page", graph.on);
    }
}

/// The page of every order is the host's to give: it is served under the
/// mark the host set after it bound the actor, and refused to everybody
/// else, whatever the scope holds and whatever the filter says. A principal
/// the host did not mark (a stranger, and a party of every order), a member
/// the mark was set on, and a service bound again after the mark are
/// refused as invalid input, in words that name the mark: the host asked
/// this service for a read its binding does not give, and the read has no
/// smaller answer. A service bound to no actor is refused as it is
/// everywhere. Each bound actor still lists its own orders on its own
/// page.
#[tokio::test]
async fn the_page_of_every_order_is_refused_without_the_host_s_mark() {
    let reviewer = member("reviewer");
    for graph in
        SeverGraph::both(|| RowFacts::default().with_member(&member("reviewer"), Some(seat(1))))
    {
        let made = three_orders_of_two_others(&graph).await;

        let stranger = graph.as_principal("carol");
        let bob = graph.as_principal("bob");
        // The mark counts only for a host principal: a member it was set on
        // is no operator.
        let marked_member = graph
            .bound(WorkActor::mob_member(reviewer.clone(), seat(1)).expect("member"))
            .as_order_operator();
        assert!(!marked_member.is_order_operator(), "{}", graph.on);
        // The mark is of the binding: binding again clears it.
        let bound_again = graph
            .as_principal("ops")
            .as_order_operator()
            .bound_to(principal_actor("ops"));
        assert!(!bound_again.is_order_operator(), "{}", graph.on);

        let own_part = WorkOrderFilter {
            mine: Some(crate::order::WorkOrderRole::Acceptor),
            ..Default::default()
        };
        let one = WorkOrderFilter {
            limit: Some(1),
            ..Default::default()
        };
        let filters = [WorkOrderFilter::default(), own_part, one];
        for (who, service) in [
            ("a principal the host did not mark", &stranger),
            ("a party of every order, without the mark", &bob),
            ("a member the mark was set on", &marked_member),
            ("a service bound again after the mark", &bound_again),
        ] {
            for filter in &filters {
                let answer = service.operator_orders_page(filter.clone()).await;
                assert!(
                    matches!(
                        &answer,
                        Err(WorkOrderError::Graph(WorkGraphError::InvalidInput(words)))
                            if words.contains("operator mark")
                    ),
                    "{}: {who} is refused the page of every order as invalid input that names \
                     the mark ({filter:?}): {answer:?}",
                    graph.on
                );
            }
        }
        // No actor: the refusal of every order read.
        for filter in &filters {
            let answer = graph
                .unbound()
                .as_order_operator()
                .operator_orders_page(filter.clone())
                .await;
            assert!(
                matches!(
                    answer,
                    Err(WorkOrderError::Refused(WorkOrderRefusal::ActorRequired))
                ),
                "{}: an unbound service ({filter:?}): {answer:?}",
                graph.on
            );
        }

        // The refusal takes nothing from an actor's own page.
        assert_eq!(
            ids(&page(&bob, WorkOrderFilter::default()).await),
            made.iter().cloned().collect(),
            "{}: a party's own page",
            graph.on
        );
        assert_eq!(
            page(&stranger, WorkOrderFilter::default()).await,
            Vec::new(),
            "{}: a stranger's own page",
            graph.on
        );
    }
}

/// The mark alone widens nothing. The actor's own page of a service the
/// host marked is, byte for byte, the page of the same actor without the
/// mark, in a scope that holds an order of the operator's own beside the
/// orders of two others: whole, by a part, by a state and across a cursor.
/// Only the page that is asked for by its own name holds the others'
/// orders.
#[tokio::test]
async fn an_operator_s_own_page_is_the_page_of_the_same_actor_without_the_mark() {
    for graph in SeverGraph::both(RowFacts::default) {
        let others = three_orders_of_two_others(&graph).await;
        let item = claim_for_order(&graph.unbound(), &principal("ops"), "the operator's own").await;
        let own = committed(
            graph
                .as_principal("ops")
                .offer_order(offer_to(&principal("bob"), &item), key("ops-offers"))
                .await
                .expect("the operator's own offer"),
        );
        let marked = graph.as_principal("ops").as_order_operator();
        assert!(marked.is_order_operator(), "{}", graph.on);
        let unmarked = graph.as_principal("ops");

        for filter in [
            WorkOrderFilter::default(),
            WorkOrderFilter {
                mine: Some(crate::order::WorkOrderRole::Offerer),
                ..Default::default()
            },
            WorkOrderFilter {
                mine: Some(crate::order::WorkOrderRole::Acceptor),
                ..Default::default()
            },
            WorkOrderFilter {
                states: [WorkOrderState::Accepted].into_iter().collect(),
                ..Default::default()
            },
            WorkOrderFilter {
                limit: Some(1),
                ..Default::default()
            },
        ] {
            let with_the_mark = marked
                .orders_page(filter.clone())
                .await
                .expect("the marked actor's own page");
            let without_it = unmarked
                .orders_page(filter.clone())
                .await
                .expect("the same actor's own page");
            assert_eq!(
                serde_json::to_string(&with_the_mark).expect("wire form"),
                serde_json::to_string(&without_it).expect("wire form"),
                "{}: the mark changed the actor's own page ({filter:?})",
                graph.on
            );
        }
        assert_eq!(
            ids(&page(&marked, WorkOrderFilter::default()).await),
            [own.order_id.clone()].into_iter().collect(),
            "{}: the operator's own page holds its own order and no other",
            graph.on
        );
        assert_eq!(
            operator_page(&marked, WorkOrderFilter::default())
                .await
                .len(),
            others.len() + 1,
            "{}: the page of every order holds the others' orders too",
            graph.on
        );
    }
}

/// The page of every order is a read: nothing is written for it. The
/// orders of the scope as the store keeps them, the order ledger and the
/// items are the same, record for record, before the page and after it:
/// whole, by a state, and page by page across its cursors.
#[tokio::test]
async fn an_operator_s_page_writes_nothing() {
    for graph in SeverGraph::both(RowFacts::default) {
        let made = three_orders_of_two_others(&graph).await;
        let ops = graph.as_principal("ops").as_order_operator();
        let items = crate::WorkItemFilter {
            realm_id: Some(REALM.to_string()),
            namespace: Some(WorkNamespace::default()),
            include_terminal: true,
            ..Default::default()
        };
        let before = (
            graph.stored_orders().await,
            graph.ledger().await,
            graph
                .store
                .list_items(items.clone())
                .await
                .expect("the items"),
        );
        assert_eq!(before.0.len(), made.len(), "{}: the fixture", graph.on);

        assert_eq!(
            operator_page(&ops, WorkOrderFilter::default()).await.len(),
            made.len(),
            "{}",
            graph.on
        );
        operator_page(
            &ops,
            WorkOrderFilter {
                states: [WorkOrderState::Offered].into_iter().collect(),
                ..Default::default()
            },
        )
        .await;
        let mut paged = WorkOrderFilter {
            limit: Some(1),
            ..Default::default()
        };
        let mut pages = 0;
        loop {
            let (_, cursor) = ops
                .operator_orders_page(paged.clone())
                .await
                .expect("a page of one");
            pages += 1;
            match cursor {
                Some(next) => paged.cursor = Some(next),
                None => break,
            }
        }
        assert_eq!(pages, made.len(), "{}: one page for each order", graph.on);

        let after = (
            graph.stored_orders().await,
            graph.ledger().await,
            graph.store.list_items(items).await.expect("the items"),
        );
        assert_eq!(
            after, before,
            "{}: the page of every order wrote something",
            graph.on
        );
    }
}

/// An operator is no member of an item's audience. An order that names an
/// item the operator's audience grant hides is no row of its page, as it
/// reads as an order that does not exist by its id; the orders it may read
/// are listed, and a hidden one is no further page.
#[tokio::test]
async fn an_operator_s_page_holds_no_order_whose_item_its_audience_hides() {
    use crate::{WorkAudience, WorkGraphAudienceGrant};

    for graph in SeverGraph::both(RowFacts::default) {
        graph
            .store
            .opt_into_named_audiences()
            .await
            .expect("enable audiences");
        let audience = WorkAudience::new("reviewers").expect("audience");
        let host = graph
            .unbound()
            .with_audience_grant(WorkGraphAudienceGrant::host().assigning([audience.clone()]));
        let alice = graph.as_principal("alice");
        let mut subjects = Vec::new();
        for n in 0..3 {
            let item = claim_for_order(&host, &principal("alice"), &format!("review {n}")).await;
            let offer = committed(
                alice
                    .offer_order(
                        offer_to(&principal("bob"), &item),
                        key(&format!("offer-{n}")),
                    )
                    .await
                    .expect("offer"),
            );
            subjects.push((offer.order_id, item));
        }
        let (hidden, item) = &subjects[1];
        host.set_audience(
            None,
            None,
            item.id.clone(),
            item.revision,
            Some(audience.clone()),
        )
        .await
        .expect("the subject's audience");

        let outside = graph
            .as_principal("ops")
            .with_audience_grant(WorkGraphAudienceGrant::outside_every_audience())
            .as_order_operator();
        assert!(outside.is_order_operator(), "{}", graph.on);
        let expected = WorkOrderRefusal::OrderNotFound {
            order_id: hidden.clone(),
        };
        assert!(
            matches!(outside.get_order(hidden).await,
                Err(WorkOrderError::Refused(reason)) if reason == expected),
            "{}: the fixture: the operator reads the hidden order as none",
            graph.on
        );
        let listed = operator_page(&outside, WorkOrderFilter::default()).await;
        assert_eq!(
            ids(&listed),
            [subjects[0].0.clone(), subjects[2].0.clone()]
                .into_iter()
                .collect(),
            "{}: the page holds the orders the operator reads by their ids, and no other",
            graph.on
        );
        let (first, cursor) = outside
            .operator_orders_page(WorkOrderFilter {
                limit: Some(2),
                ..Default::default()
            })
            .await
            .expect("a page of two");
        assert_eq!(first, listed, "{}", graph.on);
        assert!(
            cursor.is_none(),
            "{}: a hidden order is no further page",
            graph.on
        );

        // An operator inside the audience is listed all three.
        let inside = graph
            .as_principal("ops")
            .with_audience_grant(WorkGraphAudienceGrant::member_of([audience.clone()]))
            .as_order_operator();
        assert_eq!(
            operator_page(&inside, WorkOrderFilter::default())
                .await
                .len(),
            3,
            "{}",
            graph.on
        );
    }
}

/// Rows on a SQLite file about a caller that is dropped while its order step
/// waits in the store call.
#[cfg(not(target_arch = "wasm32"))]
mod cut_callers_on_a_file;

/// Rows on a SQLite file about what an order step with an item part reads
/// of the other items of its realm.
#[cfg(not(target_arch = "wasm32"))]
mod item_part_on_a_file;
