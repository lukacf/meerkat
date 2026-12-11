//! The host's part of work orders on a running gateway: the one owner of
//! the applied exchange declaration, opened at its first use; the lookup an
//! apply reads a declared member's seat through; and the answers Core asks
//! of the host about the parties of a new offer.
//!
//! The exchange is the host's own, one for all the mobs it serves. A mob's
//! load forgets every seat an apply pinned for a member of that mob
//! ([`WorkOrderExchange::mob_loaded`]), so a declared member takes no new
//! offer after a load until an apply made in that load.
//!
//! [`WorkOrderHost`] is what the doors act through. The launch makes one
//! and binds it to its mob runtime's process part, so the door of every mob
//! of the launch, the host's stdin door and a mob's console door alike,
//! reaches the same exchange.

use std::sync::{Arc, Weak};

use meerkat::{
    WorkActor, WorkCounterpartOrderRef, WorkCounterpartPartyRef, WorkExchangeAnswer,
    WorkExchangeId, WorkExchangeLocalSide, WorkExchangeUse, WorkGraphService, WorkMemberSeat,
    WorkMemberSeatFact, WorkOfferApplyFact, WorkOrderCarried, WorkOrderError, WorkOrderHoldAnswer,
    WorkOrderHostAnswer, WorkOrderHostFacts, WorkOrderId, WorkOrderParty, WorkOwnerKey,
    WorkSeatEndFact, WorkSendingSeat, WorkSendingSeatRead,
};
use meerkat_mob::{AgentIdentity, MobHandle, MobId, MobWorkOrderMemberAnswer};

use super::UnifiedRuntime;
use super::mob_entries::{MobEntries, TableRead};
use super::work_order_carrier::{CarrierState, LoadedGraph};
use crate::runtime::PersistentMetadataStore;
use crate::work_order_exchange::{
    BeginRead, CarriedRow, ExchangeApplyError, ExchangeDeclaration, ExchangeReading, ExchangeUse,
    MemberSeat, OfferAnswer, OfferingMob, RowUse, SeatLookup, SeatNow, SeatReadFailed,
    WorkOrderExchange,
};

/// The boxed `Send` future an `#[async_trait]` method returns. The host's
/// answers and its seat lookup below name it where they write such a method
/// out by hand.
type BoxedSend<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// The host's exchange, once it was opened. Shared by the launch's
/// [`WorkOrderHost`], which opens it, and the table of the mobs the host
/// loads, which tells it of a load.
#[derive(Clone, Default)]
pub(crate) struct WorkOrderExchangeSlot(Arc<tokio::sync::OnceCell<Arc<WorkOrderExchange>>>);

impl WorkOrderExchangeSlot {
    /// The exchange, opened over the host's records `store` at its first
    /// use, with the declaration the launch's options carried, if any.
    /// Whether the launch speaks for its composition is read at that
    /// opening, from the launch mob's machine through `launch_mob`, and
    /// handed to the exchange once: a candidate launch reads the applied
    /// declaration once, at this opening, and applies nothing. A read the
    /// mob refuses is read as not speaking: what was not read is never
    /// taken as speaking.
    pub(super) async fn open(
        &self,
        store: &Arc<dyn PersistentMetadataStore>,
        launch: &LaunchDeclarationSlot,
        launch_mob: &MobHandle,
    ) -> Result<Arc<WorkOrderExchange>, ExchangeApplyError> {
        self.0
            .get_or_try_init(|| {
                let speaks =
                    match crate::mob_handle_runtime::composition_authority_read_through(launch_mob)
                    {
                        Ok(authority) => authority.speaks_for_composition(),
                        Err(error) => {
                            tracing::warn!(
                                %error,
                                "the launch mob refused the read of whether its composition \
                                 speaks; the work order exchange opens as a candidate's"
                            );
                            false
                        }
                    };
                WorkOrderExchange::open(Arc::clone(store), launch.get(), speaks)
            })
            .await
            .cloned()
    }

    /// The exchange when it was opened.
    fn opened(&self) -> Option<Arc<WorkOrderExchange>> {
        self.0.get().cloned()
    }

    /// A load of the mob `mob` began: the mob set asked the host for the
    /// mob's wiring. An exchange that was never opened gave no answer a
    /// load could be behind.
    pub(crate) fn mob_load_began(&self, mob: &MobId) {
        if let Some(exchange) = self.0.get() {
            exchange.mob_load_began(mob.as_str());
        }
    }

    /// The mob `mob` was loaded. An exchange that was never opened pinned
    /// nothing and has nothing to forget.
    pub(crate) fn mob_loaded(&self, mob: &MobId) {
        if let Some(exchange) = self.0.get() {
            exchange.mob_loaded(mob.as_str());
        }
    }
}

/// The declaration the launch's options carried, set once before the
/// exchange is opened.
type LaunchDeclarationSlot = Arc<std::sync::OnceLock<ExchangeDeclaration>>;

/// The host's part of work orders, the same for every mob of the launch:
/// the exchange, the host's records it is opened over, and the seats the
/// launch's mobs hold now.
#[derive(Clone)]
pub(crate) struct WorkOrderHost {
    exchange: WorkOrderExchangeSlot,
    /// The declaration the launch's options carried, if any.
    launch: LaunchDeclarationSlot,
    store: Arc<dyn PersistentMetadataStore>,
    seats: Arc<RuntimeSeats>,
    /// What the carrier of orders between two mobs of this host keeps
    /// between its passes ([`super::work_order_carrier`]).
    pub(super) carrier: Arc<CarrierState>,
    /// What a row put around the answers the carrier acts on
    /// ([`Self::wrap_the_carried_facts_in_tests`]).
    #[cfg(test)]
    carried_facts_in_tests: Arc<std::sync::Mutex<Option<CarriedFactsInTests>>>,
}

/// What a row puts around the answers the host's carrier acts on.
#[cfg(test)]
pub(crate) type CarriedFactsInTests =
    Arc<dyn Fn(Arc<dyn WorkOrderHostFacts>) -> Arc<dyn WorkOrderHostFacts> + Send + Sync>;

/// What the host read of the seat a holding stands on.
enum Holding {
    /// The offering mob holds the offering member at the seat the sending
    /// half was written for: the member's owner key there, that seat, and
    /// where the host read it (from the loaded mob, or from the stored
    /// mob at the number of its latest begin). The answer carries it, and
    /// the hold of the commit is handed it back.
    Stands(WorkSendingSeat),
    /// A read: no such half is the acceptor's, another member sent it,
    /// the offering mob does not hold the member at that seat, or the mob
    /// set hosts no mob under the offering mob's id.
    No,
    /// What the answer stands on could not be read.
    NotKnown,
}

/// Whether a host part of work orders will be bound to a mob runtime, as
/// whoever builds the runtime states it. It is stated by the builder's
/// caller, once, before the mob is built, and is never read from what is
/// or is not bound later.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkOrderHostPart {
    /// A unified runtime is built over the mob runtime and binds its part.
    WillBeBound,
    /// The mob runtime stands alone: nothing will bind a part.
    StandsAlone,
}

/// Where a launch binds its host's part of work orders, once, and what the
/// builder's caller stated of it ([`WorkOrderHostPart`]). A part that is
/// bound is the part, whatever was stated.
#[derive(Default)]
pub(crate) struct WorkOrderHostPartSlot {
    part: std::sync::OnceLock<WorkOrderHost>,
    stated: std::sync::OnceLock<WorkOrderHostPart>,
}

impl WorkOrderHostPartSlot {
    /// The part, where a launch bound one.
    pub(crate) fn get(&self) -> Option<&WorkOrderHost> {
        self.part.get()
    }

    /// Bind the part. `true` when it was bound now; a second bind changes
    /// nothing.
    pub(crate) fn set(&self, part: WorkOrderHost) -> bool {
        self.part.set(part).is_ok()
    }

    /// The builder's caller states whether a part will be bound. Stated
    /// once: a second statement changes nothing.
    pub(crate) fn state(&self, stated: WorkOrderHostPart) {
        let _ = self.stated.set(stated);
    }

    /// What the builder's caller stated, where one stated it.
    pub(crate) fn stated(&self) -> Option<WorkOrderHostPart> {
        self.stated.get().copied()
    }

    /// Whether the mob runtime stands alone: the builder's caller stated
    /// that nothing will bind a part, and no part is bound. Where nobody
    /// stated the fact this is `false`: a runtime is taken to stand alone
    /// only on its builder's word.
    pub(crate) fn stands_alone(&self) -> bool {
        self.get().is_none() && self.stated() == Some(WorkOrderHostPart::StandsAlone)
    }
}

/// Where a launch binds its host's part of work orders, once. The mob
/// runtime's process part carries it for the doors, and the answers the
/// launch supplies to its mobs' member services read it when asked: the
/// mobs are built before the host's part exists.
pub(crate) type WorkOrderHostSlot = Arc<WorkOrderHostPartSlot>;

/// The answers a mob installs on its members' WorkGraph services, as the
/// launch supplies them ([`meerkat_mob::MobBuilder::with_work_order_host_facts`]):
/// the launch's own for that mob.
///
/// THE MOB'S OWN ANSWERS DO NOT STAND ON A META HOST AS THE MOB INSTALLS
/// THEM. The mob hands them to this supply and that value is dropped: the
/// launch's answers stand in its place. Why: one set of answers must judge
/// a member's own act and a door's act on that member alike, and the
/// launch's are the ones the doors use. They take one answer from the mob,
/// through the mob's handle: a member's seat, which is the mob's to say
/// (which members can act from a seat on this host), and its hold of a
/// member's placement across a commit, which reads that answer again.
/// Everything else is the launch's own: the end of a seat on the mob's
/// record, and two things the mob's answers cannot give: the host's
/// exchange declaration (whether an apply reached a declared member's seat
/// in this load, the generation at which a row admits a use of it), and
/// the ruling that a seat of another incarnation of a mob this launch has
/// loaded has ended, where the mob's own answer is "cannot tell".
pub(crate) fn member_order_facts_supply(
    slot: WorkOrderHostSlot,
) -> impl Fn(meerkat_mob::MobWorkOrderHostFacts) -> Arc<dyn WorkOrderHostFacts> + Send + Sync + 'static
{
    move |own| -> Arc<dyn WorkOrderHostFacts> {
        Arc::new(MemberOrderFacts {
            mob_id: own.mob_id().clone(),
            slot: Arc::clone(&slot),
        })
    }
}

/// The launch's answers for the members of one mob, resolved when asked:
/// the host's part once the launch bound it, and the mob's handle as the
/// launch has it loaded. Where the launch has no handle of the mob, what an
/// answer may state depends on what was read:
///
/// - The mob runtime stands alone: whoever built it stated that nothing
///   will bind a host part ([`WorkOrderHostPart::StandsAlone`]), and none
///   is bound. There is no host to read, now or later, and the answers are
///   final: no member has a seat, no apply reached one, the end of a seat
///   cannot be told and no exchange is declared. An input that stands on a
///   host answer is refused as not live and is not asked again. No such
///   input reaches a hold, since each stands first on its member's own
///   seat; a hold answers that it could not hold, which states nothing
///   false.
/// - Before the launch bound its part nothing can be read, and no question
///   is answered with a fact: a member's seat and an apply are "not known".
///   This is the answer where the builder's caller stated that a part will
///   be bound. Every caller that prepares a mob runtime states one or the
///   other; answers over a slot nobody stated are a fault of this crate's
///   wiring, which is logged, and they answer "not known" too.
/// - The launch's table of its mobs was not read for the mob (the table is
///   gone, it answers no request, or the entry it holds is of an actor that
///   has closed): the same, a member's seat and an apply are "not known".
/// - The mob is being loaded (a build of it began and its entry does not
///   stand yet): a member's seat is "not known" until the load ends, since
///   the mob seats its members and was not asked; an apply is "not
///   applied", since a load begins with no member of the mob marked.
/// - The table answered and holds nothing of the mob, which is not loaded:
///   no member of it has a seat and no apply reached one in a load. Those
///   are Core's answers for such a mob.
///
/// In the last four the end of a seat and an exchange were not read and are
/// "not known", and a hold runs nothing and answers "could not hold". Where an
/// answer is "not known" Core tells the caller to ask again and writes
/// nothing, and the same input is admitted once the answer can be read.
///
/// A notice that an order of an exchange moved asks the carrier for a pass
/// wherever the launch bound its part, whether the mob is loaded or not,
/// and whether a sending half's offer is carried is answered wherever the
/// launch bound its part, and "not known" before.
struct MemberOrderFacts {
    mob_id: MobId,
    slot: WorkOrderHostSlot,
}

/// What the launch can answer from for one mob's members, now.
enum AnswersNow {
    /// No host part is bound and the builder's caller stated that none
    /// will be: the mob runtime stands alone.
    StandsAlone,
    /// The launch has not bound its host part: nothing can be read.
    NotBound,
    /// The launch bound its part, and its table was not read for the mob.
    NotRead,
    /// The launch bound its part, and the mob is being loaded.
    BeingLoaded,
    /// The launch bound its part, and its table holds nothing of the mob.
    NotLoaded,
    /// The host's answers over the mob as the launch has it loaded. Boxed:
    /// they hold the mob's handle and the host's part, and the other
    /// values hold nothing.
    Loaded(Box<RuntimeOrderFacts>),
}

impl MemberOrderFacts {
    fn now(&self) -> AnswersNow {
        let Some(host) = self.slot.get() else {
            return match self.slot.stated() {
                Some(WorkOrderHostPart::StandsAlone) => AnswersNow::StandsAlone,
                Some(WorkOrderHostPart::WillBeBound) => AnswersNow::NotBound,
                // Whoever prepares a mob runtime states the fact before a
                // mob is built, so answers over a slot nobody stated were
                // wired wrongly by this crate. No fact is taken from that:
                // the answers are "not known", and the fault is logged.
                None => {
                    tracing::error!(
                        mob_id = %self.mob_id,
                        "the answers a mob's members ask about work orders were made over a \
                         host part of which nobody stated whether it will be bound; they \
                         answer not known"
                    );
                    AnswersNow::NotBound
                }
            };
        };
        match host.seats.read(&self.mob_id) {
            MobNow::Loaded(mob) => AnswersNow::Loaded(Box::new(RuntimeOrderFacts {
                mob: *mob,
                host: host.clone(),
                carried: false,
            })),
            MobNow::BeingLoaded => AnswersNow::BeingLoaded,
            MobNow::NotLoaded => AnswersNow::NotLoaded,
            MobNow::NotRead => AnswersNow::NotRead,
        }
    }
}

impl WorkOrderHostFacts for MemberOrderFacts {
    fn member_seat<'life0, 'life1, 'async_trait>(
        &'life0 self,
        key: &'life1 WorkOwnerKey,
    ) -> BoxedSend<'async_trait, WorkMemberSeatFact>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        self.member_seat_boxed(key)
    }

    fn seat_end<'life0, 'life1, 'async_trait>(
        &'life0 self,
        key: &'life1 WorkOwnerKey,
        seat: WorkMemberSeat,
    ) -> BoxedSend<'async_trait, WorkSeatEndFact>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        self.seat_end_boxed(key, seat)
    }

    fn offer_apply<'life0, 'life1, 'async_trait>(
        &'life0 self,
        key: &'life1 WorkOwnerKey,
    ) -> BoxedSend<'async_trait, WorkOfferApplyFact>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        self.offer_apply_boxed(key)
    }

    fn exchange_generation<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        exchange: &'life1 WorkExchangeId,
        usage: WorkExchangeUse<'life2>,
    ) -> BoxedSend<'async_trait, WorkExchangeAnswer>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        self.exchange_generation_boxed(exchange, usage)
    }

    fn commit_while_current(
        &self,
        answers: &[WorkOrderHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> WorkOrderHoldAnswer {
        match self.now() {
            AnswersNow::Loaded(facts) => facts.commit_while_current(answers, commit),
            // Nothing was read again, nothing is held and the commit does
            // not run. It could not hold.
            AnswersNow::NotLoaded
            | AnswersNow::BeingLoaded
            | AnswersNow::NotRead
            | AnswersNow::NotBound => WorkOrderHoldAnswer::CouldNotHold,
            // No host holds an answer for a mob runtime that stands alone.
            // No path of Core reaches this arm for one: every input of a
            // member that stands on a host's answer stands first on the
            // member's own seat, which is answered "no seat" above, and
            // that refusal asks no hold. The answer states nothing false:
            // nothing was held and no answer changed.
            AnswersNow::StandsAlone => WorkOrderHoldAnswer::CouldNotHold,
        }
    }

    /// Core's notice that a committed step moved an order an exchange
    /// carries: the host's carrier is asked for a pass, where the launch
    /// bound its part. The mob need not be loaded for that, and nothing
    /// is waited for.
    fn exchange_order_moved(&self, _exchange: &WorkExchangeId) {
        if let Some(host) = self.slot.get() {
            host.carry_soon();
        }
    }

    /// Whether the offer of the sending half `order` is carried, as the
    /// last pass of the host's carrier saw it, where the launch bound its
    /// part: the mob need not be loaded for that. Before the launch bound
    /// its part nothing was read, which is "not known". Core's default for
    /// this question is "not known" too, so answers that stand around other
    /// answers and do not hand it on say nothing: this type hands it on.
    fn sending_half_carried<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        exchange: &'life1 WorkExchangeId,
        _generation: u64,
        order: &'life2 WorkOrderId,
    ) -> BoxedSend<'async_trait, WorkOrderCarried>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        self.sending_half_carried_boxed(exchange, _generation, order)
    }
}

/// The bodies of [`MemberOrderFacts`]'s work order host methods.
///
/// The impl above carries no `#[async_trait]`: each of its async methods is
/// the attribute's expansion written out, and hands its body on to the
/// method of the same name here. A body is boxed in a method without
/// lifetime bounds, so the proof that its future is `Send` is made once for
/// the crate; under the bounds of the trait's method the compiler makes it
/// again for every method. A method added to that impl as an `async fn`
/// does not compile: write it in the same two parts.
impl MemberOrderFacts {
    fn member_seat_boxed<'a>(&'a self, key: &'a WorkOwnerKey) -> BoxedSend<'a, WorkMemberSeatFact> {
        Box::pin(async move {
            match self.now() {
                AnswersNow::Loaded(facts) => facts.member_seat(key).await,
                // The launch read its table of loaded mobs: a mob that is not
                // loaded seats nobody.
                AnswersNow::NotLoaded => WorkMemberSeatFact::NoSeat,
                // A mob that is being loaded seats its members, and it was not
                // asked: never "no seat".
                AnswersNow::BeingLoaded => WorkMemberSeatFact::NotKnown,
                // Nothing was read: never "no seat".
                AnswersNow::NotRead | AnswersNow::NotBound => WorkMemberSeatFact::NotKnown,
                // No host stands behind a mob runtime that stands alone: no
                // member of it has a seat a work order can stand on.
                AnswersNow::StandsAlone => WorkMemberSeatFact::NoSeat,
            }
        })
    }

    fn seat_end_boxed<'a>(
        &'a self,
        key: &'a WorkOwnerKey,
        seat: WorkMemberSeat,
    ) -> BoxedSend<'a, WorkSeatEndFact> {
        Box::pin(async move {
            match self.now() {
                AnswersNow::Loaded(facts) => facts.seat_end(key, seat).await,
                // No record of the mob was read, which is "not known" and
                // never "cannot tell".
                AnswersNow::NotLoaded
                | AnswersNow::BeingLoaded
                | AnswersNow::NotRead
                | AnswersNow::NotBound => WorkSeatEndFact::NotKnown,
                // A mob runtime that stands alone has no host that keeps a
                // record of a seat's end: it cannot tell, and that is final.
                AnswersNow::StandsAlone => WorkSeatEndFact::CannotTell,
            }
        })
    }

    fn offer_apply_boxed<'a>(&'a self, key: &'a WorkOwnerKey) -> BoxedSend<'a, WorkOfferApplyFact> {
        Box::pin(async move {
            match self.now() {
                AnswersNow::Loaded(facts) => facts.offer_apply(key).await,
                // The launch read its table of loaded mobs: no apply reached a
                // seat in a load of a mob that is not loaded.
                AnswersNow::NotLoaded => WorkOfferApplyFact::NotApplied,
                // A load begins with no member of the mob marked, and a mark
                // comes only from an apply made once the mob is loaded.
                AnswersNow::BeingLoaded => WorkOfferApplyFact::NotApplied,
                // Nothing was read: never "not applied".
                AnswersNow::NotRead | AnswersNow::NotBound => WorkOfferApplyFact::NotKnown,
                // No host, so no declaration and no apply.
                AnswersNow::StandsAlone => WorkOfferApplyFact::NotApplied,
            }
        })
    }

    fn exchange_generation_boxed<'a>(
        &'a self,
        exchange: &'a WorkExchangeId,
        usage: WorkExchangeUse<'a>,
    ) -> BoxedSend<'a, WorkExchangeAnswer> {
        Box::pin(async move {
            match self.now() {
                AnswersNow::Loaded(facts) => facts.exchange_generation(exchange, usage).await,
                // Nothing was read of the exchange for a mob the launch has no
                // handle of.
                AnswersNow::NotLoaded
                | AnswersNow::BeingLoaded
                | AnswersNow::NotRead
                | AnswersNow::NotBound => WorkExchangeAnswer::NotKnown,
                // No host, so no exchange is declared.
                AnswersNow::StandsAlone => WorkExchangeAnswer::NotDeclared,
            }
        })
    }

    fn sending_half_carried_boxed<'a>(
        &'a self,
        exchange: &'a WorkExchangeId,
        _generation: u64,
        order: &'a WorkOrderId,
    ) -> BoxedSend<'a, WorkOrderCarried> {
        Box::pin(async move {
            match self.slot.get() {
                Some(host) => host.offer_as_last_passed(exchange.as_str(), order.as_str()),
                None => WorkOrderCarried::NotKnown,
            }
        })
    }
}

impl WorkOrderHost {
    /// The host's part for a launch whose default mob is `default_mob`,
    /// with the WorkGraph `launch_graph` where the launch has one, and
    /// whose other mobs are the entries of `other_mobs`. The table is held
    /// weakly: the runtime owns it, and a table that is gone has no mob
    /// loaded. Whether the launch speaks for its composition is not handed
    /// in: the exchange's opening reads it from `default_mob`'s machine.
    pub(super) fn of_launch(
        exchange: WorkOrderExchangeSlot,
        store: Arc<dyn PersistentMetadataStore>,
        default_mob: &MobHandle,
        launch_graph: Option<WorkGraphService>,
        other_mobs: &Arc<MobEntries>,
    ) -> Self {
        Self {
            exchange,
            launch: Arc::default(),
            store,
            seats: Arc::new(RuntimeSeats {
                launch_mob: default_mob.observer(),
                launch_graph,
                hosted: Arc::downgrade(other_mobs),
            }),
            carrier: Arc::default(),
            #[cfg(test)]
            carried_facts_in_tests: Arc::default(),
        }
    }

    /// The host's work order exchange, opened over the host's records at
    /// its first use.
    ///
    /// # Errors
    /// The exchange could not be opened.
    pub(crate) async fn exchange(&self) -> Result<Arc<WorkOrderExchange>, ExchangeApplyError> {
        let first = self.exchange.opened().is_none();
        let exchange = self
            .exchange
            .open(&self.store, &self.launch, &self.seats.launch_mob)
            .await?;
        // The exchange was opened by this call: the carrier of work
        // orders between two mobs is asked for a pass, which says what
        // the orders of the rows in force show as not carried. The pass
        // finds the exchange open and asks for no other.
        if first {
            self.carry_soon();
        }
        Ok(exchange)
    }

    /// Take the declaration the launch's options carry and open the
    /// exchange with it, now: a newer declaration than the applied one is
    /// applied before the launch serves anything. It names the pairs of
    /// this run and marks no member: a declared member takes no new offer
    /// until the operator's apply in that load of its mob. `Ok(false)`,
    /// with nothing taken, when the exchange was opened before this was
    /// called: the launch then goes on with what was applied.
    ///
    /// # Errors
    /// The declaration holds a row of another gateway, which this release
    /// does not serve: the launch is refused whole. Or the exchange could
    /// not be opened, or the launch's declaration could not be recorded:
    /// the launch must not go on as if it were in force.
    pub(crate) async fn declare_at_launch(
        &self,
        declaration: ExchangeDeclaration,
    ) -> Result<bool, ExchangeApplyError> {
        if self.exchange.opened().is_some() || self.launch.set(declaration).is_err() {
            return Ok(false);
        }
        self.exchange().await.map(|_| true)
    }

    /// The id of the launch's default mob: the mob a door of this launch
    /// serves to every caller it lets in.
    pub(crate) fn launch_mob_id(&self) -> &MobId {
        self.seats.launch_mob.mob_id()
    }

    /// The lookup an apply, and the host's read, reads the seat of a
    /// declared member through. It loads no mob.
    pub(crate) fn seats(&self) -> Arc<dyn SeatLookup> {
        Arc::clone(&self.seats) as Arc<dyn SeatLookup>
    }

    /// The host's answers about the parties of a new work order offer in
    /// the mob `mob`, on the mob's roster and the host's exchange
    /// declaration. Core holds them across the offer's commit.
    pub(crate) fn facts_of(&self, mob: MobHandle) -> Arc<dyn WorkOrderHostFacts> {
        Arc::new(RuntimeOrderFacts {
            mob,
            host: self.clone(),
            carried: false,
        })
    }

    /// The host's answers for the acts its own carrier makes in the mob
    /// `mob` as the other side of a row ([`super::work_order_carrier`]):
    /// the receiving half it offers there, the decision it brings back
    /// there, and its sever there of a half whose holder's seat ended.
    /// They differ from [`Self::facts_of`] in one answer: which use
    /// of a row they admit. No request reaches them.
    pub(super) fn carried_facts_of(&self, mob: MobHandle) -> Arc<dyn WorkOrderHostFacts> {
        let facts = RuntimeOrderFacts {
            mob,
            host: self.clone(),
            carried: true,
        };
        #[cfg(test)]
        {
            let wrap = self
                .carried_facts_in_tests
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            if let Some(wrap) = wrap {
                return wrap(Arc::new(facts));
            }
        }
        Arc::new(facts)
    }

    /// Put `wrap` around the answers the host's carrier acts on from now
    /// on, or take it away. For rows of what the carrier does where an
    /// answer changes between Core's questions and its commit.
    #[cfg(test)]
    pub(crate) fn wrap_the_carried_facts_in_tests(&self, wrap: Option<CarriedFactsInTests>) {
        *self
            .carried_facts_in_tests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = wrap;
    }

    /// This part with a table of the launch's other mobs that is gone:
    /// every other member is this part's own. For rows of what the
    /// launch's answers say of a mob once the table they read is gone.
    #[cfg(test)]
    pub(crate) fn whose_table_is_gone_in_tests(&self) -> Self {
        let mut part = self.clone();
        part.seats = Arc::new(RuntimeSeats {
            launch_mob: self.seats.launch_mob.clone(),
            launch_graph: self.seats.launch_graph.clone(),
            hosted: Weak::new(),
        });
        part
    }

    /// The mob `mob` with its WorkGraph, where the launch has it loaded
    /// and it has one. It loads no mob.
    pub(super) fn loaded_graph(&self, mob: &MobId) -> Option<LoadedGraph> {
        self.seats.graph(mob)
    }

    /// Whether the launch has the mob `mob` loaded, with or without a
    /// WorkGraph. It loads no mob.
    pub(super) fn is_loaded(&self, mob: &MobId) -> bool {
        self.seats.loaded(mob).is_some()
    }

    /// The WorkGraph of the mob `mob` for a read of its orders, loaded or
    /// not: the launch's one store, in the mob's realm. It loads no mob and
    /// does not say that a mob stands under the id. `None` where the launch
    /// has no WorkGraph.
    pub(super) fn graph_for_a_read(&self, mob: &MobId) -> Option<WorkGraphService> {
        self.seats.graph_for_a_read(mob)
    }

    /// Whether this host KNOWS that it destroyed the mob `mob` and that no
    /// mob stands under the id since. Said on the host's own record of the
    /// destroy only; a mob that is merely not loaded, and a read that could
    /// not be made, are not gone. It loads no mob.
    pub(super) async fn mob_is_gone(&self, mob: &MobId) -> bool {
        self.seats.gone(mob).await
    }

    /// Whether the exchange is open and has a row in force between two
    /// mobs of this host. It opens nothing and waits for nothing but the
    /// exchange's read side.
    pub(super) fn carries_rows(&self) -> bool {
        self.exchange
            .opened()
            .is_some_and(|exchange| !exchange.carried_rows().is_empty())
    }
}

/// The seats the host's mobs hold now, read without loading a mob.
struct RuntimeSeats {
    /// The launch's default mob.
    launch_mob: MobHandle,
    /// The launch mob's WorkGraph, where the launch has one.
    launch_graph: Option<WorkGraphService>,
    /// The launch's table of its other mobs' entries, held weakly.
    hosted: Weak<MobEntries>,
}

/// What the launch holds of one mob now ([`RuntimeSeats::read`]).
enum MobNow {
    /// The launch has the mob loaded: its handle. Boxed: the other values
    /// hold nothing.
    Loaded(Box<MobHandle>),
    /// A build of the mob began and its entry does not stand yet.
    BeingLoaded,
    /// The launch's table answered and holds nothing of the mob.
    NotLoaded,
    /// The launch's table was not read for the mob: the table is gone, it
    /// answers no request, or the entry it holds is of an actor that has
    /// closed.
    NotRead,
}

impl RuntimeSeats {
    /// The handle of the mob `mob` where the launch has it loaded: its
    /// default mob, or one of the others its table of entries holds now.
    fn loaded(&self, mob: &MobId) -> Option<MobHandle> {
        if self.launch_mob.mob_id() == mob {
            return Some(self.launch_mob.clone());
        }
        self.hosted
            .upgrade()
            .and_then(|entries| entries.loaded(mob))
            .map(|entry| entry.mob_runtime.handle())
    }

    /// What the launch holds of the mob `mob` now: [`Self::loaded`], with
    /// the cases in which that read answers nothing told apart. The
    /// launch's default mob is loaded. For another mob the launch's table
    /// is read ([`MobEntries::read_of`]); a table that is gone was not
    /// read.
    fn read(&self, mob: &MobId) -> MobNow {
        if self.launch_mob.mob_id() == mob {
            return MobNow::Loaded(Box::new(self.launch_mob.clone()));
        }
        let Some(entries) = self.hosted.upgrade() else {
            return MobNow::NotRead;
        };
        match entries.read_of(mob) {
            TableRead::Loaded(entry) => MobNow::Loaded(Box::new(entry.mob_runtime.handle())),
            TableRead::BeingLoaded => MobNow::BeingLoaded,
            TableRead::NotLoaded => MobNow::NotLoaded,
            TableRead::NotRead => MobNow::NotRead,
        }
    }

    /// The WorkGraph of the mob `mob` for a read, loaded or not: the
    /// launch's own for its default mob, and the launch's one store
    /// rescoped to the mob's realm for another. No mob is loaded for it,
    /// and it does not say that a mob stands under the id. `None` where
    /// the launch has no WorkGraph.
    fn graph_for_a_read(&self, mob: &MobId) -> Option<WorkGraphService> {
        let launch = self.launch_graph.as_ref()?;
        if self.launch_mob.mob_id() == mob {
            return Some(launch.clone());
        }
        meerkat_mob::mob_scoped_workgraph_service(launch, mob)
            .ok()
            .flatten()
    }

    /// The seat the stored mob `mob`, which is not loaded, holds its
    /// member `member` at ([`MobEntries::stored_member_seat`]). The outer
    /// `None` is "not known".
    async fn stored_seat(&self, mob: &MobId, member: &str) -> Option<Option<WorkMemberSeat>> {
        self.hosted
            .upgrade()?
            .stored_member_seat(mob, &AgentIdentity::from(member))
            .await
    }

    /// Whether the launch's mob set hosts no mob under `mob`
    /// ([`MobEntries::hosts_no_mob_under`]): never the launch mob, and for
    /// any other id only on the set's own records. A read that could not
    /// be made, and a table that is gone, do not say so.
    async fn not_hosted(&self, mob: &MobId) -> bool {
        if self.launch_mob.mob_id() == mob {
            return false;
        }
        match self.hosted.upgrade() {
            Some(entries) => entries.hosts_no_mob_under(mob).await,
            None => false,
        }
    }

    /// The mob `mob` with its WorkGraph, where the launch has it loaded
    /// and it has one.
    fn graph(&self, mob: &MobId) -> Option<LoadedGraph> {
        if self.launch_mob.mob_id() == mob {
            return Some(LoadedGraph {
                mob: self.launch_mob.clone(),
                service: self.launch_graph.clone()?,
            });
        }
        let entry = self.hosted.upgrade()?.loaded(mob)?;
        Some(LoadedGraph {
            mob: entry.mob_runtime.handle(),
            service: entry.workgraph_service.clone()?,
        })
    }

    /// Whether the host knows that it destroyed the mob `mob` and hosts
    /// none under the id since: never the launch mob, and for any other id
    /// only on the launch's mob set's own record of the destroy. A mob
    /// that is not loaded, a shutdown under way, a table that is gone and
    /// a read that could not be made say nothing.
    async fn gone(&self, mob: &MobId) -> bool {
        if self.launch_mob.mob_id() == mob {
            return false;
        }
        match self.hosted.upgrade() {
            Some(entries) => entries.destroyed_here(mob).await,
            None => false,
        }
    }
}

impl SeatLookup for RuntimeSeats {
    fn seat_now<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        mob: &'life1 str,
        member: &'life2 str,
    ) -> BoxedSend<'async_trait, SeatNow>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        self.seat_now_boxed(mob, member)
    }

    fn seats_of<'life0, 'life1, 'async_trait>(
        &'life0 self,
        mob: &'life1 str,
    ) -> BoxedSend<'async_trait, Result<Vec<(String, MemberSeat)>, SeatReadFailed>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        self.seats_of_boxed(mob)
    }

    fn while_begins_held(&self, mobs: &[String], under: &mut dyn FnMut(&[BeginRead])) {
        // The guards below borrow from the set, so the set outlives them
        // in this frame; they are dropped when `under` has returned.
        let set = self.set();
        let ids: Vec<MobId> = mobs.iter().map(|mob| MobId::from(mob.as_str())).collect();
        let mut held = Vec::with_capacity(ids.len());
        let mut reads = Vec::with_capacity(ids.len());
        for id in &ids {
            // A launch with no mob set, or whose table is gone, hosts no
            // mob but its own default mob, and nothing loads that mob again
            // in the run: it has one number for the run, and no record
            // holds a number for any other mob.
            let Some(set) = set.as_deref() else {
                reads.push(if self.launch_mob.mob_id() == id {
                    BeginRead::Held(LAUNCH_MOB_BEGIN_WITHOUT_A_SET)
                } else {
                    BeginRead::NoRecord
                });
                continue;
            };
            // The launch's default mob is read like every other mob: the
            // set files its record with a number from the moment the host
            // declared it.
            match set.try_guard_mob_begin(id) {
                meerkat_mob_mcp::MobBeginRead::Guarded(guard) => {
                    reads.push(BeginRead::Held(guard.number()));
                    held.push(guard);
                }
                meerkat_mob_mcp::MobBeginRead::NoRecord => reads.push(BeginRead::NoRecord),
                // The set is busy, or it answered what this host does not
                // know: nothing was read and nothing is held.
                _ => reads.push(BeginRead::SetBusy),
            }
        }
        under(&reads);
        drop(held);
    }
}

/// The bodies of [`RuntimeSeats`]'s seat lookup methods.
///
/// The impl above carries no `#[async_trait]`: each of its async methods is
/// the attribute's expansion written out, and hands its body on to the
/// method of the same name here. A body is boxed in a method without
/// lifetime bounds, so the proof that its future is `Send` is made once for
/// the crate; under the bounds of the trait's method the compiler makes it
/// again for every method. A method added to that impl as an `async fn`
/// does not compile: write it in the same two parts.
impl RuntimeSeats {
    fn seat_now_boxed<'a>(&'a self, mob: &'a str, member: &'a str) -> BoxedSend<'a, SeatNow> {
        Box::pin(async move {
            let Some(handle) = self.loaded(&MobId::from(mob)) else {
                return SeatNow::MobNotLoaded;
            };
            // `member` is the text a row of the declaration holds for the
            // member, as its host wrote it: a member's name, or a member
            // id. The mob seats a member under a member id, so the text is
            // read as an offer's acceptor is: a name by the name rule, a
            // member id as written. A row that names a member by its name
            // is then a row of the member seated under that name, and an
            // apply reaches its seat.
            let member = crate::member_comms_id::work_order_acceptor_member_id(member);
            let member = member.as_ref();
            // The same read as for each member under a row of every member:
            // a member the mob still holds and seats as active no more (its
            // retirement is under way) has no live seat.
            let Some(seat) = active_seat(&handle, &AgentIdentity::from(member)).await else {
                return SeatNow::NoLiveSeat;
            };
            // A member private to a person is no party of an exchange, as it
            // is no target of WorkGraph work: the same read of the mob's
            // roster says so. Where the mob could not answer for the member,
            // that read was not made: the answer is "not known", never "no
            // live seat".
            match crate::workgraph_admission::member_private_to_a_person(&handle, member).await {
                Ok(false) => SeatNow::Seated(seat),
                Ok(true) => SeatNow::PrivateToAPerson,
                Err(_) => SeatNow::NotKnown,
            }
        })
    }

    fn seats_of_boxed<'a>(
        &'a self,
        mob: &'a str,
    ) -> BoxedSend<'a, Result<Vec<(String, MemberSeat)>, SeatReadFailed>> {
        Box::pin(async move {
            let mob_id = MobId::from(mob);
            let Some(handle) = self.loaded(&mob_id) else {
                return Ok(Vec::new());
            };
            // The roster names the mob's members. Which of them holds an
            // active seat is the mob's own answer for work orders, read from
            // the state its machine publishes: a member whose retirement is
            // under way has none, nor has one whose runtime is not live or
            // that this host cannot bind, and a temporary helper the mob seats
            // has one like any other member. The seat marked is the one that
            // answer gives, which is the seat the member acts from.
            let members: Vec<AgentIdentity> = handle
                .roster()
                .await
                .list()
                .map(|entry| entry.agent_identity.clone())
                .collect();
            let mut seated = Vec::with_capacity(members.len());
            for member in members {
                let Some(seat) = active_seat(&handle, &member).await else {
                    continue;
                };
                // A member private to a person is not among them. Where the
                // mob could not answer for a member it seats, the read of its
                // members was not made ([`SeatLookup::seat_now`]): it fails
                // with that member and names none of them.
                let private = crate::workgraph_admission::member_private_to_a_person(
                    &handle,
                    member.as_str(),
                )
                .await;
                match private {
                    Ok(false) => seated.push((member.as_str().to_string(), seat)),
                    Ok(true) => {}
                    Err(_) => {
                        return Err(SeatReadFailed {
                            member: member.as_str().to_string(),
                        });
                    }
                }
            }
            Ok(seated)
        })
    }
}

/// The number this host answers for the latest begin of the launch's
/// default mob where the launch has no mob set to ask: one value for the
/// whole run. Such a launch runs its default mob alone; the mob begins
/// once, before the launch's part of work orders exists, and nothing loads
/// it again in the run, so every reading of it in one run is equal. Where
/// the launch has a mob set, the set is asked for the launch mob as for
/// every other mob.
///
/// The value is below every number a mob set gives: a set's numbers begin
/// at one. The launch's seats look for the set anew at each read, and the
/// set appears once the launch's table of entries is bound and is gone
/// with it, so one apply can read this value at its seats and a set's
/// number at its pin, or the reverse. The two are then compared and are
/// never equal: such an apply can only fail to pin, never pin a seat of
/// another load.
const LAUNCH_MOB_BEGIN_WITHOUT_A_SET: u64 = 0;

impl RuntimeSeats {
    /// The launch's mob set, where the launch has one and its table of
    /// entries still stands.
    fn set(&self) -> Option<Arc<meerkat_mob_mcp::MobMcpState>> {
        self.hosted.upgrade().and_then(|entries| entries.set())
    }

    /// The number of the latest begin of the mob `mob` now, read and not
    /// held ([`SeatLookup::while_begins_held`]).
    fn begin_now(&self, mob: &MobId) -> BeginRead {
        let mut read = BeginRead::SetBusy;
        self.while_begins_held(&[mob.as_str().to_string()], &mut |reads| {
            if let Some(first) = reads.first() {
                read = *first;
            }
        });
        read
    }
}

impl UnifiedRuntime {
    /// The host's part of work orders: the exchange and the answers the
    /// order doors of this launch's mobs act through.
    pub(crate) fn work_order_host(&self) -> &WorkOrderHost {
        &self.work_order_host
    }

    /// Take the work order exchange declaration the launch's options carry
    /// ([`WorkOrderHost::declare_at_launch`]). A launch calls it once,
    /// before it serves a request.
    ///
    /// # Errors
    /// The exchange could not be opened, or the declaration could not be
    /// recorded.
    pub(crate) async fn declare_work_order_exchange(
        &self,
        declaration: ExchangeDeclaration,
    ) -> Result<bool, ExchangeApplyError> {
        self.work_order_host.declare_at_launch(declaration).await
    }

    /// Whether `document` is a work order exchange declaration a launch can
    /// carry: a TOML document with a `[work_order_exchange]` section, the
    /// document `rpc_gateway` takes as
    /// `runtime_options.work_order_exchange_toml` and `meta_gateway` as its
    /// init parameter `work_order_exchange_toml`. A gateway asks before it
    /// builds anything, so a document that is no declaration refuses the
    /// launch whole, and so does a declaration that holds a row whose
    /// other mob is another gateway's: this release serves no such row,
    /// and a launch never goes on with what was applied before in its
    /// place.
    ///
    /// # Errors
    /// Why the document is no declaration (`is invalid: ...`), or that it
    /// holds a row of another gateway (`is refused: route_not_served: ...`,
    /// with the pair's id).
    pub fn check_work_order_exchange_toml(document: &str) -> Result<(), String> {
        Self::work_order_exchange_of_a_launch(document).map(|_| ())
    }

    /// The declaration a launch can carry, read from `document`: the one
    /// place a gateway's option is judged before anything is built.
    /// `meta_gateway` asks through [`Self::check_work_order_exchange_toml`]
    /// and `rpc_gateway` here, so both refuse at the same point in the
    /// same words.
    ///
    /// # Errors
    /// As [`Self::check_work_order_exchange_toml`].
    pub(crate) fn work_order_exchange_of_a_launch(
        document: &str,
    ) -> Result<ExchangeDeclaration, String> {
        let declaration = ExchangeDeclaration::from_toml(document)
            .map_err(|error| format!("is invalid: {error}"))?;
        match declaration.route_not_served() {
            Some(refusal) => Err(format!("is refused: {refusal}")),
            None => Ok(declaration),
        }
    }

    /// Take the work order exchange declaration this launch carries, as
    /// the document a host writes ([`Self::check_work_order_exchange_toml`]):
    /// a newer one than the applied declaration is recorded now. It names
    /// the pairs of this run and marks no member. A gateway calls it once,
    /// after it built the runtime and before it serves a request.
    ///
    /// # Errors
    /// The document is no declaration, the declaration holds a row of
    /// another gateway (`could not be applied: route_not_served: ...`, with
    /// the pair's id), or it could not be recorded: the launch must not go
    /// on as if it were in force.
    pub async fn declare_work_order_exchange_toml(&self, document: &str) -> Result<(), String> {
        let declaration = ExchangeDeclaration::from_toml(document)
            .map_err(|error| format!("is invalid: {error}"))?;
        self.declare_work_order_exchange(declaration)
            .await
            .map(|_| ())
            .map_err(|error| format!("could not be applied: {error}"))
    }

    /// The host's answers about the parties of a new work order offer in
    /// the mob `mob` ([`WorkOrderHost::facts_of`]).
    pub(crate) fn work_order_host_facts(&self, mob: MobHandle) -> Arc<dyn WorkOrderHostFacts> {
        self.work_order_host.facts_of(mob)
    }
}

/// The seat the mob `mob` seats its member `member` in as active now, for
/// work orders: the mob's own typed answer, read from the state its
/// machine publishes. It is the one read an apply makes, for a member a
/// row names and for each member under a row of every member, and the
/// seat it gives is the seat the member acts from. `None` for a name the
/// mob holds no member under, and for a member the mob still holds and
/// gives no seat: one whose retirement is under way, one whose runtime
/// binding does not stand at its recorded generation, and one this host
/// cannot bind. A member whose restore failed keeps its seat by the mob's
/// rule, so it has one here.
async fn active_seat(mob: &MobHandle, member: &AgentIdentity) -> Option<MemberSeat> {
    let key = meerkat_mob::lower_agent_identity_owner_key(mob.mob_id(), member).ok()?;
    let seat = mob.work_order_host_facts().member_seat(&key).await.seat()?;
    Some(MemberSeat {
        mob_incarnation: seat.mob_incarnation,
        member_generation: seat.member_generation,
    })
}

/// The exchange owner's answer in Core's form.
fn apply_fact(answer: OfferAnswer) -> WorkOfferApplyFact {
    match answer {
        OfferAnswer::NotDeclared => WorkOfferApplyFact::NotDeclared,
        OfferAnswer::AppliedInThisLoad(seat) => WorkOfferApplyFact::AppliedInThisLoad(
            WorkMemberSeat::new(seat.mob_incarnation, seat.member_generation),
        ),
        OfferAnswer::NotApplied => WorkOfferApplyFact::NotApplied,
        OfferAnswer::NotKnown => WorkOfferApplyFact::NotKnown,
    }
}

/// The member of the mob `mob` that the owner key `key` names, by the name
/// the mob holds it under. A key of another mob, and a key that is no
/// member's, names none.
pub(crate) fn member_named_by(key: &WorkOwnerKey, mob: &str) -> Option<String> {
    if key.kind != meerkat::WorkOwnerKind::Agent {
        return None;
    }
    let (of_mob, member) = key.id.strip_prefix("mob/")?.split_once("/agent/")?;
    (of_mob == mob && !member.is_empty() && !member.contains('/')).then(|| member.to_string())
}

/// The name the party `key` goes under on the other side of the row `row`:
/// the member's name in its mob, for a member of the row's offering mob
/// that the row admits, and nothing for every other party (a member of
/// another mob, a member the row does not admit, a principal). The host's
/// carrier names the offering member to the other side by it, and the door
/// of a caller who follows the pair names a party of the offering mob by
/// it: one function, so a follower is never told more of who acts than
/// the other side is.
pub(crate) fn named_to_the_other_side(key: &WorkOwnerKey, row: &CarriedRow) -> Option<String> {
    member_named_by(key, row.offerer_mob.as_str()).filter(|name| row.offerers.admits(name))
}

/// The host's answers for one mob's order service.
struct RuntimeOrderFacts {
    mob: MobHandle,
    host: WorkOrderHost,
    /// Whether these are the answers for the acts of the host's own
    /// carrier, made as the other side of a row
    /// ([`WorkOrderHost::carried_facts_of`]).
    carried: bool,
}

/// Who uses an exchange, resolved from Core's question: nobody of this
/// graph yet, or a member of this mob with the seat the order pins for it.
enum Asker {
    Nobody,
    Member { name: String, seat: MemberSeat },
}

impl RuntimeOrderFacts {
    /// The member of this mob the owner key `key` names. A key of another
    /// mob, and a key that is no member's, names none.
    fn member_of(&self, key: &WorkOwnerKey) -> Option<String> {
        member_named_by(key, self.mob.mob_id().as_str())
    }

    /// The asker of an exchange question. A local party that is no member
    /// of this mob (another mob's key, a principal) resolves to nothing:
    /// a row names members, so it admits no such party.
    fn asker(&self, local: Option<&WorkOrderParty>) -> Option<Asker> {
        let Some(party) = local else {
            return Some(Asker::Nobody);
        };
        let name = self.member_of(party.owner_key()?)?;
        let seat = party.seat()?;
        Some(Asker::Member {
            name,
            seat: MemberSeat {
                mob_incarnation: seat.mob_incarnation,
                member_generation: seat.member_generation,
            },
        })
    }

    /// The generation at which the row `pair` admits the use `asker` makes
    /// of it with the other side's party `counterpart`, as `check` reads
    /// the declaration (now, or under a held read).
    ///
    /// Each use is admitted for ONE side of the order, the side Core's
    /// question names for the party of this graph (`side`), and for one
    /// asker. A member's own act is an offer from the offering mob, on the
    /// offerer's side (admitted only from the seat the operator's apply
    /// marked in this load), or an act on the half it received in the
    /// accepting mob, on the acceptor's side. The carrier's acts are the
    /// receiving half's offer, on the acceptor's side, which names no
    /// party of this graph yet; the other side's decision brought back to
    /// the half a member sent, on the offerer's side; and the other side's
    /// sever of a half a member of this mob holds, on the acceptor's side,
    /// where that member's seat ended. Nothing else is a
    /// use: a member that may offer is not thereby let accept, nor the
    /// reverse; no local party outside the carrier; no carried act for a
    /// member's own; and no side this host does not know. `check` answers
    /// in its own type (a generation, or the three answers of one
    /// reading), and a question that is no use at all gets that type's
    /// "no".
    fn generation_as<R: Default>(
        &self,
        pair: &str,
        asker: &Asker,
        side: WorkExchangeLocalSide,
        counterpart: &str,
        check: impl Fn(&str, &str, ExchangeUse<'_>) -> R,
    ) -> R {
        let mob = self.mob.mob_id().as_str();
        match (asker, self.carried, side) {
            (Asker::Member { name, seat }, false, WorkExchangeLocalSide::Offerer) => check(
                mob,
                pair,
                ExchangeUse::Offers {
                    member: name,
                    seat: *seat,
                    acceptor: counterpart,
                },
            ),
            (Asker::Member { name, .. }, false, WorkExchangeLocalSide::Acceptor) => check(
                mob,
                pair,
                ExchangeUse::Holds {
                    member: name,
                    offerer: counterpart,
                },
            ),
            // The carrier's own act on a half a member sent: the other
            // side's decision, brought back.
            (Asker::Member { name, .. }, true, WorkExchangeLocalSide::Offerer) => check(
                mob,
                pair,
                ExchangeUse::CarriedBack {
                    member: name,
                    acceptor: counterpart,
                },
            ),
            // The carrier's own act on a half a member of this mob
            // holds: the other side's sever of it. The row must name that
            // member as its acceptor and the other side's party as one
            // that may offer, which is what a holding is. It is the use
            // the acceptance of that half asked about its offerer, so the
            // answer is read, and read again under the hold of the
            // commit, at the generation that party was bound at. No seat
            // of the offering mob is asked: the sever stands on the
            // holder's seat having ended, which is this mob's answer.
            (Asker::Member { name, .. }, true, WorkExchangeLocalSide::Acceptor) => check(
                mob,
                pair,
                ExchangeUse::Holds {
                    member: name,
                    offerer: counterpart,
                },
            ),
            (Asker::Nobody, true, WorkExchangeLocalSide::Acceptor) => check(
                mob,
                pair,
                ExchangeUse::CarriedIn {
                    offerer: counterpart,
                },
            ),
            _ => R::default(),
        }
    }

    /// The member's name where the question is a member's own about a
    /// half it received.
    fn holding_member<'a>(&self, asker: &'a Asker, side: WorkExchangeLocalSide) -> Option<&'a str> {
        match asker {
            Asker::Member { name, .. }
                if !self.carried && side == WorkExchangeLocalSide::Acceptor =>
            {
                Some(name.as_str())
            }
            _ => None,
        }
    }

    /// Whether the seat the sending half `theirs` was written for still
    /// stands. It loads no mob, the offering mob included.
    ///
    /// The half is read in the offering mob's graph, as its acceptor on
    /// this side reads it (the member `acceptor`, under the row `exchange`
    /// at `generation`): the launch's WorkGraph store is one, so this read
    /// needs no loaded mob. It must be a half the offering member
    /// `offerer` sent. The seat it pins stands where the offering mob
    /// holds that member at it now: read from the mob's published state
    /// where the mob is loaded, and from what the mob stored where it is
    /// not (its incarnation and the member's latest live binding; nothing
    /// places a member again without loading its mob).
    ///
    /// What could not be read is "not known", never "no": the store did
    /// not answer, or the stored mob cannot be read (its store is set
    /// aside or cannot be opened, holds no creation record or another
    /// mob, a load of it is in flight, its unload is not answered yet).
    /// Not every one of these ends by itself: a store that is set aside
    /// or damaged reads again only once it is repaired. A mob the mob set
    /// does not host at all (the host destroyed it, or no store of it is
    /// known) is not among them: that is read, and the answer is "no".
    async fn holding(
        &self,
        owner: &WorkOrderExchange,
        exchange: &WorkExchangeId,
        generation: u64,
        acceptor: &str,
        offerer: &str,
        theirs: &WorkCounterpartOrderRef,
    ) -> Holding {
        // The row's offering mob, by the one answer every use is given. A
        // "none" that was not read (the lifecycle did not answer, or an
        // apply of this run is owed) is "not known", never "no"; so is an
        // answer this host does not know.
        let offering = match owner.offering_mob(exchange.as_str(), generation, offerer) {
            OfferingMob::Named(offering) => offering,
            OfferingMob::No => return Holding::No,
            _ => return Holding::NotKnown,
        };
        let offering_id = MobId::from(offering.as_str());
        let (Ok(id), Ok(party)) = (
            WorkOrderId::new(theirs.as_str()),
            WorkCounterpartPartyRef::new(acceptor),
        ) else {
            return Holding::No;
        };
        let Some(graph) = self.host.seats.graph_for_a_read(&offering_id) else {
            return Holding::NotKnown;
        };
        let sent = match graph
            .bound_to(WorkActor::counterpart(exchange.clone(), generation, party))
            .get_order(&id)
            .await
        {
            Ok(sent) => sent,
            // The store answered: no such half is this acceptor's.
            Err(WorkOrderError::Refused(_)) => return Holding::No,
            Err(_) => return Holding::NotKnown,
        };
        let (Some(key), Some(seat)) = (sent.offerer.owner_key().cloned(), sent.offerer.seat())
        else {
            return Holding::No;
        };
        if member_named_by(&key, offering.as_str()).as_deref() != Some(offerer) {
            return Holding::No;
        }
        // The number of the offering mob's latest begin is read, and not
        // held, before the mob is looked for: a begin between the two is
        // then seen by the hold as a number that moved.
        let begin = self.host.seats.begin_now(&offering_id);
        if let Some(mob) = self.host.seats.loaded(&offering_id) {
            return match mob.work_order_host_facts().member_seat(&key).await {
                WorkMemberSeatFact::Seated(now) if now == seat => {
                    Holding::Stands(WorkSendingSeat::new(key, seat, WorkSendingSeatRead::Loaded))
                }
                // The mob read its state: the member sits in another seat,
                // or in none. The seat the half was sent from does not
                // stand.
                WorkMemberSeatFact::Seated(_) | WorkMemberSeatFact::NoSeat => Holding::No,
                // "Not known", and any answer this host does not know, is
                // no reading: it is not "no". Ask again.
                _ => Holding::NotKnown,
            };
        }
        match self.host.seats.stored_seat(&offering_id, offerer).await {
            Some(Some(stored)) if stored == seat => match begin {
                BeginRead::Held(number) => Holding::Stands(WorkSendingSeat::new(
                    key,
                    seat,
                    WorkSendingSeatRead::stored(number),
                )),
                // The stored seat was read and the number of the mob's
                // latest begin was not (the mob set was busy, or held no
                // record with a number for the mob at that moment): an
                // answer without the number could not be held later. That
                // is no reading of the seat: ask again.
                BeginRead::SetBusy | BeginRead::NoRecord => Holding::NotKnown,
            },
            Some(_) => Holding::No,
            // Nothing of a stored mob was read. Where the mob set's own
            // records say that it hosts no mob under the id (the host
            // destroyed it, or none is known), no seat stands there: that
            // is a reading, and asking again would not change it.
            None => {
                if self.host.seats.not_hosted(&offering_id).await {
                    Holding::No
                } else {
                    Holding::NotKnown
                }
            }
        }
    }

    /// Read again every answer that is this host's own (a member's apply
    /// and a pair in force, under the exchange's read side `reading`; that
    /// a seat of another incarnation of the mob has ended), and hand every
    /// member placement to the mob's own hold in ONE call
    /// ([`meerkat_mob::MobWorkOrderHostFacts::commit_while_member_answers`]),
    /// which reads each again from what the answer was made from (the
    /// mob's published state, the roster, its record of an end) and runs
    /// `commit` once inside its guards. "Held" where the commit ran. With
    /// nothing run: "not current" as soon as one answer is read again and
    /// is no longer what Core was given, and "could not hold" as soon as
    /// one could not be read again or held (a row an apply marked at the
    /// answer's generation, an offering mob unloaded or loading since the
    /// answer, a roster that is being changed, a seat of another
    /// incarnation that was answered "ended" over a handle whose mob was
    /// closed or destroyed since the answer).
    /// The answers are read in their order and the first that
    /// does not hold decides, so "could not hold" says nothing of the
    /// answers after it: the caller asks again and they are read then.
    ///
    /// A member's apply that is read again as "not known" (an apply that
    /// names a new acceptor in this mob is inside its record's write, an
    /// apply of this run is still owed and no apply pinned the member, or
    /// the member is pinned under a table this run did not declare) is one
    /// that could not be read again: "could not hold", whatever Core was
    /// given.
    fn hold(
        &self,
        reading: Option<&ExchangeReading<'_>>,
        answers: &[WorkOrderHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> WorkOrderHoldAnswer {
        let mob = self.mob.mob_id().as_str();
        // The launch's mob set, and the numbers of mobs' latest begins this
        // hold compared and holds still: each is kept until the hold
        // returns, so across the commit. They borrow from the set, which is
        // declared first and so outlives them. This function is synchronous
        // and waits for nothing while it holds them.
        let set = self.host.seats.set();
        let mut begins_held = Vec::new();
        let mut placements = Vec::with_capacity(answers.len());
        // The offering member's placement a holding stands on, in the
        // offering mob: at most one per input.
        let mut offering_seat: Option<(MobHandle, WorkOwnerKey, WorkMemberSeat)> = None;
        for answer in answers {
            match answer {
                WorkOrderHostAnswer::Seat {
                    key,
                    seat: Some(seat),
                    ..
                } => {
                    if self.member_of(key).is_none() {
                        return WorkOrderHoldAnswer::NotCurrent;
                    }
                    placements.push(MobWorkOrderMemberAnswer::seat(key, Some(*seat)));
                }
                WorkOrderHostAnswer::Member {
                    key,
                    seat: Some(seat),
                    apply,
                    ..
                } => {
                    let (Some(member), Some(reading)) = (self.member_of(key), reading) else {
                        return WorkOrderHoldAnswer::NotCurrent;
                    };
                    // The apply is this host's own answer, from its record
                    // of the operator's applies; the seat is the mob's.
                    let now = reading.offer_answer(mob, &member);
                    // The exchange does not know (an apply that names a new
                    // acceptor in this mob is inside its record's write,
                    // or an apply of this run is still owed): the host has
                    // not decided, and read no change of the answer. It
                    // could not hold it.
                    if now == OfferAnswer::NotKnown {
                        return WorkOrderHoldAnswer::CouldNotHold;
                    }
                    if apply_fact(now) != *apply {
                        return WorkOrderHoldAnswer::NotCurrent;
                    }
                    placements.push(MobWorkOrderMemberAnswer::seat(key, Some(*seat)));
                }
                WorkOrderHostAnswer::Exchange {
                    exchange,
                    generation: Some(generation),
                    local,
                    local_side,
                    counterpart,
                    sending,
                    ..
                } => {
                    // The same question again, for the same asker on the
                    // same side, under the exchange's read side.
                    let (Some(reading), Some(asker)) = (reading, self.asker(local.as_ref())) else {
                        return WorkOrderHoldAnswer::NotCurrent;
                    };
                    let now = self.generation_as(
                        exchange.as_str(),
                        &asker,
                        *local_side,
                        counterpart.as_str(),
                        |mob, pair, usage| reading.use_of(mob, pair, usage),
                    );
                    match now {
                        RowUse::Admitted(now) if now == *generation => {}
                        // An apply marked the row the answer was given at
                        // and has not swapped: the host has not decided,
                        // and read no change of the answer. It could not
                        // hold it.
                        RowUse::Undecided(now) if now == *generation => {
                            return WorkOrderHoldAnswer::CouldNotHold;
                        }
                        // The exchange's lifecycle did not answer, or it
                        // admits the use no more while an apply of this run
                        // is owed: the host read nothing of the row that
                        // stands, so no change of the answer either. It
                        // could not hold it.
                        RowUse::NotAnswered => return WorkOrderHoldAnswer::CouldNotHold,
                        // The row admits the use no more, or stands at
                        // another generation than the answer's, marked or
                        // not: a change.
                        _ => return WorkOrderHoldAnswer::NotCurrent,
                    }
                    // A holding stands on the seat its sending half was
                    // written for: that placement is the OFFERING mob's
                    // answer, and its hold is taken with this mob's. The
                    // seat is the one this host answered with the
                    // generation, handed back with the answer; the
                    // offering mob is the one the row read again names.
                    if self.holding_member(&asker, *local_side).is_some() {
                        if offering_seat.is_some() {
                            return WorkOrderHoldAnswer::NotCurrent;
                        }
                        // A holding this host answered carries the seat it
                        // read. One that carries none is no answer of this
                        // host: there is nothing to hold, so nothing is
                        // committed on it.
                        let Some(pinned) = sending.as_ref() else {
                            return WorkOrderHoldAnswer::NotCurrent;
                        };
                        // The offering mob the row read again names. A
                        // "none" that was not read (an apply of this run
                        // is owed, or the lifecycle did not answer) is no
                        // change of the answer: the host could not hold
                        // it. So is an answer this host does not know.
                        let offering = match reading.offering_mob(
                            exchange.as_str(),
                            *generation,
                            counterpart.as_str(),
                        ) {
                            OfferingMob::Named(offering) => offering,
                            OfferingMob::No => return WorkOrderHoldAnswer::NotCurrent,
                            _ => return WorkOrderHoldAnswer::CouldNotHold,
                        };
                        match self.host.seats.loaded(&MobId::from(offering.as_str())) {
                            Some(mob) => {
                                offering_seat = Some((mob, pinned.key.clone(), pinned.seat));
                            }
                            // The offering mob is not loaded: there is
                            // nothing of it to hold, and nothing places a
                            // member again without loading its mob. So the
                            // answer holds while nothing of the mob began
                            // since the answer read the stored mob. The
                            // number of the mob's latest begin is the mob
                            // set's: it is read here, compared with the
                            // number the answer carries, and held still
                            // until this hold returns, so no begin of the
                            // mob falls between the comparison and the
                            // commit. Where the answer read the loaded mob
                            // and the mob is not loaded now, where the
                            // number moved since the answer read what the
                            // mob stored, or where the set was busy and
                            // the number was not read, the host read no
                            // change of the seat and has nothing to hold
                            // it by: it could not hold. Where the set
                            // holds no record with a number for the mob,
                            // the stored mob the answer read stands no
                            // more: the answer is not current.
                            None => {
                                let Some(set) = set.as_deref() else {
                                    return WorkOrderHoldAnswer::CouldNotHold;
                                };
                                match set.try_guard_mob_begin(&MobId::from(offering.as_str())) {
                                    meerkat_mob_mcp::MobBeginRead::Guarded(guard) => {
                                        if pinned.read.stored_at() != Some(guard.number()) {
                                            return WorkOrderHoldAnswer::CouldNotHold;
                                        }
                                        begins_held.push(guard);
                                    }
                                    meerkat_mob_mcp::MobBeginRead::NoRecord => {
                                        return WorkOrderHoldAnswer::NotCurrent;
                                    }
                                    // The set is busy, or it answered what
                                    // this host does not know.
                                    _ => return WorkOrderHoldAnswer::CouldNotHold,
                                }
                            }
                        }
                    }
                }
                WorkOrderHostAnswer::SeatEnded { key, seat, .. } => {
                    if self.member_of(key).is_none() {
                        return WorkOrderHoldAnswer::NotCurrent;
                    }
                    if seat.mob_incarnation == self.mob.incarnation() {
                        placements.push(MobWorkOrderMemberAnswer::seat_ended(key, *seat));
                    } else if !self.mob_runs() {
                        // A seat of another incarnation has ended only
                        // while this mob is the one that runs. The
                        // handle's mob was closed or destroyed since the
                        // answer: nothing was read of the mob that stands
                        // under the id now, and the seat may be one of
                        // that mob. The host read no change of the answer
                        // and could not hold it.
                        return WorkOrderHoldAnswer::CouldNotHold;
                    }
                    // While this mob runs, a seat of another incarnation
                    // cannot stand again: nothing more is held for it.
                }
                // A member that is offered or accepts work with no seat, an
                // exchange with no generation, and an answer of a kind this
                // host does not know: nothing to hold, so nothing is
                // committed on it.
                _ => return WorkOrderHoldAnswer::NotCurrent,
            }
        }
        // The mob's hold answers for itself: held, not current, or could
        // not hold (its roster was being changed, so it read nothing).
        let this_mob = |commit: &mut dyn FnMut()| -> WorkOrderHoldAnswer {
            if placements.is_empty() {
                commit();
                WorkOrderHoldAnswer::Held
            } else {
                self.mob
                    .work_order_host_facts()
                    .commit_while_member_answers(&placements, commit)
            }
        };
        let Some((offering, key, seat)) = offering_seat else {
            return this_mob(commit);
        };
        // Two mobs' holds, one inside the other, always in the order of
        // their ids: two commits that each stand on both mobs then take
        // them the same way round.
        let offering_mob = |commit: &mut dyn FnMut()| -> WorkOrderHoldAnswer {
            offering
                .work_order_host_facts()
                .commit_while_member_answers(
                    &[MobWorkOrderMemberAnswer::seat(&key, Some(seat))],
                    commit,
                )
        };
        // The outer hold runs the inner one as its commit. Where the outer
        // one held, the answer is the inner hold's own; where it ran
        // nothing, it answers for itself, and the inner hold was not asked.
        let mut inner = None;
        let outer = if offering.mob_id().as_str() < self.mob.mob_id().as_str() {
            offering_mob(&mut || inner = Some(this_mob(&mut *commit)))
        } else {
            this_mob(&mut || inner = Some(offering_mob(&mut *commit)))
        };
        match (outer, inner) {
            (WorkOrderHoldAnswer::Held, Some(inner)) => inner,
            // A hold that says it held and ran nothing committed nothing.
            (WorkOrderHoldAnswer::Held, None) => WorkOrderHoldAnswer::NotCurrent,
            (outer, _) => outer,
        }
    }

    /// Whether the mob these answers are for is still the one its handle
    /// runs: its admission is open. A mob that was closed, shut down or
    /// destroyed after a request took its handle says nothing of what
    /// stands under its id now.
    fn mob_runs(&self) -> bool {
        self.mob.admission_closed().borrow().is_none()
    }

    /// Whether the member `member` of this mob may be a party of a work
    /// order now: the mob's roster does not hold it private to a person,
    /// by the one read of that fact
    /// ([`crate::workgraph_admission::member_private_to_a_person`]).
    /// `None` where the mob could not answer for the member: nothing was
    /// read, which is neither "may" nor "may not". It is read where Core
    /// asks about the member; the hold of a commit reads the member's seat
    /// again, and not this.
    async fn may_be_a_party(&self, member: &str) -> Option<bool> {
        crate::workgraph_admission::member_private_to_a_person(&self.mob, member)
            .await
            .ok()
            .map(|private_to_a_person| !private_to_a_person)
    }

    /// What this host knows of the end of `seat` of the member `member` of
    /// the mob these answers are for, which is loaded here. "Ended" is said
    /// on positive knowledge only: the seat is of another incarnation of
    /// this mob while this mob is the one that runs (the seat's mob was
    /// destroyed and this one made after it), or the mob knows
    /// that generation was held and has since ended
    /// ([`MobHandle::member_generation_ended`]: the machine binds the member
    /// at a later generation, or has its retirement on record). It stands
    /// where the mob holds the member at that generation. What the mob's
    /// record does not say is one this host cannot tell of: a name the mob
    /// never placed, a generation it never placed the member in. What
    /// could not be read at this moment is "not known", never "cannot
    /// tell": a roster that is being changed, and a handle whose mob was
    /// closed or destroyed since the request took it.
    fn seat_end_now(&self, member: &str, seat: WorkMemberSeat) -> WorkSeatEndFact {
        if seat.mob_incarnation != self.mob.incarnation() {
            // An incarnation is an id with no order: "another one" means
            // "an earlier one" only while this handle's mob is the one
            // that runs. A handle whose mob was closed or destroyed since
            // the request took it read nothing of the mob that stands
            // under the id now: the seat may be of the mob made after it.
            return if self.mob_runs() {
                WorkSeatEndFact::Ended
            } else {
                WorkSeatEndFact::NotKnown
            };
        }
        match self.mob.member_generation_ended(
            &AgentIdentity::from(member),
            meerkat_mob::ids::Generation::new(seat.member_generation),
        ) {
            meerkat_mob::MemberGenerationEnd::Ended => WorkSeatEndFact::Ended,
            meerkat_mob::MemberGenerationEnd::Stands => WorkSeatEndFact::Stands,
            meerkat_mob::MemberGenerationEnd::CannotTell => WorkSeatEndFact::CannotTell,
            // The roster is being changed at this moment: nothing was
            // read. Ask again.
            meerkat_mob::MemberGenerationEnd::RosterChanging => WorkSeatEndFact::NotKnown,
            // An answer of a kind this host does not know is no reading of
            // the seat's end: neither "ended" nor "stands", and not "cannot
            // tell" either, which says that the record was read. Ask again.
            _ => WorkSeatEndFact::NotKnown,
        }
    }
}

impl WorkOrderHostFacts for RuntimeOrderFacts {
    /// Which members of the mob can act, or be offered work, from a seat on
    /// this host is the mob's to say: this answer is the mob's own
    /// ([`MobHandle::work_order_host_facts`]), read from its machine's
    /// published state. So a member whose retirement is under way, a member
    /// whose runtime is not live, and whatever else the mob comes to say
    /// has no seat here (a member this host cannot bind) are answered as
    /// the mob answers them, for a door's act and a member's own alike.
    /// The seat's hold is the mob's own as well
    /// ([`Self::commit_while_current`]).
    ///
    /// One answer is this host's own: a member private to a person is no
    /// party of a work order, as it is no target of other WorkGraph work,
    /// so the host answers no seat for it, though its mob seats it. Core
    /// then answers an offer to it, and an act of it, as for a name no
    /// member holds. The roster is read for every name alike: the reads
    /// this answer makes for a member private to a person are the reads it
    /// makes for a name no member holds.
    ///
    /// The answer reads the mob's roster, so it waits behind a change of
    /// that mob's roster that is in progress and is given once that change
    /// is made.
    ///
    /// Where the mob could not answer for the member, that read was not
    /// made: the answer is "not known", for every name alike and whatever
    /// seat the mob answered, and never "no seat". Core then answers the
    /// input `authority_not_known` and writes nothing, so the same input
    /// can be made again.
    fn member_seat<'life0, 'life1, 'async_trait>(
        &'life0 self,
        key: &'life1 WorkOwnerKey,
    ) -> BoxedSend<'async_trait, WorkMemberSeatFact>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        self.member_seat_boxed(key)
    }

    fn seat_end<'life0, 'life1, 'async_trait>(
        &'life0 self,
        key: &'life1 WorkOwnerKey,
        seat: WorkMemberSeat,
    ) -> BoxedSend<'async_trait, WorkSeatEndFact>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        self.seat_end_boxed(key, seat)
    }

    /// How a member of this mob stands under the host's exchange
    /// declaration for a new offer: the operator's apply in this load of
    /// the mob, and no apply for a member private to a person.
    ///
    /// For a member of this mob the answer reads the mob's roster, as
    /// [`Self::member_seat`] does, so it waits behind a change of that
    /// mob's roster that is in progress and is given once that change is
    /// made.
    ///
    /// Where the exchange could not be opened, or the mob could not answer
    /// for the member, that read was not made: the answer is "not known",
    /// for every name alike and whatever an apply marked, and never "not
    /// applied". Core then answers the offer `authority_not_known` and
    /// writes nothing, so the same offer can be made again.
    ///
    /// The same while an apply that names a new acceptor in this mob is
    /// inside its record's write: the host has not decided, and the answer
    /// is "not known" for every name of this mob alike, a member private
    /// to a person and a name no member holds included. After a write
    /// whose outcome is not known, a member that apply newly named is "not
    /// known" until the record is read again.
    ///
    /// And the same while an apply of this run is still owed (the end of
    /// its record's write is not known, or its pin could not be made): a
    /// member a row names that no apply pinned is "not known", in whatever
    /// mob, and a member an earlier apply pinned is "not known" only where
    /// the record read back holds a table this run did not declare;
    /// otherwise it stays applied at its seat. The carrier's next pass
    /// makes the owed apply; where none is owed, a table this run did not
    /// declare stands so until an operator applies.
    /// Where the stored declaration could not be read, the answer is "not
    /// applied": that state stands until an operator acts.
    fn offer_apply<'life0, 'life1, 'async_trait>(
        &'life0 self,
        key: &'life1 WorkOwnerKey,
    ) -> BoxedSend<'async_trait, WorkOfferApplyFact>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        self.offer_apply_boxed(key)
    }

    /// The generation at which the row `exchange` names admits THIS use of
    /// it: by the party of this mob the question names, with the other
    /// side's party it names. `None`, which Core answers with its one
    /// refusal and writes nothing for, in every other case: no such row in
    /// force between two mobs this gateway hosts, a mob that is not that
    /// side of the row, a member or a reference the row does not name, a
    /// local party that is no member of this mob, and, for a member's own
    /// offer, a seat the operator's apply did not mark in this load.
    ///
    /// Who asks is read from Core's question alone: the party as the order
    /// pins it, with the owner key and the seat the runtime bound. A
    /// member is matched to the row by the name its mob holds it under; no
    /// name a request or a model gave is read. The same question is asked
    /// again, for the same asker, under the hold of the commit
    /// ([`Self::commit_while_current`]).
    fn exchange_generation<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        exchange: &'life1 WorkExchangeId,
        usage: WorkExchangeUse<'life2>,
    ) -> BoxedSend<'async_trait, WorkExchangeAnswer>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        self.exchange_generation_boxed(exchange, usage)
    }

    /// Core's store calls this inside its write boundary, with every answer
    /// an order input stands on: an offer's (the offerer's seat, the
    /// acceptor's seat and apply, an exchange's generation), an accept's
    /// and a closure's (the acting party's own seat; the apply is held at
    /// the offer only), and those of the end of an order whose holder is
    /// gone (that this host knows the seat the order pinned was held and
    /// has ended). Every answer is read again under the guard that every
    /// change of it takes, and `commit` runs only where each is still the
    /// one Core was given.
    ///
    /// WHO HOLDS WHAT. This host's own answers are the apply and the pair
    /// in force: they are read again under the exchange owner's read side,
    /// taken once for all the answers (every change of how a member stands
    /// under the declaration takes the write side and waits). A member's
    /// placement is the MOB's answer, so its hold is the mob's own, called
    /// once with every placement of the input: it reads each again from
    /// the mob's published state and holds the roster, so a member placed
    /// again since, a retirement that started, a runtime that is no longer
    /// live and a roster that is being changed at this moment commit
    /// nothing. This host calls the roster's guard nowhere itself.
    ///
    /// THE LOCK ORDER, the only one: Core's store has its write boundary
    /// open when it calls; then the exchange owner's read side; then the
    /// mob's own hold (which states its own order); then `commit`. Nothing
    /// takes them in another order: the exchange owner never calls the
    /// WorkGraph store or the mob under its write side, the mob's hold
    /// only tries the roster and never waits for it, and `commit` takes
    /// neither guard. A refusal records nothing, so the same key is
    /// admitted afterwards.
    ///
    /// TWO MOBS. A member's accept of work received from another mob also
    /// stands on the offering member's placement, which is the OFFERING
    /// mob's answer: that mob's hold is taken together with this mob's,
    /// one inside the other, always in the order of the two mobs' ids, so
    /// two commits that each stand on both mobs take them the same way
    /// round.
    fn commit_while_current(
        &self,
        answers: &[WorkOrderHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> WorkOrderHoldAnswer {
        // An answer about a member's seat alone (the offerer's, the
        // holder's at a closure, a seat that ended) needs the roster only.
        // Every other answer is read again under the exchange owner's read
        // side.
        let stands_on_the_exchange = answers.iter().any(|answer| {
            !matches!(
                answer,
                WorkOrderHostAnswer::Seat { .. } | WorkOrderHostAnswer::SeatEnded { .. }
            )
        });
        if !stands_on_the_exchange {
            return self.hold(None, answers, commit);
        }
        // The awaited answer opened the exchange. `offer_apply` reads the
        // stored declaration before it answers, and a host with none
        // stored answers "not declared" from a table that was read.
        // `exchange_generation` opens the exchange before it reads a row:
        // an answer that names a generation was read from the opened
        // exchange, and where the open fails the answer is "not known",
        // on which nothing is committed. So an exchange that is not open
        // here is one whose open failed, or one no answer of this input
        // opened (a key that is no member's of this mob is answered "not
        // applied", and such an asker "not declared", before it is
        // opened), and the answer then was one that admits nothing.
        let Some(exchange) = self.host.exchange.opened() else {
            return WorkOrderHoldAnswer::NotCurrent;
        };
        exchange.while_reading(|reading| self.hold(Some(reading), answers, commit))
    }

    /// Core's notice that a committed step moved an order an exchange
    /// carries, made after the commit and outside both the store's write
    /// and this host's hold: a half was sent, decided, closed, or ended
    /// with nobody's input (an offer's time ran out). The host's carrier
    /// is asked for a pass, off this call: nothing is read, written or
    /// waited for here, and the pass makes every write through Core's
    /// service with the host's answers, as any other pass.
    ///
    /// It is a prompt and not the record. A notice that is lost (the
    /// process ended between the commit and the call) is made up for by
    /// the pass the next notice or the operator's next apply starts: a
    /// pass reads the orders and keeps nothing else.
    fn exchange_order_moved(&self, _exchange: &WorkExchangeId) {
        self.host.carry_soon();
    }

    /// Whether the offer of the sending half `order` under `exchange` is
    /// carried to the other side, for the offering member's own read of
    /// its order: what the last pass of the host's carrier saw. "Not yet"
    /// for an offer that pass left not carried; "carried" only for an
    /// offer that pass read with its receiving half; and "not known" for
    /// every other: an order offered since that pass, a run before its
    /// first pass, and a pair this host carries no row of. What the pass
    /// kept is read and nothing else: nothing is held, written or asked
    /// for, and no mob is loaded.
    ///
    /// `generation` is not read: what the carrier keeps is by pair and
    /// order, and an order's id names one sending half under the pair,
    /// whatever generation its row is carried at.
    ///
    /// Core's default for this question is "not known". A type that stands
    /// around these answers has to hand the question on, or every read
    /// through it says "not known" and nothing fails.
    fn sending_half_carried<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        exchange: &'life1 WorkExchangeId,
        _generation: u64,
        order: &'life2 WorkOrderId,
    ) -> BoxedSend<'async_trait, WorkOrderCarried>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        self.sending_half_carried_boxed(exchange, _generation, order)
    }
}

/// The bodies of [`RuntimeOrderFacts`]'s work order host methods.
///
/// The impl above carries no `#[async_trait]`: each of its async methods is
/// the attribute's expansion written out, and hands its body on to the
/// method of the same name here. A body is boxed in a method without
/// lifetime bounds, so the proof that its future is `Send` is made once for
/// the crate; under the bounds of the trait's method the compiler makes it
/// again for every method. A method added to that impl as an `async fn`
/// does not compile: write it in the same two parts.
impl RuntimeOrderFacts {
    fn member_seat_boxed<'a>(&'a self, key: &'a WorkOwnerKey) -> BoxedSend<'a, WorkMemberSeatFact> {
        Box::pin(async move {
            let Some(member) = self.member_of(key) else {
                return WorkMemberSeatFact::NoSeat;
            };
            let seat = self.mob.work_order_host_facts().member_seat(key).await;
            match self.may_be_a_party(&member).await {
                Some(true) => seat,
                Some(false) => WorkMemberSeatFact::NoSeat,
                None => WorkMemberSeatFact::NotKnown,
            }
        })
    }

    fn seat_end_boxed<'a>(
        &'a self,
        key: &'a WorkOwnerKey,
        seat: WorkMemberSeat,
    ) -> BoxedSend<'a, WorkSeatEndFact> {
        Box::pin(async move {
            // A key that names no member of the mob these answers are for: a
            // principal's key, which holds no seat, or a member key of another
            // mob, of which this object read nothing. Core asks this of the
            // seated party of an order in this mob's graph, and a party is
            // seated there only on this host's `member_seat`, which answers
            // for the members of this mob only. So this arm answers a caller
            // that names such a key itself, and "cannot tell" ends nothing.
            match self.member_of(key) {
                Some(member) => self.seat_end_now(&member, seat),
                None => WorkSeatEndFact::CannotTell,
            }
        })
    }

    fn offer_apply_boxed<'a>(&'a self, key: &'a WorkOwnerKey) -> BoxedSend<'a, WorkOfferApplyFact> {
        Box::pin(async move {
            // A key that names no member of this mob is no member a declaration
            // can name here: nothing is read for it.
            let Some(member) = self.member_of(key) else {
                return WorkOfferApplyFact::NotApplied;
            };
            // An exchange that cannot be opened was not read.
            let Ok(exchange) = self.host.exchange().await else {
                return WorkOfferApplyFact::NotKnown;
            };
            // The operator's apply in this load of the mob, and nothing else:
            // a declaration the launch carried marks no member.
            let answer = exchange.offer_answer(self.mob.mob_id().as_str(), &member);
            // The roster is read for every name alike, whatever an apply
            // marked: the reads this answer makes for a member private to a
            // person are the reads it makes for a name no member holds.
            match self.may_be_a_party(&member).await {
                // The mob could not answer for the member: nothing was read.
                None => WorkOfferApplyFact::NotKnown,
                // No apply stands for a member private to a person, whatever
                // seat of it an apply marked: the answer is the one for a
                // declared name no member holds.
                Some(false) if matches!(answer, OfferAnswer::AppliedInThisLoad(_)) => {
                    WorkOfferApplyFact::NotApplied
                }
                Some(_) => apply_fact(answer),
            }
        })
    }

    fn exchange_generation_boxed<'a>(
        &'a self,
        exchange: &'a WorkExchangeId,
        usage: WorkExchangeUse<'a>,
    ) -> BoxedSend<'a, WorkExchangeAnswer> {
        Box::pin(async move {
            let Some(asker) = self.asker(usage.local) else {
                return WorkExchangeAnswer::NotDeclared;
            };
            // An exchange that cannot be opened was not read.
            let Ok(owner) = self.host.exchange().await else {
                return WorkExchangeAnswer::NotKnown;
            };
            // One reading of the exchange answers the use: no apply's mark and
            // no swap lies between the question whether the row admits it and
            // the question whether an apply is changing the row. A row an
            // apply marked and has not swapped is one the host has not
            // decided, which is "not known"; every other case is a reading:
            // the use is not declared.
            let used = owner.while_reading(|reading| {
                self.generation_as(
                    exchange.as_str(),
                    &asker,
                    usage.local_side,
                    usage.counterpart.as_str(),
                    |mob, pair, usage| reading.use_of(mob, pair, usage),
                )
            });
            let generation = match used {
                RowUse::Admitted(generation) => generation,
                RowUse::Undecided(_) => return WorkExchangeAnswer::NotKnown,
                // The exchange's lifecycle did not answer, or it did not admit
                // the use while an apply of this run is owed (the table the
                // use was judged by is about to be declared or replaced):
                // nothing was read that stands, which is "not known" and never
                // "not declared". Core tells the caller to ask again.
                RowUse::NotAnswered => return WorkExchangeAnswer::NotKnown,
                RowUse::No => return WorkExchangeAnswer::NotDeclared,
            };
            // A member's act on a half it received stands on the seat that
            // half's sending half was written for: the offering mob must hold
            // the offering member at that seat now, loaded or not. Work a
            // member offered before it was placed again or retired cannot be
            // accepted, whatever seat holds its name now; and a question that
            // names no order of the other side admits nothing. What could not
            // be read is answered "not known", which decides nothing and
            // writes nothing: the same input is admitted once the host can
            // read it (see `holding` for the cases, and which of them do not
            // end by themselves).
            if let Some(member) = self.holding_member(&asker, usage.local_side) {
                let Some(theirs) = usage.counterpart_order else {
                    return WorkExchangeAnswer::NotDeclared;
                };
                // The seat the sending half was written for is answered with
                // the generation: Core hands it back to the hold of this input,
                // so the host keeps nothing between the two.
                return match self
                    .holding(
                        &owner,
                        exchange,
                        generation,
                        member,
                        usage.counterpart.as_str(),
                        theirs,
                    )
                    .await
                {
                    Holding::Stands(seat) => WorkExchangeAnswer::DeclaredFrom(generation, seat),
                    Holding::No => WorkExchangeAnswer::NotDeclared,
                    Holding::NotKnown => WorkExchangeAnswer::NotKnown,
                };
            }
            WorkExchangeAnswer::Declared(generation)
        })
    }

    fn sending_half_carried_boxed<'a>(
        &'a self,
        exchange: &'a WorkExchangeId,
        _generation: u64,
        order: &'a WorkOrderId,
    ) -> BoxedSend<'a, WorkOrderCarried> {
        Box::pin(async move {
            self.host
                .offer_as_last_passed(exchange.as_str(), order.as_str())
        })
    }
}
