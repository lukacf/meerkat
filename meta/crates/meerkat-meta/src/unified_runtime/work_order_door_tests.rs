//! Rows of the work order doors on a running host: the exchange's apply
//! and read (`meta/workgraph/exchanges/*`), and an offer through
//! `meta/workgraph/orders/*` to a member of the host's mob.
//!
//! The fixture is the launch of the WorkGraph rows over a WorkGraph store
//! in memory, which is the store Core's order storage serves first.
//!
//! WHAT AN ACCEPT OF WORK FROM ANOTHER MOB IS TOLD WHERE THE OFFERING MOB
//! CANNOT BE READ. "Not known, ask again" has a row for these states of
//! the offering mob: its stored file cannot be opened
//! (`an_accept_the_host_cannot_read_the_offering_mob_for_is_told_to_ask_again`),
//! its store is set aside after a load that failed
//! (`an_accept_while_the_offering_mobs_store_is_set_aside_is_told_to_ask_again`),
//! its stored file holds another mob
//! (`an_accept_while_the_offering_mobs_file_holds_another_mob_is_told_to_ask_again`),
//! and the mob set runs it while the host's entry for it does not stand
//! (`an_accept_while_the_offering_mobs_entry_is_being_made_is_told_to_ask_again`).
//! The refusal has a row for a mob the host destroyed and for a mob the
//! host does not host (`work_from_a_mob_the_host_destroyed_...`,
//! `work_from_a_mob_the_host_does_not_host_...`).
//!
//! NOT ROWED, each also answered "not known" by the code:
//! - a stored mob whose store holds no creation record: no fixture here
//!   writes a mob's store without one;
//! - the mob set's own load of the mob in flight, before the set runs it,
//!   and an idle unload that is admitted and not answered: nothing a row
//!   of this crate can reach holds the mob set in either;
//! - a mob the set holds before activation (a restored child whose owner
//!   is not resolved): no fixture here restores one;
//! - a store that opens and whose member history cannot be read: no
//!   fixture damages that alone;
//! - a WorkGraph store that does not answer the read of the sending half:
//!   it needs a store double for order reads; and a launch with no
//!   WorkGraph for that read, which a member's accept cannot meet (such a
//!   launch has no order tools);
//! - a read of the mob set that fails, and a table of the host's mobs
//!   that is gone (a shutdown under way);
//! - a launch that has not bound its part of work orders, and an exchange
//!   that cannot be opened.

#![allow(clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::sync::Arc;

use meerkat::{
    ClaimWorkItemRequest, MemoryWorkGraphStore, OfferWorkOrderRequest, WorkActor, WorkExchangeId,
    WorkGraphService, WorkItemId, WorkMemberSeat, WorkMemberSeatFact, WorkOfferApplyFact,
    WorkOrderDesignation, WorkOrderError, WorkOrderHostAnswer, WorkOrderHostFacts, WorkOwner,
    WorkOwnerKey,
};
use meerkat_mob::MobId;
use serde_json::{Value, json};

use super::UnifiedRuntime;
use super::mob_entries::lazy_start_tests::StoredHost;
use super::mob_entries_tests::{second_mob, set_of, shut_down};
use super::mob_workgraph_tests::{ItemWriter, definition, launch_over, naming, seated, stdio};
use crate::work_order_exchange::{
    ApplyHeldInItsWrite, ExchangeApplyError, ExchangeDeclaration, WorkOrderExchange,
};

const APPLY: &str = "meta/workgraph/exchanges/apply";
const GET: &str = "meta/workgraph/exchanges/get";
const OFFER: &str = "meta/workgraph/orders/offer";
const PENDING: &str = "meta/workgraph/orders/pending";
const WITHDRAW: &str = "meta/workgraph/orders/withdraw";
const ACCEPT: &str = "meta/workgraph/orders/accept";
const DECLINE: &str = "meta/workgraph/orders/decline";
const ORDER: &str = "meta/workgraph/orders/get";
const LIST: &str = "meta/workgraph/orders/list";
const SEVER: &str = "meta/workgraph/orders/sever";

/// A host of one mob whose WorkGraph is kept in memory, with its mob's id.
async fn host(temp: &tempfile::TempDir) -> (UnifiedRuntime, MobId) {
    let definition = definition("orders");
    let workgraph = crate::workgraph_wiring::scoped_workgraph_service(
        Arc::new(MemoryWorkGraphStore::new()),
        definition.id.as_str(),
    );
    let host = launch_over(temp, definition, Arc::new(ItemWriter), workgraph).await;
    let mob_id = host.mob_handle().mob_id().clone();
    (host, mob_id)
}

/// A declaration at `revision` whose rows each name one member of `mob` as
/// the acceptor of a pair of its own.
fn declaration(revision: u64, mob: &str, members: &[(&str, &str)]) -> String {
    let mut text = format!("[work_order_exchange]\nrevision = {revision}\n");
    for (pair, member) in members {
        let (acceptor_mob, acceptor_member) = member.split_once('/').unwrap_or((mob, member));
        text.push_str(&format!(
            "\n[[work_order_exchange.pair]]\nid = \"{pair}\"\nofferer_mob = \"front-desk\"\n\
             offerer_members = [\"liaison\"]\nacceptor_mob = \"{acceptor_mob}\"\n\
             acceptor_member = \"{acceptor_member}\"\n"
        ));
    }
    text
}

fn result(answer: &Value) -> &Value {
    assert!(
        answer.get("error").is_none(),
        "the method answers a result: {answer}"
    );
    &answer["result"]
}

fn error(answer: &Value) -> &Value {
    assert!(
        answer.get("result").is_none(),
        "the method answers an error: {answer}"
    );
    &answer["error"]
}

/// The declared member `member` in a result of the exchange doors.
fn member_row<'a>(result: &'a Value, member: &str) -> &'a Value {
    result["members"]
        .as_array()
        .expect("the members")
        .iter()
        .find(|row| row["member"] == member)
        .unwrap_or_else(|| panic!("no declared member {member} in {result}"))
}

/// The host applies a declaration and reads it back: each member a row
/// names as its acceptor is shown with how it stands. A member that is
/// seated when the apply is made is pinned; one that has no seat, and one
/// whose mob is not loaded, is not, and the read says which. The same
/// declaration again is unchanged and pins again; an older one and a
/// malformed one are refused typed and change nothing.
#[tokio::test]
async fn the_exchange_doors_apply_a_declaration_and_show_how_each_declared_member_stands() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    let mob = mob_id.as_str();
    seated(&host, &mob_id, "intake", BTreeMap::new()).await;

    let nothing = stdio(&host, GET, json!({})).await;
    let nothing = result(&nothing);
    assert_eq!(nothing["revision"], Value::Null, "{nothing}");
    assert_eq!(nothing["pairs"], json!([]), "{nothing}");
    assert_eq!(nothing["members"], json!([]), "{nothing}");

    let first = declaration(1, mob, &[("desk-to-intake", "intake")]);
    let applied = stdio(&host, APPLY, json!({ "declaration": first })).await;
    let applied = result(&applied);
    assert_eq!(applied["outcome"], "applied", "{applied}");
    assert_eq!(applied["revision"], 1, "{applied}");
    let intake = member_row(applied, "intake");
    assert_eq!(intake["mob"], mob, "{intake}");
    assert_eq!(intake["standing"], "pinned", "{intake}");
    assert_eq!(intake["reason"], Value::Null, "{intake}");
    assert_eq!(intake["pairs"], json!(["desk-to-intake"]), "{intake}");
    assert!(intake["seat"]["mob_incarnation"].is_string(), "{intake}");
    assert!(intake["seat"]["member_generation"].is_u64(), "{intake}");

    let read = stdio(&host, GET, json!({})).await;
    let read = result(&read);
    assert_eq!(read["pairs"][0]["id"], "desk-to-intake", "{read}");
    assert_eq!(read["pairs"][0]["state"]["kind"], "in_force", "{read}");
    assert_eq!(read["pairs"][0]["acceptor_member"], "intake", "{read}");
    assert_eq!(
        member_row(read, "intake"),
        intake,
        "the read shows the same"
    );

    let again = stdio(&host, APPLY, json!({ "declaration": first, "revision": 1 })).await;
    let again = result(&again);
    assert_eq!(again["outcome"], "unchanged", "{again}");
    assert_eq!(member_row(again, "intake")["standing"], "pinned", "{again}");

    // Revision 2 also names a member that has no seat and a member of a mob
    // that is not loaded.
    let second = declaration(
        2,
        mob,
        &[
            ("desk-to-intake", "intake"),
            ("desk-to-ghost", "ghost"),
            ("desk-to-elsewhere", "mob-that-is-not-loaded/desk"),
        ],
    );
    let wider = stdio(&host, APPLY, json!({ "declaration": second })).await;
    let wider = result(&wider);
    assert_eq!(wider["outcome"], "applied", "{wider}");
    assert_eq!(member_row(wider, "intake")["standing"], "pinned", "{wider}");
    let ghost = member_row(wider, "ghost");
    assert_eq!(ghost["standing"], "not_pinned", "{ghost}");
    assert_eq!(ghost["reason"], "no_live_seat", "{ghost}");
    let elsewhere = member_row(wider, "desk");
    assert_eq!(elsewhere["standing"], "not_pinned", "{elsewhere}");
    assert_eq!(elsewhere["reason"], "mob_not_loaded", "{elsewhere}");

    let older = stdio(&host, APPLY, json!({ "declaration": first })).await;
    let older = error(&older);
    assert_eq!(older["code"], -32060, "{older}");
    assert_eq!(older["data"]["kind"], "exchange_apply_refused", "{older}");
    assert_eq!(older["data"]["refusal"], "older_revision", "{older}");
    assert_eq!(older["data"]["applied_revision"], 2, "{older}");

    let malformed = stdio(
        &host,
        APPLY,
        json!({ "declaration": "[work_order_exchange]\nrevision = 3\nsurprise = true\n" }),
    )
    .await;
    let malformed = error(&malformed);
    assert_eq!(malformed["code"], -32060, "{malformed}");
    assert_eq!(
        malformed["data"]["kind"], "exchange_declaration_invalid",
        "{malformed}"
    );

    let after = stdio(&host, GET, json!({})).await;
    assert_eq!(
        result(&after)["revision"],
        2,
        "a refused apply changes nothing"
    );
}

/// A row whose other mob is another gateway's is not served by this
/// release. A declaration that holds one, in either direction, is refused
/// at the apply, typed, with the pair's id, and nothing of it is stored:
/// the read back shows no revision, no pair and no declared member. A
/// declaration of a served row is applied afterwards, at the same
/// revision, as if the refused ones had never been given.
#[tokio::test]
async fn an_apply_refuses_a_row_of_another_gateway_and_stores_nothing() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    let mob = mob_id.as_str();
    seated(&host, &mob_id, "intake", BTreeMap::new()).await;

    let served = declaration(1, mob, &[("desk-to-intake", "intake")]);
    // The served row and a second one whose accepting mob is another
    // gateway's.
    let to_another_gateway = format!(
        "{served}\n[[work_order_exchange.pair]]\nid = \"desk-to-finance\"\n\
         offerer_mob = \"front-desk\"\nofferer_members = [\"liaison\"]\n\
         acceptor_mob = \"finance\"\nacceptor_member = \"desk\"\n\
         to_gateway = \"finance-gateway\"\n"
    );
    // One row whose offering mob is another gateway's.
    let from_another_gateway = format!(
        "[work_order_exchange]\nrevision = 1\n\n[[work_order_exchange.pair]]\n\
         id = \"legal-to-intake\"\nofferer_mob = \"legal\"\nacceptor_mob = \"{mob}\"\n\
         acceptor_member = \"intake\"\nfrom_gateway = \"legal-gateway\"\n"
    );
    for (document, pair) in [
        (&to_another_gateway, "desk-to-finance"),
        (&from_another_gateway, "legal-to-intake"),
    ] {
        let refused = stdio(&host, APPLY, json!({ "declaration": document })).await;
        let refused = error(&refused);
        assert_eq!(refused["code"], -32060, "{refused}");
        assert_eq!(
            refused["data"]["kind"], "exchange_apply_refused",
            "{refused}"
        );
        assert_eq!(refused["data"]["refusal"], "route_not_served", "{refused}");
        assert_eq!(refused["data"]["pair"], pair, "{refused}");

        let read = stdio(&host, GET, json!({})).await;
        let read = result(&read);
        assert_eq!(read["revision"], Value::Null, "nothing is stored: {read}");
        assert_eq!(read["pairs"], json!([]), "{read}");
        assert_eq!(read["members"], json!([]), "{read}");
    }

    let applied = stdio(&host, APPLY, json!({ "declaration": served })).await;
    let applied = result(&applied);
    assert_eq!(applied["outcome"], "applied", "{applied}");
    assert_eq!(applied["revision"], 1, "{applied}");
    assert_eq!(applied["pairs"][0]["id"], "desk-to-intake", "{applied}");
    assert_eq!(
        applied["pairs"][0]["state"]["kind"], "in_force",
        "{applied}"
    );
    assert_eq!(
        member_row(applied, "intake")["standing"],
        "pinned",
        "{applied}"
    );
}

/// Seat `member` in the host's mob and apply a declaration that names it:
/// the member is declared and the apply reached its seat in this load. The
/// declaration's text, to apply again.
async fn seated_and_applied(host: &UnifiedRuntime, mob_id: &MobId, member: &str) -> String {
    seated(host, mob_id, member, BTreeMap::new()).await;
    let text = declaration(1, mob_id.as_str(), &[("desk-to-member", member)]);
    let applied = stdio(host, APPLY, json!({ "declaration": text })).await;
    assert_eq!(
        member_row(result(&applied), member)["standing"],
        "pinned",
        "{applied}"
    );
    text
}

/// An item the host door's caller holds the claim of, as (id, revision).
async fn item_the_host_holds(host: &UnifiedRuntime, title: &str) -> (WorkItemId, u64) {
    item_held_by(
        host,
        title,
        WorkOwnerKey::principal("host").expect("the host's key"),
    )
    .await
}

/// An item `owner` holds the claim of, as (id, revision).
async fn item_held_by(
    host: &UnifiedRuntime,
    title: &str,
    owner: WorkOwnerKey,
) -> (WorkItemId, u64) {
    let created = stdio(host, "meta/workgraph/create", json!({ "title": title })).await;
    let created = result(&created);
    let item = created.get("item").unwrap_or(created);
    let id: WorkItemId = serde_json::from_value(item["id"].clone()).expect("the item's id");
    let revision = item["revision"].as_u64().expect("the item's revision");
    let service = host.workgraph_service().expect("the WorkGraph service");
    let claimed = service
        .claim(ClaimWorkItemRequest {
            id: id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: revision,
            owner: WorkOwner::new(owner),
            lease_seconds: None,
            lease_expires_at: None,
        })
        .await
        .expect("the owner claims the item");
    (id, claimed.revision)
}

/// The params of an offer of the item `item` to the member `member`, under
/// `key`: Core's request for a transfer, with the acceptor by name.
fn offer_to(member: &str, item: &(WorkItemId, u64), key: &str) -> Value {
    let any = WorkOrderDesignation::local(WorkOwnerKey::principal("anyone").expect("a key"));
    let request = OfferWorkOrderRequest::transfer(any, item.0.clone(), item.1);
    let mut params = serde_json::to_value(&request).expect("the request in JSON");
    let object = params.as_object_mut().expect("an object");
    object.insert(
        "acceptor".to_string(),
        json!({ "kind": "member", "member": member }),
    );
    object.insert("operation_key".to_string(), json!(key));
    params
}

/// The caller's orders that are still offered.
async fn offered_by_the_host(host: &UnifiedRuntime) -> Vec<Value> {
    let pending = stdio(host, PENDING, json!({ "role": "offerer" })).await;
    result(&pending)["orders"]
        .as_array()
        .expect("the orders")
        .clone()
}

/// A local offer through the door. A member a row names takes no offer
/// until an apply reaches its seat in this load; until then the offerer
/// gets Core's one refusal, the same answer in every byte as for a name no
/// member holds, and nothing is written: the same key commits once the
/// apply is made. The next load closes the member again.
#[tokio::test]
async fn a_local_offer_to_a_declared_member_waits_for_an_apply_and_every_refusal_is_one_answer() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    let mob = mob_id.as_str();

    // The row names a member that is not seated yet: the apply pins nothing.
    let declared = declaration(1, mob, &[("desk-to-intake", "intake")]);
    let applied = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    assert_eq!(
        member_row(result(&applied), "intake")["reason"],
        "no_live_seat"
    );
    seated(&host, &mob_id, "intake", BTreeMap::new()).await;

    // The declared member, seated by name and reached by no apply; and a
    // name no member holds.
    let for_intake = item_the_host_holds(&host, "an item for intake").await;
    let closed = stdio(
        &host,
        OFFER,
        offer_to("intake", &for_intake, "offer-intake"),
    )
    .await;
    let closed = error(&closed).clone();
    assert_eq!(closed["code"], -32061, "{closed}");
    assert_eq!(closed["data"]["kind"], "authority_not_live", "{closed}");
    let for_nobody = item_the_host_holds(&host, "an item for nobody").await;
    let nobody = stdio(&host, OFFER, offer_to("ghost", &for_nobody, "offer-ghost")).await;
    assert_eq!(
        error(&nobody),
        &closed,
        "a name no member holds is answered as the declared member is"
    );
    assert!(
        offered_by_the_host(&host).await.is_empty(),
        "a refused offer writes nothing"
    );

    // The same declaration again is an apply to the seat the member has now.
    let again = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    let again = result(&again);
    assert_eq!(again["outcome"], "unchanged", "{again}");
    assert_eq!(member_row(again, "intake")["standing"], "pinned", "{again}");
    let opened = stdio(
        &host,
        OFFER,
        offer_to("intake", &for_intake, "offer-intake"),
    )
    .await;
    assert_eq!(
        result(&opened)["outcome"],
        "committed",
        "the refused key is a new attempt once the apply is made: {opened}"
    );
    let orders = offered_by_the_host(&host).await;
    assert_eq!(orders.len(), 1, "{orders:?}");

    // The next load of the member's mob closes it again.
    host.work_order_host()
        .exchange()
        .await
        .expect("the exchange")
        .mob_loaded(mob);
    let another = item_the_host_holds(&host, "another item for intake").await;
    let after_the_load = stdio(&host, OFFER, offer_to("intake", &another, "offer-again")).await;
    assert_eq!(
        error(&after_the_load),
        &closed,
        "closed again after the load, with the same answer"
    );
    let read = stdio(&host, GET, json!({})).await;
    let intake = member_row(result(&read), "intake").clone();
    assert_eq!(intake["standing"], "not_pinned", "{intake}");
    assert_eq!(intake["reason"], "no_apply_in_this_load", "{intake}");

    // The offerer withdraws an order it offered.
    let order = &orders[0];
    let withdrawn = stdio(
        &host,
        WITHDRAW,
        json!({
            "operation_key": "withdraw-one",
            "order_id": order["id"],
            "expected_version": order["version"],
        }),
    )
    .await;
    assert_eq!(result(&withdrawn)["outcome"], "committed", "{withdrawn}");
    assert!(offered_by_the_host(&host).await.is_empty());
}

/// The key of the member `member` of the mob `mob`.
fn member_key(mob: &MobId, member: &str) -> WorkOwnerKey {
    meerkat_mob::lower_agent_identity_owner_key(mob, &meerkat_mob::AgentIdentity::from(member))
        .expect("the member's key")
}

/// The host principal the host door acts as, bound on the mob's service
/// with the host's answers `facts`.
fn as_the_host(host: &UnifiedRuntime, facts: Arc<dyn WorkOrderHostFacts>) -> WorkGraphService {
    host.workgraph_service()
        .expect("the WorkGraph service")
        .bound_to(
            WorkActor::host_principal(WorkOwnerKey::principal("host").expect("the host's key"))
                .expect("the host's actor"),
        )
        .with_order_host_facts(facts)
}

/// What happens to the member between the host's answers and Core's commit.
#[derive(Clone, Copy)]
enum Between {
    /// The member is respawned: it holds another seat at the commit.
    PlacedAgain,
    /// A change of the roster is in progress when the commit asks.
    RosterBeingChanged,
}

/// The host's answers, with `what` done once Core has been given both
/// answers about the member and before its commit asks for the hold.
struct BetweenTheAnswersAndTheCommit {
    inner: Arc<dyn WorkOrderHostFacts>,
    mob: meerkat_mob::MobHandle,
    member: &'static str,
    what: Between,
    asked: std::sync::Mutex<(bool, bool)>,
    changing: std::sync::Mutex<Option<Box<dyn std::any::Any + Send>>>,
}

impl BetweenTheAnswersAndTheCommit {
    fn new(
        inner: &Arc<dyn WorkOrderHostFacts>,
        host: &UnifiedRuntime,
        member: &'static str,
        what: Between,
    ) -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::clone(inner),
            mob: host.mob_handle(),
            member,
            what,
            asked: std::sync::Mutex::new((false, false)),
            changing: std::sync::Mutex::new(None),
        })
    }

    /// Note one answer as given; once both are, do `what`, once.
    async fn answered(&self, seat: bool) {
        let both = {
            let mut asked = self
                .asked
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let before = asked.0 && asked.1;
            if seat {
                asked.0 = true;
            } else {
                asked.1 = true;
            }
            !before && asked.0 && asked.1
        };
        if !both {
            return;
        }
        match self.what {
            Between::PlacedAgain => {
                Box::pin(
                    self.mob
                        .respawn(meerkat_mob::AgentIdentity::from(self.member), None),
                )
                .await
                .expect("the member is respawned");
            }
            Between::RosterBeingChanged => {
                let changing = self.mob.hold_roster_write_for_test().await;
                *self
                    .changing
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(changing);
            }
        }
    }
}

#[async_trait::async_trait]
impl WorkOrderHostFacts for BetweenTheAnswersAndTheCommit {
    /// The double changes nothing of this answer and hands the question
    /// on: Core's default would answer "cannot tell" in the host's place.
    async fn seat_end(&self, key: &WorkOwnerKey, seat: WorkMemberSeat) -> meerkat::WorkSeatEndFact {
        self.inner.seat_end(key, seat).await
    }

    /// The double hands the notice on: Core's default would drop it, and
    /// the host's carrier would not be asked for its pass.
    fn exchange_order_moved(&self, exchange: &WorkExchangeId) {
        self.inner.exchange_order_moved(exchange);
    }

    /// The double changes nothing of this answer and hands the question
    /// on: Core's default would answer "not known" in the host's place.
    async fn sending_half_carried(
        &self,
        exchange: &WorkExchangeId,
        generation: u64,
        order: &meerkat::WorkOrderId,
    ) -> meerkat::WorkOrderCarried {
        self.inner
            .sending_half_carried(exchange, generation, order)
            .await
    }

    async fn member_seat(&self, key: &WorkOwnerKey) -> WorkMemberSeatFact {
        let answer = self.inner.member_seat(key).await;
        self.answered(true).await;
        answer
    }

    async fn offer_apply(&self, key: &WorkOwnerKey) -> WorkOfferApplyFact {
        let answer = self.inner.offer_apply(key).await;
        self.answered(false).await;
        answer
    }

    async fn exchange_generation(
        &self,
        exchange: &WorkExchangeId,
        usage: meerkat::WorkExchangeUse<'_>,
    ) -> meerkat::WorkExchangeAnswer {
        self.inner.exchange_generation(exchange, usage).await
    }

    fn commit_while_current(
        &self,
        answers: &[WorkOrderHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> meerkat::WorkOrderHoldAnswer {
        let ran = self.inner.commit_while_current(answers, commit);
        // The roster's change, if one was in progress, is over after the
        // commit was asked.
        self.changing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        ran
    }
}

fn refusal_code(result: Result<meerkat::WorkOrderOutcome, WorkOrderError>) -> String {
    match result {
        Err(WorkOrderError::Refused(refusal)) => refusal.code().to_string(),
        other => panic!("a refusal is expected: {other:?}"),
    }
}

/// A member placed again between the host's answers and Core's commit is
/// offered nothing: the hold reads the member's seat again under the
/// roster's guard, finds another seat than the one Core was given, and the
/// commit does not run. The offerer gets the one refusal and nothing is
/// written; the same key is a new attempt afterwards.
#[tokio::test]
async fn a_member_placed_again_between_the_answers_and_the_commit_is_offered_nothing() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    let declared = seated_and_applied(&host, &mob_id, "clerk").await;
    let key = member_key(&mob_id, "clerk");
    let real = host.work_order_host_facts(host.mob_handle());
    let before = real
        .member_seat(&key)
        .await
        .seat()
        .expect("the clerk's seat");

    let item = item_the_host_holds(&host, "an item for the clerk").await;
    let request = OfferWorkOrderRequest::transfer(
        WorkOrderDesignation::local(key.clone()),
        item.0.clone(),
        item.1,
    );
    let racing = as_the_host(
        &host,
        BetweenTheAnswersAndTheCommit::new(&real, &host, "clerk", Between::PlacedAgain),
    );
    let admission = |text: &str| meerkat::WorkAdmissionKey::new(text).expect("a key");
    let refused = racing
        .offer_order(request.clone(), admission("offer-race"))
        .await;
    assert_eq!(refusal_code(refused), "authority_not_live");
    let after = real
        .member_seat(&key)
        .await
        .seat()
        .expect("the successor's seat");
    assert_ne!(before, after, "the member was placed again in another seat");
    assert!(
        offered_by_the_host(&host).await.is_empty(),
        "nothing was written"
    );

    // The same key, once an apply has reached the seat the member has now.
    let closed = as_the_host(&host, Arc::clone(&real))
        .offer_order(request.clone(), admission("offer-race"))
        .await;
    assert_eq!(
        refusal_code(closed),
        "authority_not_live",
        "the apply pinned the seat that ended"
    );
    let again = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    assert_eq!(
        member_row(result(&again), "clerk")["standing"],
        "pinned",
        "{again}"
    );
    let admitted = as_the_host(&host, real)
        .offer_order(request, admission("offer-race"))
        .await
        .expect("the offer is admitted");
    assert!(
        matches!(admitted, meerkat::WorkOrderOutcome::Committed { .. }),
        "{admitted:?}"
    );
}

/// An order offered to a seat that ended afterwards is not its
/// successor's: the member seated again under the same name does not find
/// it pending and cannot read it, as if it did not exist. The offerer still
/// reads it and can withdraw it; otherwise it runs out.
#[tokio::test]
async fn an_order_offered_to_a_seat_that_ended_is_not_its_successors() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    seated_and_applied(&host, &mob_id, "clerk").await;
    let key = member_key(&mob_id, "clerk");
    let facts = host.work_order_host_facts(host.mob_handle());
    let first = facts
        .member_seat(&key)
        .await
        .seat()
        .expect("the clerk's seat");

    let item = item_the_host_holds(&host, "an item for the clerk").await;
    let admitted = stdio(&host, OFFER, offer_to("clerk", &item, "offer-clerk")).await;
    assert_eq!(result(&admitted)["outcome"], "committed", "{admitted}");
    let orders = offered_by_the_host(&host).await;
    let order_id: meerkat::WorkOrderId =
        serde_json::from_value(orders[0]["id"].clone()).expect("the order's id");

    Box::pin(
        host.mob_handle()
            .respawn(meerkat_mob::AgentIdentity::from("clerk"), None),
    )
    .await
    .expect("the clerk is respawned");
    let second = facts
        .member_seat(&key)
        .await
        .seat()
        .expect("the successor's seat");
    assert_ne!(first, second, "the successor holds another seat");

    let service = host.workgraph_service().expect("the WorkGraph service");
    let as_seat = |seat: WorkMemberSeat| {
        service
            .clone()
            .bound_to(WorkActor::mob_member(key.clone(), seat).expect("the member's actor"))
    };
    let mut pending = meerkat::WorkOrderFilter::default();
    pending.mine = Some(meerkat::WorkOrderRole::Acceptor);
    pending.states = [meerkat::WorkOrderState::Offered].into_iter().collect();

    let (for_the_successor, _) = as_seat(second)
        .orders_page(pending.clone())
        .await
        .expect("the successor's pending orders");
    assert!(
        for_the_successor.is_empty(),
        "the successor finds nothing pending"
    );
    match as_seat(second).get_order(&order_id).await {
        Err(WorkOrderError::Refused(refusal)) => assert_eq!(refusal.code(), "order_not_found"),
        other => panic!("the successor reads no such order: {other:?}"),
    }
    let (for_the_ended_seat, _) = as_seat(first)
        .orders_page(pending)
        .await
        .expect("the ended seat's pending orders");
    assert_eq!(
        for_the_ended_seat.len(),
        1,
        "the order is pinned to the seat that ended"
    );
    assert_eq!(
        offered_by_the_host(&host).await.len(),
        1,
        "the offerer still reads it"
    );
}

/// An offer whose commit asks while the roster is being changed is told to
/// ask again and writes nothing: the hold never waits for the roster, and
/// it read no change of an answer, so it could not hold them. The same key
/// is admitted once the change is over.
#[tokio::test]
async fn an_offer_made_while_the_roster_is_being_changed_is_refused_and_admitted_afterwards() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    seated_and_applied(&host, &mob_id, "clerk").await;
    let key = member_key(&mob_id, "clerk");
    let real = host.work_order_host_facts(host.mob_handle());
    let item = item_the_host_holds(&host, "an item for the clerk").await;
    let request = OfferWorkOrderRequest::transfer(
        WorkOrderDesignation::local(key.clone()),
        item.0.clone(),
        item.1,
    );
    let admission = |text: &str| meerkat::WorkAdmissionKey::new(text).expect("a key");

    let contended = as_the_host(
        &host,
        BetweenTheAnswersAndTheCommit::new(&real, &host, "clerk", Between::RosterBeingChanged),
    );
    let refused = contended
        .offer_order(request.clone(), admission("offer-contended"))
        .await;
    assert_eq!(refusal_code(refused), "authority_not_known");
    assert!(
        offered_by_the_host(&host).await.is_empty(),
        "nothing was written"
    );

    let admitted = contended
        .offer_order(request, admission("offer-contended"))
        .await
        .expect("the same key is admitted after the change");
    assert!(
        matches!(admitted, meerkat::WorkOrderOutcome::Committed { .. }),
        "{admitted:?}"
    );
    assert_eq!(offered_by_the_host(&host).await.len(), 1);
}

/// A seat end the host could not read now is "not known", never "cannot
/// tell": while the mob's roster is being changed nothing is read of a
/// member's seat, and the launch's answers for a mob read nothing before
/// the launch has bound its part. Once the roster is free the seat reads
/// as it stands.
#[tokio::test]
async fn a_seat_end_the_host_cannot_read_now_is_not_known() {
    use meerkat::WorkSeatEndFact;
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    seated(&host, &mob_id, "clerk", BTreeMap::new()).await;
    let key = member_key(&mob_id, "clerk");
    let facts = host.work_order_host_facts(host.mob_handle());
    let seat = facts
        .member_seat(&key)
        .await
        .seat()
        .expect("the clerk's seat");
    assert_eq!(facts.seat_end(&key, seat).await, WorkSeatEndFact::Stands);

    let changing = host.mob_handle().hold_roster_write_for_test().await;
    assert_eq!(
        facts.seat_end(&key, seat).await,
        WorkSeatEndFact::NotKnown,
        "while the roster is being changed"
    );
    drop(changing);
    assert_eq!(
        facts.seat_end(&key, seat).await,
        WorkSeatEndFact::Stands,
        "once the change is over"
    );

    // The launch's answers for a mob's members, before the launch has
    // bound its part of work orders.
    let unbound = super::work_order_exchange_host::member_order_facts_supply(a_part_not_bound_yet())(
        host.mob_handle().work_order_host_facts(),
    );
    assert_eq!(
        unbound.seat_end(&key, seat).await,
        WorkSeatEndFact::NotKnown,
        "a launch that has not bound its part"
    );
}

/// A slot for a host's part of work orders with nothing bound in it, of a
/// mob runtime whose builder stated that a part will be bound: what the
/// answers of a unified runtime's mob read until that runtime binds its
/// part.
fn a_part_not_bound_yet() -> super::work_order_exchange_host::WorkOrderHostSlot {
    let slot = super::work_order_exchange_host::WorkOrderHostSlot::default();
    slot.state(super::work_order_exchange_host::WorkOrderHostPart::WillBeBound);
    slot
}

/// The launch's answers for a mob's members hold nothing before the launch
/// has bound its part of work orders. Nothing was read again there, so the
/// commit does not run and the answer is "could not hold", which the
/// caller reads as "ask again": never "not current", which would say that
/// an answer changed.
#[tokio::test]
async fn the_launchs_answers_could_not_hold_before_its_part_is_bound() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, _mob_id) = host(&temp).await;
    let unbound = super::work_order_exchange_host::member_order_facts_supply(a_part_not_bound_yet())(
        host.mob_handle().work_order_host_facts(),
    );
    let mut ran = false;
    assert_eq!(
        unbound.commit_while_current(&[], &mut || ran = true),
        meerkat::WorkOrderHoldAnswer::CouldNotHold,
        "a launch that has not bound its part"
    );
    assert!(!ran, "the commit did not run");
}

/// A member that acts before the launch has bound its part of work orders
/// is told to ask again, and the same act is admitted once the part is
/// bound. Before that the launch's answers for the mob's members read
/// nothing, so they state no fact: a member's seat and an apply are "not
/// known", never "no seat" and never "not applied", which would refuse the
/// member for good. Nothing is written by the refused offer, so the same
/// offer under the same key is admitted afterwards.
#[tokio::test]
async fn a_members_offer_before_the_launch_bound_its_part_is_asked_again_and_admitted_after() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    seated(&host, &mob_id, "liaison", BTreeMap::new()).await;
    seated(&host, &mob_id, "clerk", BTreeMap::new()).await;
    let liaison = member_key(&mob_id, "liaison");
    let clerk = member_key(&mob_id, "clerk");
    let liaison_seat = host
        .work_order_host_facts(host.mob_handle())
        .member_seat(&liaison)
        .await
        .seat()
        .expect("the liaison's seat");

    // The launch's answers for the mob's members, over a host part the
    // launch has not bound yet. As a unified runtime does for the mob
    // runtime it builds, the row states that a part will be bound.
    let part = a_part_not_bound_yet();
    let launchs = super::work_order_exchange_host::member_order_facts_supply(Arc::clone(&part))(
        host.mob_handle().work_order_host_facts(),
    );
    let seat = launchs.member_seat(&clerk).await;
    assert!(
        matches!(seat, WorkMemberSeatFact::NotKnown),
        "a member's seat, before the part is bound: {seat:?}"
    );
    assert_eq!(
        launchs.offer_apply(&clerk).await,
        WorkOfferApplyFact::NotKnown,
        "an apply, before the part is bound"
    );

    let service = host.workgraph_service().expect("the WorkGraph service");
    let as_the_liaison = || {
        service
            .clone()
            .bound_to(
                WorkActor::mob_member(liaison.clone(), liaison_seat).expect("the member's actor"),
            )
            .with_order_host_facts(Arc::clone(&launchs))
    };
    let admission = || meerkat::WorkAdmissionKey::new("liaison-offers-early").expect("a key");
    let item = item_held_by(&host, "an item the liaison hands on", liaison.clone()).await;
    let request = OfferWorkOrderRequest::transfer(
        WorkOrderDesignation::local(clerk.clone()),
        item.0.clone(),
        item.1,
    );

    let refused = as_the_liaison()
        .offer_order(request.clone(), admission())
        .await;
    assert_eq!(
        refusal_code(refused),
        "authority_not_known",
        "the offer made before the launch bound its part"
    );
    let mut sent = meerkat::WorkOrderFilter::default();
    sent.mine = Some(meerkat::WorkOrderRole::Offerer);
    let (offered, _) = as_the_liaison()
        .orders_page(sent)
        .await
        .expect("the liaison's own orders");
    assert!(offered.is_empty(), "nothing was written");

    // The launch binds its part: the same answers now read the host's.
    assert!(
        part.set(host.work_order_host().clone()),
        "the part is bound once"
    );
    let admitted = as_the_liaison()
        .offer_order(request, admission())
        .await
        .expect("the same offer, under the same key, once the part is bound");
    assert!(
        matches!(admitted, meerkat::WorkOrderOutcome::Committed { .. }),
        "{admitted:?}"
    );
}

/// The launch's answers for the members of the mob `mob`, over the part of
/// work orders `part`, as the mob's builder is given them. The slot is made
/// here as a unified runtime's is: its builder states that a part will be
/// bound, and the part is bound.
async fn the_launchs_member_answers(
    host: &UnifiedRuntime,
    mob: &MobId,
    part: super::work_order_exchange_host::WorkOrderHost,
) -> Arc<dyn WorkOrderHostFacts> {
    let handle = set_of(host)
        .handle_for(mob)
        .await
        .expect("the set manages the mob");
    let slot = a_part_not_bound_yet();
    assert!(slot.set(part), "the part is bound once");
    super::work_order_exchange_host::member_order_facts_supply(slot)(handle.work_order_host_facts())
}

/// What `answers` say of the seat of the member `key` and of an apply to
/// it, where the launch has no handle of the member's mob; and that nothing
/// is sent on them. The end of a seat is "not known", the hold could not
/// hold and its commit did not run, so nothing is written and Core tells
/// nobody of a moved order.
///
/// The last two assertions pin only that the carrier's count of passes
/// asked at a seat's end did not move and that no pass became owed while
/// the answers were asked. Nothing these answers are asked here asks the
/// carrier: of this type's answers only the notice of a moved order does,
/// and no row sends it.
async fn answers_with_nothing_sent(
    host: &UnifiedRuntime,
    answers: &Arc<dyn WorkOrderHostFacts>,
    key: &WorkOwnerKey,
) -> (WorkMemberSeatFact, WorkOfferApplyFact) {
    let carrier = host.work_order_host();
    let asked = carrier.seat_end_asks();
    let owed = carrier.pass_owed();
    let seat = answers.member_seat(key).await;
    let apply = answers.offer_apply(key).await;
    let some_seat = WorkMemberSeat::new(meerkat_core::service::MobIncarnationId::mint(), 1);
    assert_eq!(
        answers.seat_end(key, some_seat).await,
        meerkat::WorkSeatEndFact::NotKnown,
        "the end of a seat was not read"
    );
    let mut ran = false;
    assert_eq!(
        answers.commit_while_current(&[], &mut || ran = true),
        meerkat::WorkOrderHoldAnswer::CouldNotHold,
        "the hold"
    );
    assert!(!ran, "the commit did not run: nothing is written");
    assert_eq!(
        carrier.seat_end_asks(),
        asked,
        "no pass was asked for at a seat's end"
    );
    assert!(
        owed || !carrier.pass_owed(),
        "no pass is owed that was not owed before"
    );
    (seat, apply)
}

/// Where the launch's table of its mobs answers no request, the launch's
/// answers for a mob's members state no fact: the table was not read. The
/// runtime has begun to shut down. A member's seat and an apply are "not
/// known", never "no seat" and never "not applied", and nothing is sent.
#[tokio::test]
async fn the_launchs_answers_are_not_known_where_its_table_answers_no_request() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, _mob) = host(&temp).await;
    let vault = second_mob(&host, definition("orders-vault")).await;
    assert!(host.resolve_mob(Some(&vault)).await.is_ok());
    let answers = the_launchs_member_answers(&host, &vault, host.work_order_host().clone()).await;
    let teller = member_key(&vault, "teller");

    // The runtime shuts down: its table answers no request from there on.
    shut_down(&host, &[&vault]).await;
    let (seat, apply) = answers_with_nothing_sent(&host, &answers, &teller).await;
    assert!(
        matches!(seat, WorkMemberSeatFact::NotKnown),
        "a member's seat: {seat:?}"
    );
    assert_eq!(apply, WorkOfferApplyFact::NotKnown, "an apply");
}

/// Where the launch's table of its mobs is gone, the launch's answers for a
/// mob's members state no fact: nothing was read. A member's seat and an
/// apply are "not known", and nothing is sent.
#[tokio::test]
async fn the_launchs_answers_are_not_known_where_its_table_is_gone() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, _mob) = host(&temp).await;
    let vault = second_mob(&host, definition("orders-vault")).await;
    assert!(host.resolve_mob(Some(&vault)).await.is_ok());
    // The launch's part of work orders, over a table that is gone.
    let part = host.work_order_host().whose_table_is_gone_in_tests();
    let answers = the_launchs_member_answers(&host, &vault, part).await;
    let teller = member_key(&vault, "teller");

    let (seat, apply) = answers_with_nothing_sent(&host, &answers, &teller).await;
    assert!(
        matches!(seat, WorkMemberSeatFact::NotKnown),
        "a member's seat: {seat:?}"
    );
    assert_eq!(apply, WorkOfferApplyFact::NotKnown, "an apply");
    shut_down(&host, &[&vault]).await;
}

/// Where the entry the launch's table holds for a mob is of an actor that
/// has closed, the launch's answers for that mob's members state no fact:
/// what stands under the mob's id now was not read. A member's seat and an
/// apply are "not known", and nothing is sent.
#[tokio::test]
async fn the_launchs_answers_are_not_known_where_the_mobs_actor_has_closed() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, _mob) = host(&temp).await;
    let vault = second_mob(&host, definition("orders-vault")).await;
    assert!(host.resolve_mob(Some(&vault)).await.is_ok());
    assert!(
        host.mob_entries_in_tests().contains(&vault),
        "the mob's entry stands"
    );
    let answers = the_launchs_member_answers(&host, &vault, host.work_order_host().clone()).await;
    let teller = member_key(&vault, "teller");

    // No pass of the table runs from here on, so the entry stays in the
    // table once its mob's actor has closed.
    host.hold_the_follower_of_host_mobs_in_tests().await;
    let handle = set_of(&host)
        .handle_for(&vault)
        .await
        .expect("the set manages the mob");
    handle.shutdown().await.expect("the mob shuts down");
    assert!(
        handle.admission_closed().borrow().is_some(),
        "the mob's actor has closed"
    );

    let (seat, apply) = answers_with_nothing_sent(&host, &answers, &teller).await;
    assert!(
        matches!(seat, WorkMemberSeatFact::NotKnown),
        "a member's seat: {seat:?}"
    );
    assert_eq!(apply, WorkOfferApplyFact::NotKnown, "an apply");
    shut_down(&host, &[]).await;
}

/// While a mob is being loaded (the mob set built it and its entry does not
/// stand yet), the launch's answers for its members say that no apply
/// reached a seat, which is a fact: a load begins with no member of the mob
/// marked. They do not say "no seat": the mob seats its members and was not
/// asked, so a member's seat is "not known" until the load ends. Nothing is
/// sent.
#[tokio::test]
async fn the_launchs_answers_for_a_mob_being_loaded_say_not_applied_and_no_seat_is_not_known() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, _mob) = host(&temp).await;
    // No pass of the table runs: the mob the set builds gets no entry yet.
    host.hold_the_follower_of_host_mobs_in_tests().await;
    let vault = second_mob(&host, definition("orders-vault")).await;
    assert!(
        !host.mob_entries_in_tests().contains(&vault),
        "no entry stands for the mob yet"
    );
    let answers = the_launchs_member_answers(&host, &vault, host.work_order_host().clone()).await;
    let teller = member_key(&vault, "teller");

    let (seat, apply) = answers_with_nothing_sent(&host, &answers, &teller).await;
    assert!(
        matches!(seat, WorkMemberSeatFact::NotKnown),
        "a member's seat, while its mob is being loaded: {seat:?}"
    );
    assert_eq!(
        apply,
        WorkOfferApplyFact::NotApplied,
        "an apply, while the mob is being loaded"
    );
    shut_down(&host, &[&vault]).await;
}

/// A mob runtime that stands alone has no host part of work orders, and
/// whoever bootstraps it says so before the mob is built. Its members'
/// answers are then final: a member has no seat and no apply reached one,
/// so a member's offer is refused as not live and is not asked again. A
/// unified runtime states the opposite for the mob runtime it builds, and
/// binds its part.
///
/// The offer is made on the graph of the unified host's mob, through the
/// answers over the bare runtime's slot. The row that composes a bare
/// runtime with a WorkGraph and a seated member by hand is
/// `a_mob_runtime_that_stands_alone_offers_its_members_no_work_order_tool`:
/// such a runtime offers no order tool, so no member of it makes an offer.
#[tokio::test]
async fn a_mob_runtime_that_stands_alone_refuses_a_members_offer_as_not_live_for_good() {
    use super::work_order_exchange_host::WorkOrderHostPart;

    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    assert_eq!(
        host.mob_runtime().work_order_host_slot().stated(),
        Some(WorkOrderHostPart::WillBeBound),
        "a unified runtime states that it binds a part"
    );

    // A bare mob runtime: bootstrapped with no unified runtime over it.
    let bare_dir = tempfile::tempdir().expect("a directory for the bare runtime");
    let definition = meerkat_mob::MobDefinition::from_toml(
        "[mob]\nid = \"orders-bare\"\n\n[profiles.worker]\nmodel = \"gpt-5.5\"\n",
    )
    .expect("mob definition");
    let spec = crate::mob_handle_runtime::MobBootstrapSpec::ephemeral(
        definition,
        meerkat_mob::MobStorage::in_memory(),
        bare_dir.path().to_path_buf(),
        4,
        None,
    )
    .expect("bootstrap spec")
    .with_options(crate::mob_handle_runtime::MobBootstrapOptions {
        allow_ephemeral_sessions: true,
        notify_orchestrator_on_resume: true,
        default_llm_client: Some(Arc::new(meerkat_client::TestClient::default())),
    });
    let bare = crate::mob_handle_runtime::MobRuntime::bootstrap(spec)
        .await
        .expect("a bare mob runtime");
    let slot = bare.work_order_host_slot();
    assert_eq!(
        slot.stated(),
        Some(WorkOrderHostPart::StandsAlone),
        "a bare bootstrap states that it stands alone"
    );
    assert!(slot.get().is_none(), "no part is bound to it");

    // The answers the bare runtime's members ask.
    let alone = super::work_order_exchange_host::member_order_facts_supply(slot)(
        bare.handle().work_order_host_facts(),
    );
    seated(&host, &mob_id, "liaison", BTreeMap::new()).await;
    seated(&host, &mob_id, "clerk", BTreeMap::new()).await;
    let liaison = member_key(&mob_id, "liaison");
    let clerk = member_key(&mob_id, "clerk");
    let seat = alone.member_seat(&clerk).await;
    assert!(
        matches!(seat, WorkMemberSeatFact::NoSeat),
        "a member's seat, where no host stands behind the runtime: {seat:?}"
    );
    assert_eq!(
        alone.offer_apply(&clerk).await,
        WorkOfferApplyFact::NotApplied,
        "an apply, where no host stands behind the runtime"
    );

    // A member's offer through those answers.
    let liaison_seat = host
        .work_order_host_facts(host.mob_handle())
        .member_seat(&liaison)
        .await
        .seat()
        .expect("the liaison's seat");
    let service = host.workgraph_service().expect("the WorkGraph service");
    let as_the_liaison = || {
        service
            .clone()
            .bound_to(
                WorkActor::mob_member(liaison.clone(), liaison_seat).expect("the member's actor"),
            )
            .with_order_host_facts(Arc::clone(&alone))
    };
    let admission = || meerkat::WorkAdmissionKey::new("liaison-offers-alone").expect("a key");
    let item = item_held_by(&host, "an item the liaison hands on", liaison.clone()).await;
    let request = OfferWorkOrderRequest::transfer(
        WorkOrderDesignation::local(clerk.clone()),
        item.0.clone(),
        item.1,
    );
    for attempt in ["the offer", "the same offer made again"] {
        let refused = as_the_liaison()
            .offer_order(request.clone(), admission())
            .await;
        assert_eq!(
            refusal_code(refused),
            "authority_not_live",
            "{attempt}: refused for good, never told to ask again"
        );
    }
    let mut sent = meerkat::WorkOrderFilter::default();
    sent.mine = Some(meerkat::WorkOrderRole::Offerer);
    let (offered, _) = as_the_liaison()
        .orders_page(sent)
        .await
        .expect("the liaison's own orders");
    assert!(offered.is_empty(), "nothing was written");

    let _ = bare.handle().shutdown().await;
    shut_down(&host, &[]).await;
}

/// A model that keeps the names of the tools each request offers it, and
/// answers every request with text. What a member's model is offered is
/// the member's tool list.
#[derive(Default)]
struct OfferedTools {
    requests: std::sync::Mutex<Vec<Vec<String>>>,
}

impl OfferedTools {
    /// The tool names of the latest request, where one was made.
    fn latest(&self) -> Option<Vec<String>> {
        self.requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .last()
            .cloned()
    }
}

#[async_trait::async_trait]
impl meerkat_client::LlmClient for OfferedTools {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a meerkat_client::LlmRequest,
    ) -> meerkat_client::types::LlmStream<'a> {
        self.requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(
                request
                    .tools
                    .iter()
                    .map(|tool| tool.name.to_string())
                    .collect(),
            );
        let events = vec![
            Ok(meerkat_client::LlmEvent::TextDelta {
                delta: "ok".to_string(),
                meta: None,
            }),
            Ok(crate::mob_handle_runtime::test_llm_usage::usage_event(
                request,
                meerkat_core::Provider::OpenAI,
            )),
            Ok(meerkat_client::LlmEvent::Done {
                outcome: meerkat_client::LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
            }),
        ];
        Box::pin(futures::stream::iter(events))
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::OpenAI
    }

    async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
        Ok(())
    }
}

/// The tool list of the member `member` of the mob of `mob`, whose model is
/// `model`: the member is given a turn, and the names its model was offered
/// are answered.
async fn tools_offered_to(
    mob: &meerkat_mob::MobHandle,
    model: &OfferedTools,
    member: &str,
) -> Vec<String> {
    let seat = mob
        .member(&meerkat_mob::AgentIdentity::from(member))
        .await
        .unwrap_or_else(|error| panic!("the {member} is a member of the mob: {error}"));
    let given = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        seat.internal_turn("say what you are offered".to_string()),
    )
    .await
    .expect("the member is given its turn within half a minute");
    assert!(
        given.is_ok(),
        "the {member} is given a turn: {:?}",
        given.as_ref().err()
    );
    for _ in 0..600 {
        if let Some(offered) = model.latest() {
            return offered;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("the model of the {member} was asked nothing within a minute");
}

/// The nine work order tools a member's surface can offer, by the names of
/// Core's catalog.
fn the_nine_order_tools() -> [&'static str; 9] {
    use meerkat::WorkOrderToolContract as Tool;
    [
        Tool::Offer,
        Tool::Accept,
        Tool::Decline,
        Tool::Withdraw,
        Tool::Close,
        Tool::Sever,
        Tool::Get,
        Tool::List,
        Tool::Pending,
    ]
    .map(Tool::name)
}

/// A mob runtime that stands alone offers its members none of the nine
/// work order tools, WorkGraph or not: no host part of work orders will be
/// bound to it, every call that offers, decides or ends an order would be
/// refused for good, and a member is never offered a tool whose every call
/// is refused. A mob runtime to which a unified runtime binds its part
/// offers all nine. Both runtimes here have a WorkGraph, and the members of
/// both are offered the item tools.
#[tokio::test]
async fn a_mob_runtime_that_stands_alone_offers_its_members_no_work_order_tool() {
    let nine = the_nine_order_tools();

    // The bound form: a unified runtime over a WorkGraph binds its part to
    // the mob runtime it builds.
    let temp = tempfile::tempdir().expect("a state directory");
    let bound_model = Arc::new(OfferedTools::default());
    let bound_definition = definition("orders-bound");
    let bound_graph = crate::workgraph_wiring::scoped_workgraph_service(
        Arc::new(MemoryWorkGraphStore::new()),
        bound_definition.id.as_str(),
    );
    let members_model: Arc<dyn meerkat_client::LlmClient> = Arc::clone(&bound_model) as _;
    let host = launch_over(&temp, bound_definition, members_model, bound_graph).await;
    let mob_id = host.mob_handle().mob_id().clone();
    assert!(
        !host.mob_runtime().work_order_host_slot().stands_alone(),
        "a unified runtime's mob runtime does not stand alone"
    );
    seated(&host, &mob_id, "liaison", BTreeMap::new()).await;
    let (bound_mob, _, _) = graph_of(&host, &mob_id).await;
    let offered = tools_offered_to(&bound_mob, &bound_model, "liaison").await;
    assert!(
        offered.iter().any(|name| name == "workgraph_get"),
        "a member of the bound runtime is offered the item tools: {offered:?}"
    );
    for name in nine {
        assert!(
            offered.iter().any(|listed| listed == name),
            "a part will be bound: {name} is offered: {offered:?}"
        );
    }

    // A bare mob runtime over a WorkGraph of its own, its sessions and its
    // WorkGraph tools composed as the unified host's are: bootstrapped with
    // no unified runtime over it.
    let bare_dir = tempfile::tempdir().expect("a directory for the bare runtime");
    let bare_model = Arc::new(OfferedTools::default());
    let bare_definition = definition("orders-alone");
    let bare_graph = crate::workgraph_wiring::scoped_workgraph_service(
        Arc::new(MemoryWorkGraphStore::new()),
        bare_definition.id.as_str(),
    );
    let store: Arc<dyn meerkat_runtime::RuntimeStore> =
        Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
    let blobs: Arc<dyn meerkat_core::BlobStore> =
        Arc::new(crate::blob_store::Base64BlobStoreAdapter::new(Arc::new(
            crate::blob_store::ObjectStoreBlobStore::memory(),
        )));
    let machine = Arc::new(
        meerkat_runtime::MeerkatMachine::persistent(store.clone(), blobs.clone())
            .expect("the runtime machine"),
    );
    let jobs: Arc<dyn meerkat::DetachedJobStore> = Arc::new(meerkat::MemoryDetachedJobStore::new());
    let mut builder = meerkat::FactoryAgentBuilder::new(
        meerkat::AgentFactory::new(bare_dir.path())
            .builtins(false)
            .comms(true),
        meerkat::Config::default(),
    );
    builder.default_detached_job_store = Some(jobs);
    let admission_slot = crate::workgraph_wiring::install_workgraph_tools(&builder, &bare_graph);
    let sessions = Arc::new(meerkat_session::PersistentSessionService::new(
        builder,
        8,
        Arc::new(meerkat_store::MemoryStore::new()),
        store,
        blobs,
    ));
    let members_model: Arc<dyn meerkat_client::LlmClient> = Arc::clone(&bare_model) as _;
    let spec = crate::mob_handle_runtime::MobBootstrapSpec::new(
        bare_definition,
        meerkat_mob::MobStorage::in_memory(),
        sessions,
    )
    .with_session_runtime_adapter(machine)
    .expect("the bare runtime adopts the runtime machine")
    .with_workgraph_service(Some(bare_graph))
    .with_workgraph_admission_slot(admission_slot)
    .with_workgraph_admission_sidecar(bare_dir.path())
    .with_options(crate::mob_handle_runtime::MobBootstrapOptions {
        allow_ephemeral_sessions: false,
        notify_orchestrator_on_resume: true,
        default_llm_client: Some(members_model),
    });
    let bare = crate::mob_handle_runtime::MobRuntime::bootstrap(spec)
        .await
        .expect("a bare mob runtime over a WorkGraph");
    assert!(
        bare.work_order_host_slot().stands_alone(),
        "a bare bootstrap states that it stands alone, and nothing binds a part"
    );
    let seated_alone = Box::pin(
        bare.handle()
            .spawn_spec(meerkat_mob::SpawnMemberSpec::new("worker", "liaison")),
    )
    .await;
    assert!(
        seated_alone.is_ok(),
        "the liaison is seated in the bare runtime's mob: {:?}",
        seated_alone.as_ref().err()
    );
    let offered = tools_offered_to(&bare.handle(), &bare_model, "liaison").await;
    assert!(
        offered.iter().any(|name| name == "workgraph_get"),
        "a member of the bare runtime is offered the item tools: {offered:?}"
    );
    for name in nine {
        assert!(
            !offered.iter().any(|listed| listed == name),
            "the runtime stands alone: {name} is not offered: {offered:?}"
        );
    }
    assert!(
        !offered
            .iter()
            .any(|name| name.starts_with("workgraph_order_")),
        "no work order tool is offered: {offered:?}"
    );

    let _ = bare.handle().shutdown().await;
    shut_down(&host, &[]).await;
}

/// A seated member that no declaration names is offered work by a
/// colleague and takes it, with no operator step: the host declared and
/// applied nothing. The decided requirement is of members a declaration
/// names, and of nobody else.
#[tokio::test]
async fn a_seated_member_no_declaration_names_is_offered_work_by_a_colleague_and_takes_it() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    seated(&host, &mob_id, "liaison", BTreeMap::new()).await;
    seated(&host, &mob_id, "clerk", BTreeMap::new()).await;
    let facts = host.work_order_host_facts(host.mob_handle());
    let liaison = member_key(&mob_id, "liaison");
    let clerk = member_key(&mob_id, "clerk");
    let liaison_seat = facts
        .member_seat(&liaison)
        .await
        .seat()
        .expect("the liaison's seat");
    let clerk_seat = facts
        .member_seat(&clerk)
        .await
        .seat()
        .expect("the clerk's seat");
    let service = host.workgraph_service().expect("the WorkGraph service");
    let as_member = |key: &WorkOwnerKey, seat: WorkMemberSeat| {
        service
            .clone()
            .bound_to(WorkActor::mob_member(key.clone(), seat).expect("the member's actor"))
            .with_order_host_facts(Arc::clone(&facts))
    };
    let admission = |text: &str| meerkat::WorkAdmissionKey::new(text).expect("a key");

    let item = item_held_by(&host, "an item the liaison hands on", liaison.clone()).await;
    let offered = as_member(&liaison, liaison_seat)
        .offer_order(
            OfferWorkOrderRequest::transfer(
                WorkOrderDesignation::local(clerk.clone()),
                item.0.clone(),
                item.1,
            ),
            admission("liaison-offers"),
        )
        .await
        .expect("the colleague's offer is admitted");
    assert!(
        matches!(offered, meerkat::WorkOrderOutcome::Committed { .. }),
        "{offered:?}"
    );

    let mut pending = meerkat::WorkOrderFilter::default();
    pending.mine = Some(meerkat::WorkOrderRole::Acceptor);
    pending.states = [meerkat::WorkOrderState::Offered].into_iter().collect();
    let (for_the_clerk, _) = as_member(&clerk, clerk_seat)
        .orders_page(pending)
        .await
        .expect("the clerk's pending orders");
    assert_eq!(for_the_clerk.len(), 1, "the clerk finds the offer pending");
    let order = &for_the_clerk[0];
    let accepted = as_member(&clerk, clerk_seat)
        .order_input(
            meerkat::WorkOrderInputRequest::new(
                order.id.clone(),
                order.version,
                meerkat::WorkOrderInput::accept(),
            ),
            admission("clerk-accepts"),
        )
        .await
        .expect("the clerk takes it");
    assert!(
        matches!(accepted, meerkat::WorkOrderOutcome::Committed { .. }),
        "{accepted:?}"
    );

    // The host door's caller is admitted the same way.
    let another = item_the_host_holds(&host, "an item the host hands on").await;
    let by_the_host = stdio(&host, OFFER, offer_to("clerk", &another, "host-offers")).await;
    assert_eq!(
        result(&by_the_host)["outcome"],
        "committed",
        "{by_the_host}"
    );

    let read = stdio(&host, GET, json!({})).await;
    assert_eq!(
        result(&read)["revision"],
        Value::Null,
        "the host declared nothing"
    );
}

/// What a request on an order door may not name: a realm (the service is
/// scoped to this runtime's realm), the other side's order (host code sets
/// it), and the counterpart of an exchange as the acceptor (no order
/// crosses mobs through this door). Each is refused as invalid params, and
/// nothing is offered.
#[tokio::test]
async fn the_order_doors_refuse_a_realm_a_counterpart_order_and_a_counterpart_acceptor() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    seated(&host, &mob_id, "clerk", BTreeMap::new()).await;
    let item = item_the_host_holds(&host, "an item the host would hand on").await;

    let realm = stdio(&host, LIST, json!({ "realm_id": "another" })).await;
    assert_eq!(error(&realm)["code"], -32602, "{realm}");
    let mut offer = offer_to("clerk", &item, "offer-with-a-realm");
    offer["realm_id"] = json!("another");
    let refused = stdio(&host, OFFER, offer).await;
    assert_eq!(error(&refused)["code"], -32602, "{refused}");

    let mut offer = offer_to("clerk", &item, "offer-with-the-other-sides-order");
    offer["counterpart_order"] = json!({ "order_id": "order_1" });
    let refused = stdio(&host, OFFER, offer).await;
    assert_eq!(error(&refused)["code"], -32602, "{refused}");

    // A counterpart acceptor, in the object form and in the sequence form
    // the designation also reads: both are the door's refusal.
    for (key, acceptor) in [
        (
            "offer-to-a-counterpart",
            json!({ "kind": "counterpart", "exchange": "pair-1", "party_ref": "clerk" }),
        ),
        (
            "offer-to-a-counterpart-as-a-sequence",
            json!(["counterpart", "pair-1", "clerk"]),
        ),
    ] {
        let mut offer = offer_to("clerk", &item, key);
        offer["kind"] = json!("assign");
        offer["subject"] = json!({ "proposed": { "title": "work for the other side" } });
        offer["acceptor"] = acceptor;
        let refused = stdio(&host, OFFER, offer).await;
        assert_eq!(error(&refused)["code"], -32602, "{refused}");
        assert!(
            error(&refused)["message"]
                .as_str()
                .is_some_and(|message| message.contains("counterpart")),
            "the refusal names the counterpart: {refused}"
        );
    }

    // Nothing was offered.
    let offered = offered_by_the_host(&host).await;
    assert!(offered.is_empty(), "{offered:?}");
}

/// A member offers work to the host's principal, and the host door's
/// caller decides it as the acceptor: the offers are pending for it, an
/// accept commits once under its key and replays, and another order is
/// declined with a reason. The method names the input: a request cannot
/// name another kind.
#[tokio::test]
async fn the_host_door_accepts_and_declines_work_a_member_offers_the_host() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    seated(&host, &mob_id, "liaison", BTreeMap::new()).await;
    let facts = host.work_order_host_facts(host.mob_handle());
    let liaison = member_key(&mob_id, "liaison");
    let liaison_seat = facts
        .member_seat(&liaison)
        .await
        .seat()
        .expect("the liaison's seat");
    let as_the_liaison = host
        .workgraph_service()
        .expect("the WorkGraph service")
        .bound_to(WorkActor::mob_member(liaison.clone(), liaison_seat).expect("the member's actor"))
        .with_order_host_facts(Arc::clone(&facts));
    let the_host =
        WorkOrderDesignation::local(WorkOwnerKey::principal("host").expect("the host's key"));
    for (title, key) in [
        (
            "the first item the liaison hands the host",
            "liaison-offers-1",
        ),
        (
            "the second item the liaison hands the host",
            "liaison-offers-2",
        ),
    ] {
        let item = item_held_by(&host, title, liaison.clone()).await;
        let offered = as_the_liaison
            .offer_order(
                OfferWorkOrderRequest::transfer(the_host.clone(), item.0.clone(), item.1),
                meerkat::WorkAdmissionKey::new(key).expect("a key"),
            )
            .await
            .expect("the member's offer to the host is admitted");
        assert!(
            matches!(offered, meerkat::WorkOrderOutcome::Committed { .. }),
            "{offered:?}"
        );
    }

    let pending = stdio(&host, PENDING, json!({ "role": "acceptor" })).await;
    let orders = result(&pending)["orders"]
        .as_array()
        .expect("the orders")
        .clone();
    assert_eq!(orders.len(), 2, "{pending}");
    let decide = |order: &Value, key: &str| {
        json!({
            "operation_key": key,
            "order_id": order["id"],
            "expected_version": order["version"],
        })
    };

    let accepted = stdio(&host, ACCEPT, decide(&orders[0], "host-accepts")).await;
    assert_eq!(result(&accepted)["outcome"], "committed", "{accepted}");
    let again = stdio(&host, ACCEPT, decide(&orders[0], "host-accepts")).await;
    assert_eq!(result(&again)["outcome"], "replayed", "{again}");
    let read = stdio(&host, ORDER, json!({ "order_id": orders[0]["id"] })).await;
    assert_eq!(result(&read)["state"], "accepted", "{read}");

    // The order was a TRANSFER of an item the liaison held: the door's accept
    // moved the item's claim. One holder afterwards, the host's principal;
    // the liaison holds the item no longer.
    assert_eq!(result(&read)["kind"], "transfer", "{read}");
    let item_id = result(&read)["subject"]["item"]["item_id"].clone();
    let held = stdio(&host, "meta/workgraph/get", json!({ "id": item_id })).await;
    let holder = &result(&held)["item"]["claim"]["owner"]["key"];
    let host_key = serde_json::to_value(WorkOwnerKey::principal("host").expect("the host's key"))
        .expect("the host's key in JSON");
    let liaison_key = serde_json::to_value(&liaison).expect("the liaison's key in JSON");
    assert_eq!(
        holder, &host_key,
        "the item's claim after the accept: {held}"
    );
    assert_ne!(
        holder, &liaison_key,
        "the item's claim after the accept: {held}"
    );
    // The offerer's own read of its order, in its seat: accepted.
    let order_id: meerkat::WorkOrderId =
        serde_json::from_value(orders[0]["id"].clone()).expect("the order's id");
    let offerers = as_the_liaison
        .get_order(&order_id)
        .await
        .expect("the offerer reads its order");
    assert_eq!(offerers.state, meerkat::WorkOrderState::Accepted);
    assert_eq!(offerers.kind, meerkat::WorkOrderKind::Transfer);

    // The method names the input's kind.
    let mut smuggled = decide(&orders[1], "host-smuggles");
    smuggled["kind"] = json!("accept");
    let refused = stdio(&host, DECLINE, smuggled).await;
    assert_eq!(error(&refused)["code"], -32602, "{refused}");

    let mut declined = decide(&orders[1], "host-declines");
    declined["reason"] = json!({ "note": "not the host's to do" });
    let declined = stdio(&host, DECLINE, declined).await;
    assert_eq!(result(&declined)["outcome"], "committed", "{declined}");
    let read = stdio(&host, ORDER, json!({ "order_id": orders[1]["id"] })).await;
    assert_eq!(result(&read)["state"], "declined", "{read}");

    let left = stdio(&host, PENDING, json!({ "role": "acceptor" })).await;
    assert!(
        result(&left)["orders"]
            .as_array()
            .expect("the orders")
            .is_empty(),
        "{left}"
    );
}

/// An order the host offered to the member `member` and the member
/// accepted in the seat it holds: the order's id, and the order's version
/// after the accept.
async fn accepted_by(
    host: &UnifiedRuntime,
    mob_id: &MobId,
    member: &str,
    title: &str,
) -> (Value, u64) {
    let facts = host.work_order_host_facts(host.mob_handle());
    let key = member_key(mob_id, member);
    let seat = facts
        .member_seat(&key)
        .await
        .seat()
        .expect("the member's seat");
    let item = item_the_host_holds(host, title).await;
    let offered = stdio(
        host,
        OFFER,
        offer_to(member, &item, &format!("offer-{member}")),
    )
    .await;
    assert_eq!(result(&offered)["outcome"], "committed", "{offered}");
    let orders = offered_by_the_host(host).await;
    let order = orders
        .iter()
        .find(|order| order["subject"].to_string().contains(&item.0.to_string()))
        .unwrap_or_else(|| panic!("the offer of {title} is pending: {orders:?}"));
    let order_id: meerkat::WorkOrderId =
        serde_json::from_value(order["id"].clone()).expect("the order's id");
    let accepted = host
        .workgraph_service()
        .expect("the WorkGraph service")
        .bound_to(WorkActor::mob_member(key, seat).expect("the member's actor"))
        .with_order_host_facts(facts)
        .order_input(
            meerkat::WorkOrderInputRequest::new(
                order_id,
                order["version"].as_u64().expect("the order's version"),
                meerkat::WorkOrderInput::accept(),
            ),
            meerkat::WorkAdmissionKey::new(format!("{member}-accepts")).expect("a key"),
        )
        .await
        .expect("the member accepts");
    assert!(
        matches!(accepted, meerkat::WorkOrderOutcome::Committed { .. }),
        "{accepted:?}"
    );
    let read = stdio(host, ORDER, json!({ "order_id": order["id"] })).await;
    let read = result(&read);
    assert_eq!(read["state"], "accepted", "{read}");
    (
        order["id"].clone(),
        read["version"].as_u64().expect("the order's version"),
    )
}

/// An accepted order whose holder's seat ended is ended by the host door,
/// and not before: while the holder sits in the seat the order pinned, a
/// sever is refused and writes nothing. Once the member was placed again,
/// the host knows that seat has ended; that is held across the commit, and
/// the order is severed.
#[tokio::test]
async fn the_host_door_severs_an_accepted_order_once_its_holder_was_placed_again() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    seated(&host, &mob_id, "clerk", BTreeMap::new()).await;
    let (order_id, version) = accepted_by(&host, &mob_id, "clerk", "an item for the clerk").await;
    let sever = |key: &str| {
        json!({
            "operation_key": key,
            "order_id": order_id,
            "expected_version": version,
        })
    };

    let early = stdio(&host, SEVER, sever("host-severs-early")).await;
    assert_eq!(
        error(&early)["data"]["kind"],
        "order_state_mismatch",
        "{early}"
    );
    let read = stdio(&host, ORDER, json!({ "order_id": order_id })).await;
    assert_eq!(result(&read)["state"], "accepted", "{read}");

    Box::pin(
        host.mob_handle()
            .respawn(meerkat_mob::AgentIdentity::from("clerk"), None),
    )
    .await
    .expect("the clerk is respawned");
    let severed = stdio(&host, SEVER, sever("host-severs")).await;
    assert_eq!(result(&severed)["outcome"], "committed", "{severed}");
    let read = stdio(&host, ORDER, json!({ "order_id": order_id })).await;
    assert_eq!(result(&read)["state"], "severed", "{read}");
}

/// The same for a holder that is gone with no successor: the mob has the
/// member's retirement on record, the host answers that the seat the order
/// pinned has ended and holds that across the commit, and the order is
/// severed. The retirement itself ended nothing: the retired member's claim
/// on the item stood until the sever released it.
#[tokio::test]
async fn the_host_door_severs_an_accepted_order_whose_holder_was_retired() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    seated(&host, &mob_id, "clerk", BTreeMap::new()).await;
    let (order_id, version) = accepted_by(&host, &mob_id, "clerk", "an item for the clerk").await;
    let key = member_key(&mob_id, "clerk");
    let facts = host.work_order_host_facts(host.mob_handle());

    Box::pin(
        host.mob_handle()
            .retire(meerkat_mob::AgentIdentity::from("clerk")),
    )
    .await
    .expect("the clerk is retired");
    for _ in 0..400 {
        if facts.member_seat(&key).await == WorkMemberSeatFact::NoSeat {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(
        facts.member_seat(&key).await == WorkMemberSeatFact::NoSeat,
        "the roster holds no clerk"
    );

    let ended = stdio(
        &host,
        SEVER,
        json!({
            "operation_key": "host-severs",
            "order_id": order_id,
            "expected_version": version,
        }),
    )
    .await;
    assert_eq!(result(&ended)["outcome"], "committed", "{ended}");
    let read = stdio(&host, ORDER, json!({ "order_id": order_id })).await;
    assert_eq!(result(&read)["state"], "severed", "{read}");
}

/// A declaration the launch carried marks no member: the declared member,
/// seated, takes no offer until the operator's apply in this load, and the
/// same offer under the same key is admitted after it. Every load of the
/// mob begins with no mark again, whatever was applied before it and
/// though the launch's declaration still stands: an offer after the load
/// is refused until the apply in that load.
#[tokio::test]
async fn a_launchs_declaration_marks_no_member_and_every_load_needs_its_own_apply() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    let declared = declaration(1, mob_id.as_str(), &[("to-clerk", "clerk")]);
    let taken = host
        .declare_work_order_exchange(
            crate::work_order_exchange::ExchangeDeclaration::from_toml(&declared)
                .expect("the declaration"),
        )
        .await
        .expect("the launch's declaration is applied");
    assert!(taken, "the launch's declaration is taken before any use");
    seated(&host, &mob_id, "clerk", BTreeMap::new()).await;

    let read = stdio(&host, GET, json!({})).await;
    let read = result(&read);
    assert_eq!(read["launch"], "applied", "{read}");
    let clerk = member_row(read, "clerk");
    assert_eq!(clerk["standing"], "not_pinned", "{clerk}");
    assert_eq!(clerk["reason"], "no_apply_in_this_load", "{clerk}");

    // No apply was made in this load: the launch's declaration admits
    // nothing to the declared member.
    let item = item_the_host_holds(&host, "an item for the clerk").await;
    let closed = stdio(&host, OFFER, offer_to("clerk", &item, "offer-first")).await;
    assert_eq!(
        error(&closed)["data"]["kind"],
        "authority_not_live",
        "{closed}"
    );
    let read = stdio(&host, GET, json!({})).await;
    assert_eq!(
        member_row(result(&read), "clerk")["standing"],
        "not_pinned",
        "the refused offer marked nobody: {read}"
    );

    // The operator's apply in this load, then the same offer.
    let applied = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    assert_eq!(
        member_row(result(&applied), "clerk")["standing"],
        "pinned",
        "{applied}"
    );
    let admitted = stdio(&host, OFFER, offer_to("clerk", &item, "offer-first")).await;
    assert_eq!(result(&admitted)["outcome"], "committed", "{admitted}");

    // The mob is loaded again: no mark is carried over.
    host.work_order_host()
        .exchange()
        .await
        .expect("the exchange")
        .mob_loaded(mob_id.as_str());
    let read = stdio(&host, GET, json!({})).await;
    let read = result(&read);
    assert_eq!(read["launch"], "applied", "{read}");
    let clerk = member_row(read, "clerk");
    assert_eq!(clerk["standing"], "not_pinned", "{clerk}");
    assert_eq!(clerk["reason"], "no_apply_in_this_load", "{clerk}");
    let another = item_the_host_holds(&host, "another item for the clerk").await;
    let closed = stdio(&host, OFFER, offer_to("clerk", &another, "offer-second")).await;
    assert_eq!(
        error(&closed)["data"]["kind"],
        "authority_not_live",
        "{closed}"
    );
    let applied = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    assert_eq!(
        member_row(result(&applied), "clerk")["standing"],
        "pinned",
        "{applied}"
    );
    let admitted = stdio(&host, OFFER, offer_to("clerk", &another, "offer-second")).await;
    assert_eq!(result(&admitted)["outcome"], "committed", "{admitted}");
}

/// The host's hold of a commit hands every member placement to the mob's
/// own hold, which reads it again from what the answer was made from (a
/// retirement that started, a runtime no longer live, a member placed
/// again). This host calls the roster's guard nowhere itself: a placement
/// held by the roster's generation alone would commit for a member the mob
/// already answers no seat for.
#[test]
fn the_hosts_hold_hands_every_member_placement_to_the_mobs_own_hold() {
    let source = include_str!("work_order_exchange_host.rs");
    assert!(
        source.contains(".commit_while_member_answers(&placements, commit)"),
        "the host's hold calls the mob's own hold with the placements"
    );
    for guard in [
        "while_member_generation(",
        "while_member_generation_known_ended(",
    ] {
        assert!(
            !source.contains(guard),
            "the host's answers call the roster's guard `{guard}` themselves"
        );
    }
}

/// The designation of an acceptor also reads its sequence form: the door
/// decides "no order crosses mobs here" on the parsed value for that
/// reason, never on a key of the request.
#[test]
fn an_acceptors_designation_also_reads_its_sequence_form() {
    let parsed: Result<WorkOrderDesignation, _> =
        serde_json::from_value(json!(["counterpart", "pair-1", "clerk"]));
    assert!(
        parsed
            .as_ref()
            .is_ok_and(|designation| !designation.is_local()),
        "{parsed:?}"
    );
}

/// What the host answers of a seat's end, asked directly: "ended" only
/// where the mob knows the seat was held and has ended (a later generation
/// is placed, a retirement is on record, the mob was made again), "stands"
/// where the mob holds the member there, and "cannot tell" for everything
/// else: a generation the member was never placed in, a name the mob never
/// placed, a member of another mob, a key that is no member's.
#[tokio::test]
async fn the_host_says_a_seat_ended_only_where_the_mob_knows_it() {
    use meerkat::WorkSeatEndFact;
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    seated(&host, &mob_id, "clerk", BTreeMap::new()).await;
    let facts = host.work_order_host_facts(host.mob_handle());
    let key = member_key(&mob_id, "clerk");
    let first = facts
        .member_seat(&key)
        .await
        .seat()
        .expect("the clerk's seat");

    assert_eq!(facts.seat_end(&key, first).await, WorkSeatEndFact::Stands);
    let never_held = WorkMemberSeat::new(first.mob_incarnation, first.member_generation + 1);
    assert_eq!(
        facts.seat_end(&key, never_held).await,
        WorkSeatEndFact::CannotTell,
        "a generation the member was never placed in"
    );
    assert_eq!(
        facts.seat_end(&member_key(&mob_id, "nobody"), first).await,
        WorkSeatEndFact::CannotTell,
        "a name the mob never placed"
    );
    assert_eq!(
        facts
            .seat_end(&member_key(&MobId::from("elsewhere"), "clerk"), first)
            .await,
        WorkSeatEndFact::CannotTell,
        "a member of a mob these answers are not for"
    );
    assert_eq!(
        facts
            .seat_end(&WorkOwnerKey::principal("host").expect("a key"), first)
            .await,
        WorkSeatEndFact::CannotTell,
        "a key that is no member's"
    );

    let made_again = WorkMemberSeat::new(
        meerkat_core::service::MobIncarnationId::mint(),
        first.member_generation,
    );
    assert_eq!(
        facts.seat_end(&key, made_again).await,
        WorkSeatEndFact::Ended,
        "a seat of another incarnation of the loaded mob"
    );

    // Placed again: a later generation, so the first seat has ended.
    Box::pin(
        host.mob_handle()
            .respawn(meerkat_mob::AgentIdentity::from("clerk"), None),
    )
    .await
    .expect("the clerk is respawned");
    let second = facts
        .member_seat(&key)
        .await
        .seat()
        .expect("the successor's seat");
    assert_eq!(facts.seat_end(&key, first).await, WorkSeatEndFact::Ended);
    assert_eq!(facts.seat_end(&key, second).await, WorkSeatEndFact::Stands);

    // Retired with no successor: the retirement is on the mob's record.
    Box::pin(
        host.mob_handle()
            .retire(meerkat_mob::AgentIdentity::from("clerk")),
    )
    .await
    .expect("the clerk is retired");
    for _ in 0..400 {
        if facts.seat_end(&key, second).await == WorkSeatEndFact::Ended {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_eq!(facts.seat_end(&key, second).await, WorkSeatEndFact::Ended);
    assert_eq!(
        facts.seat_end(&key, first).await,
        WorkSeatEndFact::Ended,
        "the earlier seat stays ended"
    );
    let above = WorkMemberSeat::new(second.mob_incarnation, second.member_generation + 1);
    assert_eq!(
        facts.seat_end(&key, above).await,
        WorkSeatEndFact::CannotTell,
        "a generation above every one the member was placed in"
    );
}

/// The host door's caller is an operator of the host: it reads ONE order it
/// is no party of by its id, and ends it where the host knows the holder's
/// seat has ended. Its own lists hold nothing it is no party of (the list
/// of every order is another read, which says `all`), and it ends nothing
/// while the holder sits in its seat.
#[tokio::test]
async fn the_host_door_reads_and_ends_an_order_between_two_members_as_an_operator() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    seated(&host, &mob_id, "liaison", BTreeMap::new()).await;
    seated(&host, &mob_id, "clerk", BTreeMap::new()).await;
    let facts = host.work_order_host_facts(host.mob_handle());
    let liaison = member_key(&mob_id, "liaison");
    let clerk = member_key(&mob_id, "clerk");
    let liaison_seat = facts
        .member_seat(&liaison)
        .await
        .seat()
        .expect("the liaison's seat");
    let clerk_seat = facts
        .member_seat(&clerk)
        .await
        .seat()
        .expect("the clerk's seat");
    let service = host.workgraph_service().expect("the WorkGraph service");
    let as_member = |key: &WorkOwnerKey, seat: WorkMemberSeat| {
        service
            .clone()
            .bound_to(WorkActor::mob_member(key.clone(), seat).expect("the member's actor"))
            .with_order_host_facts(Arc::clone(&facts))
    };
    let admission = |text: &str| meerkat::WorkAdmissionKey::new(text).expect("a key");

    // An order between two members: the host door's caller is no party.
    let item = item_held_by(&host, "an item the liaison hands on", liaison.clone()).await;
    let offered = as_member(&liaison, liaison_seat)
        .offer_order(
            OfferWorkOrderRequest::transfer(
                WorkOrderDesignation::local(clerk.clone()),
                item.0.clone(),
                item.1,
            ),
            admission("liaison-offers"),
        )
        .await
        .expect("the colleague's offer is admitted");
    assert!(
        matches!(offered, meerkat::WorkOrderOutcome::Committed { .. }),
        "{offered:?}"
    );
    let mut pending = meerkat::WorkOrderFilter::default();
    pending.mine = Some(meerkat::WorkOrderRole::Acceptor);
    pending.states = [meerkat::WorkOrderState::Offered].into_iter().collect();
    let (for_the_clerk, _) = as_member(&clerk, clerk_seat)
        .orders_page(pending)
        .await
        .expect("the clerk's pending orders");
    let order = for_the_clerk.first().expect("the offer is pending");
    let order_id = serde_json::to_value(&order.id).expect("the order's id");
    let accepted = as_member(&clerk, clerk_seat)
        .order_input(
            meerkat::WorkOrderInputRequest::new(
                order.id.clone(),
                order.version,
                meerkat::WorkOrderInput::accept(),
            ),
            admission("clerk-accepts"),
        )
        .await
        .expect("the clerk takes it");
    assert!(
        matches!(accepted, meerkat::WorkOrderOutcome::Committed { .. }),
        "{accepted:?}"
    );

    // The operator's own lists hold nothing it is no party of, in either part.
    for role in ["offerer", "acceptor"] {
        let listed = stdio(&host, LIST, json!({ "mine": role })).await;
        assert_eq!(result(&listed)["orders"], json!([]), "{role}: {listed}");
    }
    // An id no order has reads as nothing, for an operator too.
    let unknown = serde_json::to_value(meerkat::WorkOrderId::generated()).expect("an id");
    let missing = stdio(&host, ORDER, json!({ "order_id": unknown })).await;
    assert_eq!(
        error(&missing)["data"]["kind"],
        "order_not_found",
        "{missing}"
    );
    // It reads the one order by its id.
    let read = stdio(&host, ORDER, json!({ "order_id": order_id })).await;
    let read = result(&read);
    assert_eq!(read["state"], "accepted", "{read}");
    let version = read["version"].as_u64().expect("the order's version");
    let sever = |key: &str| {
        json!({
            "operation_key": key,
            "order_id": order_id,
            "expected_version": version,
        })
    };

    // A version other than the one read is refused, whoever asks.
    let stale = stdio(
        &host,
        SEVER,
        json!({
            "operation_key": "operator-severs-stale",
            "order_id": order_id,
            "expected_version": version - 1,
        }),
    )
    .await;
    assert_eq!(
        error(&stale)["data"]["kind"],
        "stale_order_version",
        "{stale}"
    );

    let early = stdio(&host, SEVER, sever("operator-severs-early")).await;
    assert_eq!(
        error(&early)["data"]["kind"],
        "order_state_mismatch",
        "{early}"
    );

    Box::pin(
        host.mob_handle()
            .respawn(meerkat_mob::AgentIdentity::from("clerk"), None),
    )
    .await
    .expect("the clerk is respawned");
    let severed = stdio(&host, SEVER, sever("operator-severs")).await;
    assert_eq!(result(&severed)["outcome"], "committed", "{severed}");
    let read = stdio(&host, ORDER, json!({ "order_id": order_id })).await;
    assert_eq!(result(&read)["state"], "severed", "{read}");
}

/// A host of one mob whose WorkGraph is kept in SQLite under `temp`, with
/// its mob's id.
async fn host_over_sqlite(temp: &tempfile::TempDir) -> (UnifiedRuntime, MobId) {
    let definition = definition("orders");
    let store =
        meerkat::SqliteWorkGraphStore::open(temp.path().join("workgraph-orders-row.sqlite3"))
            .expect("the SQLite WorkGraph store");
    let workgraph =
        crate::workgraph_wiring::scoped_workgraph_service(Arc::new(store), definition.id.as_str());
    let host = launch_over(temp, definition, Arc::new(ItemWriter), workgraph).await;
    let mob_id = host.mob_handle().mob_id().clone();
    (host, mob_id)
}

/// A host whose WorkGraph is SQLite keeps orders: an offer through the door
/// is admitted inside the host's hold, the member accepts it, and the
/// offerer reads it back.
#[tokio::test]
async fn a_host_whose_workgraph_is_sqlite_keeps_work_orders() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host_over_sqlite(&temp).await;
    seated(&host, &mob_id, "clerk", BTreeMap::new()).await;
    let (order_id, _version) = accepted_by(&host, &mob_id, "clerk", "an item for the clerk").await;
    let read = stdio(&host, ORDER, json!({ "order_id": order_id })).await;
    assert_eq!(result(&read)["state"], "accepted", "{read}");
}

/// `meta/capabilities` on the host door says whether this gateway serves
/// work orders for the mob and whether its launch carries the applied
/// exchange declaration: the nine order methods and the two exchange
/// methods are listed, the work orders feature is named, and the launch
/// feature is named only while the launch's declaration stands (an apply of
/// another revision at run time ends it).
#[tokio::test]
async fn the_host_door_names_work_orders_and_a_standing_launch_declaration() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (plain, _plain_mob) = host(&temp).await;
    async fn named(host: &UnifiedRuntime, list: &str) -> Vec<String> {
        let capabilities = stdio(host, "meta/capabilities", json!({})).await;
        result(&capabilities)[list]
            .as_array()
            .expect("a list of names")
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect()
    }
    let has = |names: &[String], name: &str| names.iter().any(|listed| listed == name);

    let methods = named(&plain, "methods").await;
    for method in [
        "meta/workgraph/orders/get",
        "meta/workgraph/orders/list",
        "meta/workgraph/orders/pending",
        OFFER,
        WITHDRAW,
        ACCEPT,
        DECLINE,
        "meta/workgraph/orders/close",
        SEVER,
        GET,
        APPLY,
    ] {
        assert!(has(&methods, method), "{method} is listed: {methods:?}");
    }
    let features = named(&plain, "feature_capabilities").await;
    assert!(has(&features, "work_orders.v1"), "{features:?}");
    assert!(
        !has(&features, "work_orders.launch_declaration.v1"),
        "the launch carried none: {features:?}"
    );

    // Another host, whose launch carries the declaration.
    let other_temp = tempfile::tempdir().expect("a state directory");
    let (other, other_mob) = host(&other_temp).await;
    let declared = declaration(1, other_mob.as_str(), &[("to-clerk", "clerk")]);
    other
        .declare_work_order_exchange(
            crate::work_order_exchange::ExchangeDeclaration::from_toml(&declared)
                .expect("the declaration"),
        )
        .await
        .expect("the launch's declaration is applied");
    let features = named(&other, "feature_capabilities").await;
    assert!(
        has(&features, "work_orders.launch_declaration.v1"),
        "{features:?}"
    );
    // An apply of another revision at run time: the operator's later word
    // rules, and the launch's declaration stands no more.
    let newer = declaration(2, other_mob.as_str(), &[("to-clerk", "clerk")]);
    let applied = stdio(&other, APPLY, json!({ "declaration": newer })).await;
    assert_eq!(result(&applied)["outcome"], "applied", "{applied}");
    let features = named(&other, "feature_capabilities").await;
    assert!(
        !has(&features, "work_orders.launch_declaration.v1"),
        "{features:?}"
    );
}

/// A model that makes the tool calls a row queued, one for each step. In a
/// session that was sent a step's marker it makes that step's call, once,
/// and it keeps the result of that call as it was shown it: the result of
/// that one call, not the session's other messages. It answers every other
/// request with text.
#[derive(Default)]
struct StepCaller {
    /// The calls not made yet, by step: the tool and its arguments.
    queued: std::sync::Mutex<BTreeMap<String, (String, Value)>>,
    /// The steps whose call was made.
    made: std::sync::Mutex<std::collections::BTreeSet<String>>,
    /// The result of a step's call as the model was shown it, by step.
    shown: std::sync::Mutex<BTreeMap<String, String>>,
}

impl StepCaller {
    /// The text that has the model make the call of `step`.
    fn marker(step: &str) -> String {
        format!("work-order-step-{step}-end")
    }

    /// The id of the call the model makes for `step`.
    fn call_id(step: &str) -> String {
        format!("call-{}", Self::marker(step))
    }

    fn queue(&self, step: &str, tool: &str, args: Value) {
        self.queued
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(step.to_string(), (tool.to_string(), args));
    }

    fn shown(&self, step: &str) -> Option<String> {
        self.shown
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(step)
            .cloned()
    }
}

#[async_trait::async_trait]
impl meerkat_client::LlmClient for StepCaller {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a meerkat_client::LlmRequest,
    ) -> meerkat_client::types::LlmStream<'a> {
        let sent = format!("{:?}", request.messages);
        let call = {
            let mut queued = self
                .queued
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut made = self
                .made
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut shown = self
                .shown
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for step in made.iter() {
                if shown.contains_key(step) {
                    continue;
                }
                let call = Self::call_id(step);
                let answer = request.messages.iter().find_map(|message| match message {
                    meerkat_core::Message::ToolResults { results, .. } => results
                        .iter()
                        .find(|result| result.tool_use_id == call)
                        .map(|result| format!("{result:?}")),
                    _ => None,
                });
                if let Some(answer) = answer {
                    shown.insert(step.clone(), answer);
                }
            }
            let next = queued
                .keys()
                .find(|step| {
                    sent.contains(&Self::marker(step)) && !sent.contains(&Self::call_id(step))
                })
                .cloned();
            next.and_then(|step| {
                let (tool, args) = queued.remove(&step)?;
                made.insert(step.clone());
                Some((Self::call_id(&step), tool, args))
            })
        };
        let (first, stop_reason) = match call {
            Some((id, name, args)) => (
                meerkat_client::LlmEvent::ToolCallComplete {
                    id,
                    name,
                    args,
                    meta: None,
                },
                meerkat_core::StopReason::ToolUse,
            ),
            None => (
                meerkat_client::LlmEvent::TextDelta {
                    delta: "ok".to_string(),
                    meta: None,
                },
                meerkat_core::StopReason::EndTurn,
            ),
        };
        let events = vec![
            Ok(first),
            Ok(crate::mob_handle_runtime::test_llm_usage::usage_event(
                request,
                meerkat_core::Provider::OpenAI,
            )),
            Ok(meerkat_client::LlmEvent::Done {
                outcome: meerkat_client::LlmDoneOutcome::success(stop_reason),
            }),
        ];
        Box::pin(futures::stream::iter(events))
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::OpenAI
    }

    async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
        Ok(())
    }
}

/// A host of one mob whose members' model is `model`, over a WorkGraph
/// store in memory, with its mob's id.
async fn host_whose_members_call(
    temp: &tempfile::TempDir,
    model: &Arc<StepCaller>,
) -> (UnifiedRuntime, MobId) {
    let definition = definition("orders");
    let workgraph = crate::workgraph_wiring::scoped_workgraph_service(
        Arc::new(MemoryWorkGraphStore::new()),
        definition.id.as_str(),
    );
    let members_model: Arc<dyn meerkat_client::LlmClient> = Arc::clone(model) as _;
    let host = launch_over(temp, definition, members_model, workgraph).await;
    let mob_id = host.mob_handle().mob_id().clone();
    (host, mob_id)
}

/// Wait for the result of the call of `step`, as the model was shown it.
async fn shown_after(model: &StepCaller, step: &str) -> String {
    for _ in 0..600 {
        if let Some(shown) = model.shown(step) {
            return shown;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("the call of the step {step} was not answered within a minute");
}

/// Have the seated member `member` make the call of `tool` with `args`
/// through its own tools: the call is queued under `step`, the member is
/// given the step's marker as an internal turn (its mob's own work, written
/// to its pending turn: the members of these rows run autonomously, so no
/// tracked turn is theirs and no external send reaches them), and what the
/// model was shown after the call is answered.
async fn the_member_calls(
    host: &UnifiedRuntime,
    model: &StepCaller,
    member: &str,
    step: &str,
    tool: &str,
    args: Value,
) -> String {
    let launch_mob = host.mob_handle().mob_id().clone();
    the_member_of_calls(host, &launch_mob, model, member, step, tool, args).await
}

/// [`the_member_calls`], for the member `member` of the mob `mob_id` of
/// the host.
async fn the_member_of_calls(
    host: &UnifiedRuntime,
    mob_id: &MobId,
    model: &StepCaller,
    member: &str,
    step: &str,
    tool: &str,
    args: Value,
) -> String {
    model.queue(step, tool, args);
    let (mob, _, _) = graph_of(host, mob_id).await;
    let seat = mob
        .member(&meerkat_mob::AgentIdentity::from(member))
        .await
        .unwrap_or_else(|error| panic!("the {member} is a member of the mob: {error}"));
    let given = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        seat.internal_turn(StepCaller::marker(step)),
    )
    .await
    .expect("the member is given its turn within half a minute");
    assert!(
        given.is_ok(),
        "the {member} is given the step {step}: {:?}",
        given.as_ref().err()
    );
    shown_after(model, step).await
}

/// The arguments of a member's `workgraph_order_offer` of the item `item`
/// to the member `to` of its mob, under `key`: Core's request for a
/// transfer and the caller's key.
fn tool_offer(mob_id: &MobId, to: &str, item: &(WorkItemId, u64), key: &str) -> Value {
    let request = OfferWorkOrderRequest::transfer(
        WorkOrderDesignation::local(member_key(mob_id, to)),
        item.0.clone(),
        item.1,
    );
    let mut args = serde_json::to_value(&request).expect("the request in JSON");
    let object = args.as_object_mut().expect("an object");
    // The tool's arguments are the request's members a caller states: the
    // protocol is the service's to set.
    object.remove("protocol");
    object.insert("input_key".to_string(), json!(key));
    args
}

/// The orders still offered to the member `member`, read on the service
/// bound to it in its seat: each order's id in JSON and its version.
async fn offered_to(host: &UnifiedRuntime, mob_id: &MobId, member: &str) -> Vec<(Value, u64)> {
    let facts = host.work_order_host_facts(host.mob_handle());
    let key = member_key(mob_id, member);
    let seat = facts
        .member_seat(&key)
        .await
        .seat()
        .expect("the member's seat");
    let mut pending = meerkat::WorkOrderFilter::default();
    pending.mine = Some(meerkat::WorkOrderRole::Acceptor);
    pending.states = [meerkat::WorkOrderState::Offered].into_iter().collect();
    let (orders, _) = host
        .workgraph_service()
        .expect("the WorkGraph service")
        .bound_to(WorkActor::mob_member(key, seat).expect("the member's actor"))
        .with_order_host_facts(facts)
        .orders_page(pending)
        .await
        .expect("the member's pending orders");
    orders
        .iter()
        .map(|order| {
            (
                serde_json::to_value(&order.id).expect("the order's id"),
                order.version,
            )
        })
        .collect()
}

/// The state and version of the order `order_id`, read by the host door's
/// caller as an operator.
async fn order_now(host: &UnifiedRuntime, order_id: &Value) -> (String, u64) {
    let read = stdio(host, ORDER, json!({ "order_id": order_id })).await;
    let read = result(&read);
    (
        read["state"].as_str().expect("the state").to_string(),
        read["version"].as_u64().expect("the version"),
    )
}

/// A member offers work to a colleague through its own tool, and the
/// colleague finds it, accepts it and reads it through its own: no door
/// speaks for either. The offer stands on the offerer's seat and on the
/// acceptor's seat and apply as the launch's answers give them; the accept
/// on the acceptor's own seat.
#[tokio::test]
async fn a_member_offers_work_through_its_own_tool_and_a_colleague_accepts_through_its_own() {
    let temp = tempfile::tempdir().expect("a state directory");
    let model = Arc::new(StepCaller::default());
    let (host, mob_id) = host_whose_members_call(&temp, &model).await;
    seated(&host, &mob_id, "clerk", BTreeMap::new()).await;
    let liaison = member_key(&mob_id, "liaison");
    let item = item_held_by(&host, "an item the liaison hands on", liaison).await;

    // The liaison is seated with the message that has it make its offer.
    model.queue(
        "offer",
        "workgraph_order_offer",
        tool_offer(&mob_id, "clerk", &item, "liaison-offers"),
    );
    let seated_liaison = {
        let mob = host
            .resolve_mob(Some(&mob_id))
            .await
            .expect("the mob of the host resolves");
        Box::pin(
            mob.spawn(
                meerkat_mob::SpawnMemberSpec::new("worker", "liaison")
                    .with_initial_message(StepCaller::marker("offer")),
            ),
        )
        .await
    };
    assert!(
        seated_liaison.is_ok(),
        "the liaison is seated: {:?}",
        seated_liaison.as_ref().err()
    );
    let offered = shown_after(&model, "offer").await;
    assert!(offered.contains("committed"), "the offer: {offered}");

    let orders = offered_to(&host, &mob_id, "clerk").await;
    assert_eq!(orders.len(), 1, "{orders:?}");
    let (order_id, version) = orders[0].clone();
    let id_text = order_id.as_str().expect("the id's text").to_string();

    let pending = the_member_calls(
        &host,
        &model,
        "clerk",
        "pending",
        "workgraph_order_pending",
        json!({}),
    )
    .await;
    assert!(pending.contains(&id_text), "the clerk's pending: {pending}");
    let accepted = the_member_calls(
        &host,
        &model,
        "clerk",
        "accept",
        "workgraph_order_accept",
        json!({
            "order_id": order_id,
            "expected_version": version,
            "input_key": "clerk-accepts",
        }),
    )
    .await;
    assert!(accepted.contains("committed"), "the accept: {accepted}");
    let (state, _) = order_now(&host, &order_id).await;
    assert_eq!(state, "accepted");

    // The order is a TRANSFER of an item the liaison held: the accept moved
    // the item's claim. The item has one holder afterwards, the clerk, and
    // the liaison holds it no longer.
    let held = stdio(&host, "meta/workgraph/get", json!({ "id": item.0 })).await;
    let held = result(&held);
    let holder = &held["item"]["claim"]["owner"]["key"];
    let clerk = serde_json::to_value(member_key(&mob_id, "clerk")).expect("the clerk's key");
    let liaison = serde_json::to_value(member_key(&mob_id, "liaison")).expect("the liaison's key");
    assert_eq!(holder, &clerk, "the item's claim after the accept: {held}");
    assert_ne!(
        holder, &liaison,
        "the item's claim after the accept: {held}"
    );
    assert!(
        held["item"]["revision"].as_u64() > Some(item.1),
        "the accept moved the item: {held}"
    );

    // The offerer's own read of its order, through its own tool: a transfer,
    // accepted.
    let offerers = the_member_calls(
        &host,
        &model,
        "liaison",
        "offerer-reads",
        "workgraph_order_get",
        json!({ "order_id": order_id }),
    )
    .await;
    assert!(
        offerers.contains(&id_text)
            && offerers.contains("transfer")
            && offerers.contains("accepted"),
        "the liaison's read of its order: {offerers}"
    );

    let read = the_member_calls(
        &host,
        &model,
        "clerk",
        "get",
        "workgraph_order_get",
        json!({ "order_id": order_id }),
    )
    .await;
    assert!(
        read.contains(&id_text) && read.contains("accepted"),
        "the clerk's read: {read}"
    );
    let listed = the_member_calls(
        &host,
        &model,
        "liaison",
        "list",
        "workgraph_order_list",
        json!({}),
    )
    .await;
    assert!(listed.contains(&id_text), "the liaison's list: {listed}");
}

/// The other acts of a member's own tools: the acceptor declines one
/// order, the offerer withdraws another, and the holder closes a third it
/// accepted.
#[tokio::test]
async fn members_decline_withdraw_and_close_through_their_own_tools() {
    let temp = tempfile::tempdir().expect("a state directory");
    let model = Arc::new(StepCaller::default());
    let (host, mob_id) = host_whose_members_call(&temp, &model).await;
    seated(&host, &mob_id, "clerk", BTreeMap::new()).await;
    seated(&host, &mob_id, "liaison", BTreeMap::new()).await;
    let liaison = member_key(&mob_id, "liaison");

    let mut ids = Vec::new();
    for n in ["one", "two", "three"] {
        let item = item_held_by(&host, &format!("item {n} of the liaison"), liaison.clone()).await;
        let before: Vec<Value> = offered_to(&host, &mob_id, "clerk")
            .await
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        let offered = the_member_calls(
            &host,
            &model,
            "liaison",
            &format!("offer-{n}"),
            "workgraph_order_offer",
            tool_offer(&mob_id, "clerk", &item, &format!("liaison-offers-{n}")),
        )
        .await;
        assert!(offered.contains("committed"), "the offer {n}: {offered}");
        let new = offered_to(&host, &mob_id, "clerk")
            .await
            .into_iter()
            .find(|(id, _)| !before.contains(id))
            .unwrap_or_else(|| panic!("the offer {n} is pending for the clerk"));
        ids.push(new);
    }
    let (declined_id, declined_version) = ids[0].clone();
    let (withdrawn_id, withdrawn_version) = ids[1].clone();
    let (closed_id, closed_version) = ids[2].clone();

    let declined = the_member_calls(
        &host,
        &model,
        "clerk",
        "decline",
        "workgraph_order_decline",
        json!({
            "order_id": declined_id,
            "expected_version": declined_version,
            "reason": { "note": "not the clerk's to do" },
            "input_key": "clerk-declines",
        }),
    )
    .await;
    assert!(declined.contains("committed"), "the decline: {declined}");
    assert_eq!(order_now(&host, &declined_id).await.0, "declined");

    let withdrawn = the_member_calls(
        &host,
        &model,
        "liaison",
        "withdraw",
        "workgraph_order_withdraw",
        json!({
            "order_id": withdrawn_id,
            "expected_version": withdrawn_version,
            "input_key": "liaison-withdraws",
        }),
    )
    .await;
    assert!(
        withdrawn.contains("committed"),
        "the withdrawal: {withdrawn}"
    );
    assert_eq!(order_now(&host, &withdrawn_id).await.0, "withdrawn");

    let accepted = the_member_calls(
        &host,
        &model,
        "clerk",
        "accept-three",
        "workgraph_order_accept",
        json!({
            "order_id": closed_id,
            "expected_version": closed_version,
            "input_key": "clerk-accepts-three",
        }),
    )
    .await;
    assert!(accepted.contains("committed"), "the accept: {accepted}");
    let (state, version) = order_now(&host, &closed_id).await;
    assert_eq!(state, "accepted");
    let closed = the_member_calls(
        &host,
        &model,
        "clerk",
        "close",
        "workgraph_order_close",
        json!({
            "order_id": closed_id,
            "expected_version": version,
            "outcome": "cancelled",
            "reason": { "note": "the work is no longer wanted" },
            "input_key": "clerk-closes",
        }),
    )
    .await;
    assert!(closed.contains("committed"), "the closure: {closed}");
    assert_eq!(order_now(&host, &closed_id).await.0, "closed");

    // How the work's outcome reaches the offerer: nothing is sent to it. It
    // reads its order, through its own tool, and finds the closure there.
    let closed_text = closed_id.as_str().expect("the id's text").to_string();
    let outcome = the_member_calls(
        &host,
        &model,
        "liaison",
        "offerer-reads-the-closure",
        "workgraph_order_get",
        json!({ "order_id": closed_id }),
    )
    .await;
    assert!(
        outcome.contains(&closed_text)
            && outcome.contains("closed")
            && outcome.contains("cancelled"),
        "the liaison's read of the closed order: {outcome}"
    );
}

/// The later result of ordered work. The holder of a transferred item adds
/// evidence to the item and closes the order as completed, both through
/// its own tools. Nothing is sent to the offerer: it reads its order
/// through its own tool and finds the same order, closed, with the outcome
/// and the evidence the closure is bound to.
#[tokio::test]
async fn a_holder_closes_a_transfer_as_completed_with_evidence_and_the_offerer_reads_it() {
    let temp = tempfile::tempdir().expect("a state directory");
    let model = Arc::new(StepCaller::default());
    let (host, mob_id) = host_whose_members_call(&temp, &model).await;
    seated(&host, &mob_id, "clerk", BTreeMap::new()).await;
    seated(&host, &mob_id, "liaison", BTreeMap::new()).await;
    let item = item_held_by(
        &host,
        "an item the liaison hands on",
        member_key(&mob_id, "liaison"),
    )
    .await;
    let offered = the_member_calls(
        &host,
        &model,
        "liaison",
        "offer",
        "workgraph_order_offer",
        tool_offer(&mob_id, "clerk", &item, "liaison-offers"),
    )
    .await;
    assert!(offered.contains("committed"), "the offer: {offered}");
    let orders = offered_to(&host, &mob_id, "clerk").await;
    let (order_id, version) = orders.first().expect("the offer is pending").clone();
    let id_text = order_id.as_str().expect("the id's text").to_string();
    let accepted = the_member_calls(
        &host,
        &model,
        "clerk",
        "accept",
        "workgraph_order_accept",
        json!({
            "order_id": order_id,
            "expected_version": version,
            "input_key": "clerk-accepts",
        }),
    )
    .await;
    assert!(accepted.contains("committed"), "the accept: {accepted}");
    let (state, version) = order_now(&host, &order_id).await;
    assert_eq!(state, "accepted");

    // The holder does the work: evidence on the item it holds now.
    let held = stdio(&host, "meta/workgraph/get", json!({ "id": item.0 })).await;
    let revision = result(&held)["item"]["revision"]
        .as_u64()
        .expect("the item's revision");
    let evidenced = the_member_calls(
        &host,
        &model,
        "clerk",
        "evidence",
        "workgraph_add_evidence",
        json!({
            "id": item.0,
            "expected_revision": revision,
            "evidence": { "kind": "finding", "id": "finding-1", "summary": "the work's result" },
        }),
    )
    .await;
    assert!(
        evidenced.contains("finding-1") && evidenced.contains("is_error: false"),
        "the evidence: {evidenced}"
    );

    // A completed closure is bound to that evidence.
    let closed = the_member_calls(
        &host,
        &model,
        "clerk",
        "close",
        "workgraph_order_close",
        json!({
            "order_id": order_id,
            "expected_version": version,
            "outcome": "completed",
            "evidence_ids": ["finding-1"],
            "input_key": "clerk-closes",
        }),
    )
    .await;
    assert!(closed.contains("committed"), "the closure: {closed}");
    assert_eq!(order_now(&host, &order_id).await.0, "closed");
    let done = stdio(&host, "meta/workgraph/get", json!({ "id": item.0 })).await;
    assert_eq!(result(&done)["item"]["status"], "completed", "{done}");

    // The offerer's own read, through its own tool: the same order, closed,
    // completed, with the evidence.
    let outcome = the_member_calls(
        &host,
        &model,
        "liaison",
        "offerer-reads-the-closure",
        "workgraph_order_get",
        json!({ "order_id": order_id }),
    )
    .await;
    assert!(
        outcome.contains(&id_text)
            && outcome.contains("closed")
            && outcome.contains("completed")
            && outcome.contains("finding-1"),
        "the liaison's read of the closed order: {outcome}"
    );
}

/// A member that is no declared offerer of a pair offers nothing under
/// it. A member of a mob that is not the pair's offering mob names the
/// pair through its own tool: Core asks the host at which generation the
/// row admits that use, the host names none, and the offer is Core's one
/// refusal with no order written. (The door refuses the same request by
/// its shape.)
#[tokio::test]
async fn a_member_that_offers_to_the_counterpart_of_an_exchange_is_refused_and_nothing_is_written()
{
    let temp = tempfile::tempdir().expect("a state directory");
    let model = Arc::new(StepCaller::default());
    let (host, mob_id) = host_whose_members_call(&temp, &model).await;
    seated(&host, &mob_id, "clerk", BTreeMap::new()).await;
    seated(&host, &mob_id, "liaison", BTreeMap::new()).await;
    let declared = declaration(1, mob_id.as_str(), &[("to-clerk", "clerk")]);
    let applied = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    assert_eq!(result(&applied)["outcome"], "applied", "{applied}");

    let refused = the_member_calls(
        &host,
        &model,
        "liaison",
        "offer-across",
        "workgraph_order_offer",
        json!({
            "kind": "assign",
            "acceptor": { "kind": "counterpart", "exchange": "to-clerk", "party_ref": "clerk" },
            "subject": { "proposed": { "title": "work for the other side" } },
            "input_key": "liaison-offers-across",
        }),
    )
    .await;
    assert!(
        refused.contains("authority_not_live") && refused.contains("is_error: true"),
        "the offer across: {refused}"
    );

    // Nothing was written: the liaison is a party of no order.
    let facts = host.work_order_host_facts(host.mob_handle());
    let key = member_key(&mob_id, "liaison");
    let seat = facts
        .member_seat(&key)
        .await
        .seat()
        .expect("the liaison's seat");
    let (orders, _) = host
        .workgraph_service()
        .expect("the WorkGraph service")
        .bound_to(WorkActor::mob_member(key, seat).expect("the member's actor"))
        .with_order_host_facts(facts)
        .orders_page(meerkat::WorkOrderFilter::default())
        .await
        .expect("the liaison's orders");
    assert!(orders.is_empty(), "{orders:?}");
}

/// The offerer ends an accepted order whose holder's seat ended, through
/// its own tool: while the colleague sits in the seat the order pinned the
/// tool is refused and nothing is written; once the colleague was placed
/// again the order is severed.
#[tokio::test]
async fn a_member_ends_an_order_whose_holder_was_placed_again_through_its_own_tool() {
    let temp = tempfile::tempdir().expect("a state directory");
    let model = Arc::new(StepCaller::default());
    let (host, mob_id) = host_whose_members_call(&temp, &model).await;
    seated(&host, &mob_id, "clerk", BTreeMap::new()).await;
    seated(&host, &mob_id, "liaison", BTreeMap::new()).await;
    let item = item_held_by(
        &host,
        "an item the liaison hands on",
        member_key(&mob_id, "liaison"),
    )
    .await;
    let offered = the_member_calls(
        &host,
        &model,
        "liaison",
        "offer",
        "workgraph_order_offer",
        tool_offer(&mob_id, "clerk", &item, "liaison-offers"),
    )
    .await;
    assert!(offered.contains("committed"), "the offer: {offered}");
    let orders = offered_to(&host, &mob_id, "clerk").await;
    let (order_id, version) = orders.first().expect("the offer is pending").clone();
    let accepted = the_member_calls(
        &host,
        &model,
        "clerk",
        "accept",
        "workgraph_order_accept",
        json!({
            "order_id": order_id,
            "expected_version": version,
            "input_key": "clerk-accepts",
        }),
    )
    .await;
    assert!(accepted.contains("committed"), "the accept: {accepted}");
    let (state, version) = order_now(&host, &order_id).await;
    assert_eq!(state, "accepted");

    let early = the_member_calls(
        &host,
        &model,
        "liaison",
        "sever-early",
        "workgraph_order_sever",
        json!({
            "order_id": order_id,
            "expected_version": version,
            "input_key": "liaison-severs-early",
        }),
    )
    .await;
    assert!(
        early.contains("order_state_mismatch"),
        "the early sever: {early}"
    );
    assert_eq!(order_now(&host, &order_id).await.0, "accepted");

    Box::pin(
        host.mob_handle()
            .respawn(meerkat_mob::AgentIdentity::from("clerk"), None),
    )
    .await
    .expect("the clerk is respawned");
    let severed = the_member_calls(
        &host,
        &model,
        "liaison",
        "sever",
        "workgraph_order_sever",
        json!({
            "order_id": order_id,
            "expected_version": version,
            "input_key": "liaison-severs",
        }),
    )
    .await;
    assert!(severed.contains("committed"), "the sever: {severed}");
    assert_eq!(order_now(&host, &order_id).await.0, "severed");
}

/// Wait until the pass a seat's end asks for was asked for (more often
/// than `before`, read ahead of that end) and has started. A row that
/// holds the carrier across the end of a seat calls this before it lets
/// the carrier go: the pass then went by and did nothing, as for a seat's
/// end the host was not told of, and cannot run later in the row's way.
///
/// The host asks once the mob says that the seat ended, and at its bound
/// at the latest: the wait is that bound and a margin for the pass to
/// start.
async fn the_seat_end_pass_went_by(host: &UnifiedRuntime, before: usize) {
    let patience = super::SEAT_END_PUBLICATION_WAIT + std::time::Duration::from_secs(15);
    let until = tokio::time::Instant::now() + patience;
    while tokio::time::Instant::now() < until {
        let carrier = host.work_order_host();
        if carrier.seat_end_asks() > before && !carrier.pass_owed() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("no pass was asked for at the seat's end within {patience:?}");
}

/// The handle and the WorkGraph of the mob `mob_id` of the host, with the
/// host's answers for it.
async fn graph_of(
    host: &UnifiedRuntime,
    mob_id: &MobId,
) -> (
    meerkat_mob::MobHandle,
    WorkGraphService,
    Arc<dyn WorkOrderHostFacts>,
) {
    let mob = host
        .resolve_mob(Some(mob_id))
        .await
        .expect("the mob of the host resolves");
    let handle = mob.mob_handle();
    let service = mob.workgraph_service().expect("the mob's WorkGraph");
    let facts = host.work_order_host_facts(handle.clone());
    (handle, service, facts)
}

/// Every order the member `member` of the mob `mob_id` is a party of, as
/// it reads them from the seat it holds now.
async fn orders_of(
    host: &UnifiedRuntime,
    mob_id: &MobId,
    member: &str,
) -> Vec<meerkat::WorkOrderRead> {
    let (_, service, facts) = graph_of(host, mob_id).await;
    let key = member_key(mob_id, member);
    let seat = facts
        .member_seat(&key)
        .await
        .seat()
        .expect("the member's seat");
    let (orders, _) = service
        .bound_to(WorkActor::mob_member(key, seat).expect("the member's actor"))
        .with_order_host_facts(facts)
        .orders_page(meerkat::WorkOrderFilter::default())
        .await
        .expect("the member's orders");
    orders
}

/// The one order of the member `member` of `mob_id`, once it stands in
/// `state`: a fact the host's carrier writes after a commit, waited for
/// half a minute. A row that does not get it prints the member's orders
/// and what the carrier was refused or failed at.
async fn the_order_in(
    host: &UnifiedRuntime,
    mob_id: &MobId,
    member: &str,
    state: meerkat::WorkOrderState,
) -> meerkat::WorkOrderRead {
    for _ in 0..600 {
        let found = orders_of(host, mob_id, member)
            .await
            .into_iter()
            .find(|order| order.state == state);
        if let Some(found) = found {
            return found;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let stand: Vec<_> = orders_of(host, mob_id, member)
        .await
        .into_iter()
        .map(|order| (order.id, order.state, order.version))
        .collect();
    panic!(
        "the order of {member} is {state:?}: not within half a minute; its orders: {stand:?}; the carrier: {:?}",
        host.work_order_host().carrier_notes()
    );
}

/// A declaration at `revision` of one pair between two mobs of the host:
/// the members `offerers` of `offering` may offer under `pair` to the
/// member `acceptor` of `accepting`.
fn pair_between(
    revision: u64,
    pair: &str,
    offering: &MobId,
    offerers: &[&str],
    accepting: &MobId,
    acceptor: &str,
) -> String {
    let offerers = offerers
        .iter()
        .map(|name| format!("\"{name}\""))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "[work_order_exchange]\nrevision = {revision}\n\n[[work_order_exchange.pair]]\n\
         id = \"{pair}\"\nofferer_mob = \"{offering}\"\nofferer_members = [{offerers}]\n\
         acceptor_mob = \"{accepting}\"\nacceptor_member = \"{acceptor}\"\n"
    )
}

/// A real apply of the declaration `text` on `exchange`, held inside its
/// record's write: it marked the rows it changes and the members it newly
/// names, and stands there until the row lets it end
/// ([`ended_with_no_known_outcome`]). No other apply begins meanwhile. It
/// is the exchange's own apply and not the door's: its end asks the
/// carrier for no pass.
async fn held_in_its_write(exchange: &Arc<WorkOrderExchange>, text: &str) -> ApplyHeldInItsWrite {
    let declaration = ExchangeDeclaration::from_toml(text).expect("a declaration");
    ApplyHeldInItsWrite::begun(exchange, declaration)
        .await
        .expect("the apply reaches its record's write")
}

/// Let the apply `held` end: its write ends with an outcome that is not
/// known, the record was not written, and what the apply marked stands as
/// such a write leaves it.
async fn ended_with_no_known_outcome(held: ApplyHeldInItsWrite) {
    let ended = held.ended().await;
    assert!(
        matches!(ended, Some(Err(ExchangeApplyError::OutcomeNotKnown { .. }))),
        "the held apply ended as {ended:?}"
    );
}

/// `text`, a declaration whose last pair is the one a row changes, with a
/// label on that pair: other content of the same row, which keeps its
/// generation.
fn with_a_label_on_its_last_pair(text: &str) -> String {
    format!("{text}label = \"relabelled\"\n")
}

/// The pair of the rows below.
const ACROSS: &str = "desk-to-vault";

/// Two mobs of one host whose members call their own tools: the launch
/// mob, with the members `liaison` and `clerk`, and a second mob with the
/// member `teller`; and the declaration that lets `liaison` offer to `teller`
/// under [`ACROSS`].
struct TwoMobs {
    host: UnifiedRuntime,
    model: Arc<StepCaller>,
    desk: MobId,
    vault: MobId,
    declared: String,
    _state: tempfile::TempDir,
}

impl TwoMobs {
    async fn seated() -> Self {
        let state = tempfile::tempdir().expect("a state directory");
        let model = Arc::new(StepCaller::default());
        let (host, desk) = host_whose_members_call(&state, &model).await;
        let vault = second_mob(&host, definition("orders-vault")).await;
        seated(&host, &desk, "liaison", BTreeMap::new()).await;
        seated(&host, &desk, "clerk", BTreeMap::new()).await;
        seated(&host, &vault, "teller", BTreeMap::new()).await;
        let declared = pair_between(1, ACROSS, &desk, &["liaison"], &vault, "teller");
        Self {
            host,
            model,
            desk,
            vault,
            declared,
            _state: state,
        }
    }

    /// The operator's apply of the declaration, on the host's door: what
    /// the door answers.
    async fn apply(&self) -> Value {
        let applied = stdio(&self.host, APPLY, json!({ "declaration": self.declared })).await;
        result(&applied).clone()
    }

    /// The arguments of a member's offer of the work `title` to the other
    /// side of the pair, under `key`.
    fn offer_across(title: &str, key: &str) -> Value {
        json!({
            "kind": "assign",
            "acceptor": { "kind": "counterpart", "exchange": ACROSS, "party_ref": "teller" },
            "subject": { "proposed": { "title": title } },
            "input_key": key,
        })
    }

    /// A member of the offering mob calls its own tool.
    async fn at_the_desk(&self, member: &str, step: &str, tool: &str, args: Value) -> String {
        the_member_of_calls(
            &self.host,
            &self.desk,
            &self.model,
            member,
            step,
            tool,
            args,
        )
        .await
    }

    /// The teller calls its own tool.
    async fn at_the_vault(&self, step: &str, tool: &str, args: Value) -> String {
        the_member_of_calls(
            &self.host,
            &self.vault,
            &self.model,
            "teller",
            step,
            tool,
            args,
        )
        .await
    }

    /// The liaison's orders, as it reads them.
    async fn sent(&self) -> Vec<meerkat::WorkOrderRead> {
        orders_of(&self.host, &self.desk, "liaison").await
    }

    /// The teller's orders, as the member that holds the name now reads
    /// them.
    async fn received(&self) -> Vec<meerkat::WorkOrderRead> {
        orders_of(&self.host, &self.vault, "teller").await
    }

    /// The liaison offers `title` across and the teller has it pending: the
    /// sending half and the receiving half.
    async fn offered_and_carried(
        &self,
        title: &str,
        step: &str,
    ) -> (meerkat::WorkOrderRead, meerkat::WorkOrderRead) {
        let offered = self
            .at_the_desk(
                "liaison",
                step,
                "workgraph_order_offer",
                Self::offer_across(title, step),
            )
            .await;
        assert!(offered.contains("committed"), "the offer across: {offered}");
        let received = the_order_in(
            &self.host,
            &self.vault,
            "teller",
            meerkat::WorkOrderState::Offered,
        )
        .await;
        let sent = self
            .sent()
            .await
            .into_iter()
            .find(|order| {
                received
                    .counterpart_order
                    .as_ref()
                    .is_some_and(|theirs| theirs.as_str() == order.id.as_str())
            })
            .expect("the receiving half names the sending half");
        (sent, received)
    }
}

/// The member `member` among the offerers in a result of the exchange
/// doors.
fn offerer_row<'a>(result: &'a Value, member: &str) -> &'a Value {
    result["offerers"]
        .as_array()
        .expect("the offerers")
        .iter()
        .find(|row| row["member"] == member)
        .unwrap_or_else(|| panic!("no declared offerer {member} in {result}"))
}

/// An order between two mobs of one gateway, by their members' own tools.
///
/// Before the operator's apply nobody is marked and the declared offerer's
/// offer across is refused. After it (the apply marks the offerer's seat
/// and the acceptor's), the liaison of the first mob offers an assign to the
/// other side of the pair through its own tool, and a member the pair does
/// not name is refused. The teller of the second mob finds the work
/// pending through its own tool, accepts it (the item is created in ITS
/// mob's graph and claimed by it), adds evidence and closes it completed.
/// The liaison reads its order closed, completed, with a digest of the
/// evidence: the evidence's content stays in the other mob. Nothing was
/// sent to either: each read is the member's own. A pass of the carrier
/// that is repeated writes nothing twice.
#[tokio::test]
async fn two_mobs_carry_an_order_and_its_completed_closure_by_their_members_own_tools() {
    let mobs = TwoMobs::seated().await;

    // No apply in this load: nobody is marked, and the declared offerer's
    // offer across is the one refusal.
    let unmarked = mobs
        .at_the_desk(
            "liaison",
            "offer-unmarked",
            "workgraph_order_offer",
            TwoMobs::offer_across("count the vault", "liaison-offers-unmarked"),
        )
        .await;
    assert!(
        unmarked.contains("authority_not_live") && unmarked.contains("is_error: true"),
        "an offer across before any apply: {unmarked}"
    );
    assert!(mobs.sent().await.is_empty(), "nothing was written");

    let applied = mobs.apply().await;
    assert_eq!(applied["outcome"], "applied", "{applied}");
    assert_eq!(
        member_row(&applied, "teller")["standing"],
        "pinned",
        "{applied}"
    );
    assert_eq!(
        offerer_row(&applied, "liaison")["standing"],
        "pinned",
        "{applied}"
    );

    // A member the pair does not name offers nothing under it.
    let not_named = mobs
        .at_the_desk(
            "clerk",
            "offer-not-named",
            "workgraph_order_offer",
            TwoMobs::offer_across("count the vault", "clerk-offers"),
        )
        .await;
    assert!(
        not_named.contains("authority_not_live") && not_named.contains("is_error: true"),
        "an offer across by a member the pair does not name: {not_named}"
    );
    assert!(
        orders_of(&mobs.host, &mobs.desk, "clerk").await.is_empty(),
        "nothing was written"
    );

    // The declared offerer offers, and the other mob's member has it.
    let (sent, received) = mobs
        .offered_and_carried("count the vault", "liaison-offers")
        .await;
    assert_eq!(sent.state, meerkat::WorkOrderState::Offered);
    assert!(!sent.acceptor.is_local(), "{sent:?}");
    assert_eq!(received.kind, meerkat::WorkOrderKind::Assign);
    assert!(!received.offerer.is_local(), "{received:?}");
    assert_eq!(
        received.acceptor.owner_key(),
        Some(&member_key(&mobs.vault, "teller")),
        "the receiving half is offered to the declared member's own key"
    );
    let receiving_id = serde_json::to_value(&received.id).expect("the order's id");
    let pending = mobs
        .at_the_vault("pending", "workgraph_order_pending", json!({}))
        .await;
    assert!(
        pending.contains(received.id.as_str()),
        "the teller's pending: {pending}"
    );

    // The teller accepts: the item is its mob's, and its own.
    let accepted = mobs
        .at_the_vault(
            "accept",
            "workgraph_order_accept",
            json!({
                "order_id": receiving_id,
                "expected_version": received.version,
                "input_key": "teller-accepts",
            }),
        )
        .await;
    assert!(accepted.contains("committed"), "the accept: {accepted}");
    let held = the_order_in(
        &mobs.host,
        &mobs.vault,
        "teller",
        meerkat::WorkOrderState::Accepted,
    )
    .await;
    let meerkat::WorkOrderSubject::Item { item_id, .. } = &held.subject else {
        panic!("the accepted receiving half names the item it created: {held:?}");
    };
    let item = stdio(
        &mobs.host,
        "meta/workgraph/get",
        naming(json!({ "id": item_id }), Some(&mobs.vault)),
    )
    .await;
    let item = result(&item);
    assert_eq!(
        item["item"]["claim"]["owner"]["key"],
        serde_json::to_value(member_key(&mobs.vault, "teller")).expect("the teller's key"),
        "the item is the teller's, in its own mob's graph: {item}"
    );
    // The accept came back to the sending half, which holds no item.
    let sent = the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Accepted,
    )
    .await;
    assert!(
        matches!(sent.subject, meerkat::WorkOrderSubject::Proposed(_)),
        "no item was created in the offering mob's graph: {sent:?}"
    );

    // The teller does the work and closes it completed, with evidence.
    let evidenced = mobs
        .at_the_vault(
            "evidence",
            "workgraph_add_evidence",
            json!({
                "id": item_id,
                "expected_revision": item["item"]["revision"],
                "evidence": {
                    "kind": "finding",
                    "id": "count-1",
                    "summary": "the vault holds what the ledger says",
                },
            }),
        )
        .await;
    assert!(
        evidenced.contains("count-1") && evidenced.contains("is_error: false"),
        "the evidence: {evidenced}"
    );
    let closed = mobs
        .at_the_vault(
            "close",
            "workgraph_order_close",
            json!({
                "order_id": receiving_id,
                "expected_version": held.version,
                "outcome": "completed",
                "evidence_ids": ["count-1"],
                "input_key": "teller-closes",
            }),
        )
        .await;
    assert!(closed.contains("committed"), "the closure: {closed}");

    // The offerer's order: closed, completed, with a digest of the
    // evidence and nothing of its content.
    let sent = the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Closed,
    )
    .await;
    let closure = sent.closure.as_ref().expect("the closure");
    assert_eq!(closure.outcome, meerkat::WorkOrderCloseOutcome::Completed);
    assert!(
        matches!(
            closure.evidence.as_slice(),
            [meerkat::WorkOrderEvidenceRef::CounterpartDigest { evidence_kind, digest, .. }]
                if evidence_kind == "finding" && digest.starts_with("sha256:")
        ),
        "{closure:?}"
    );
    let read = mobs
        .at_the_desk(
            "liaison",
            "offerer-reads",
            "workgraph_order_get",
            json!({ "order_id": sent.id }),
        )
        .await;
    assert!(
        read.contains(sent.id.as_str())
            && read.contains("closed")
            && read.contains("completed")
            && read.contains("counterpart_digest")
            && read.contains("sha256:"),
        "the liaison's read of its order: {read}"
    );
    assert!(
        !read.contains("the vault holds what the ledger says") && !read.contains("count-1"),
        "the evidence's content and its id stay in the other mob: {read}"
    );

    // A pass that is repeated writes nothing twice.
    for _ in 0..2 {
        mobs.host.work_order_host().carry().await;
    }
    assert_eq!(mobs.received().await.len(), 1, "one receiving half");
    let again = mobs.sent().await;
    assert_eq!(again.len(), 1, "one sending half");
    assert_eq!(
        again[0].version, sent.version,
        "nothing more was written to it"
    );
}

/// A half written for a seat is that seat's. The work the liaison offered is
/// pending for the teller's seat; the teller is placed again, and the
/// member that holds the name now is no party of that half: its pending
/// list is empty and its accept finds no order. Nothing is given to the
/// new seat by its name. The end of the earlier seat starts a pass of the
/// carrier by itself: with no apply and no pass asked for here, the host
/// takes the half back and the sending half reads declined, with the
/// reason. The operator's next apply marks the new seat; the liaison offers
/// again, and that offer is the new seat's.
#[tokio::test]
async fn a_half_written_for_a_seat_is_not_the_later_holder_of_its_names() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    let (sent, received) = mobs
        .offered_and_carried("count the vault", "liaison-offers")
        .await;

    let (vault, _, _) = graph_of(&mobs.host, &mobs.vault).await;
    Box::pin(vault.respawn(meerkat_mob::AgentIdentity::from("teller"), None))
        .await
        .expect("the teller is placed again");
    assert!(
        mobs.received().await.is_empty(),
        "the member that holds the name now is a party of no order"
    );
    let not_its = mobs
        .at_the_vault(
            "accept-anothers",
            "workgraph_order_accept",
            json!({
                "order_id": received.id,
                "expected_version": received.version,
                "input_key": "new-teller-accepts",
            }),
        )
        .await;
    assert!(
        not_its.contains("order_not_found") && not_its.contains("is_error: true"),
        "the new holder's accept of the earlier seat's half: {not_its}"
    );
    // The end of the earlier seat asked for a pass: with no apply and no
    // pass asked for here, the host takes that seat's half back and the
    // offerer reads its order declined. Nothing is given to the new seat.
    let taken_back = the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Declined,
    )
    .await;
    assert_eq!(taken_back.id, sent.id, "the half of the seat that ended");
    assert!(
        mobs.received().await.is_empty(),
        "nothing moved to the new seat by the name alone"
    );

    // The operator's apply marks the new seat, and the offerer's order
    // reads declined as it did before it.
    let applied = mobs.apply().await;
    assert_eq!(
        member_row(&applied, "teller")["standing"],
        "pinned",
        "{applied}"
    );
    let declined = the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Declined,
    )
    .await;
    assert_eq!(declined.id, sent.id);
    let read = mobs
        .at_the_desk(
            "liaison",
            "offerer-reads",
            "workgraph_order_get",
            json!({ "order_id": sent.id }),
        )
        .await;
    assert!(
        read.contains("declined") && read.contains("the seat this work was offered to has ended"),
        "the liaison's read of the declined order: {read}"
    );

    // A new offer is the new seat's.
    let (_, to_the_new_seat) = mobs
        .offered_and_carried("count the vault again", "liaison-offers-again")
        .await;
    assert_ne!(to_the_new_seat.id, received.id);
}

/// The receiving half accepted before its seat ended. With feedback
/// interrupted, a new apply can pin the replacement but cannot give it
/// this work or turn the original acceptance into a decline.
#[tokio::test]
async fn replacing_the_receiver_before_accept_feedback_preserves_both_decisions() {
    use meerkat::{WorkOrderInputKind, WorkOrderState};

    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    let (sent, received) = mobs
        .offered_and_carried("count the vault", "liaison-offers")
        .await;
    let carrier = mobs.host.work_order_host();
    carrier.carry().await;
    carrier.hold_the_carrier(true);
    let accepted = mobs
        .at_the_vault(
            "accept",
            "workgraph_order_accept",
            json!({
                "order_id": received.id,
                "expected_version": received.version,
                "input_key": "teller-accepts",
            }),
        )
        .await;
    assert!(accepted.contains("committed"), "{accepted}");
    let held = the_order_of(&mobs.host, &mobs.vault, "teller", &received.id).await;
    assert_eq!(held.state, WorkOrderState::Accepted);
    assert_eq!(mobs.sent().await[0].state, WorkOrderState::Offered);

    let asked = carrier.seat_end_asks();
    let (vault, _, _) = graph_of(&mobs.host, &mobs.vault).await;
    Box::pin(vault.respawn(meerkat_mob::AgentIdentity::from("teller"), None))
        .await
        .expect("a new teller seat");
    the_seat_end_pass_went_by(&mobs.host, asked).await;
    let applied = mobs.apply().await;
    assert_eq!(
        member_row(&applied, "teller")["standing"],
        "pinned",
        "{applied}"
    );
    assert_eq!(mobs.sent().await[0].state, WorkOrderState::Offered);
    assert!(mobs.received().await.is_empty());

    carrier.hold_the_carrier(false);
    // The first pass can carry acceptance, the next the holder's end.
    // Repeat both to check that neither half acquires another decision.
    for _ in 0..4 {
        carrier.carry().await;
    }
    let orders = mobs.sent().await;
    assert_eq!(orders.len(), 1, "{orders:?}");
    let back = &orders[0];
    assert_eq!(back.id, sent.id);
    assert_eq!(back.state, WorkOrderState::Severed, "{back:?}");
    assert_eq!(
        back.decisions
            .iter()
            .map(|step| step.input)
            .collect::<Vec<_>>(),
        [
            WorkOrderInputKind::Offer,
            WorkOrderInputKind::Accept,
            WorkOrderInputKind::Sever
        ],
    );
    assert_eq!(
        back.decisions.last().and_then(|step| step.sever_cause),
        Some(meerkat::WorkOrderSeverCause::PartySeatEnded),
    );
    let ended = the_order_at_the_door(&mobs.host, &mobs.vault, &received.id).await;
    assert_eq!(ended["state"], "severed", "{ended}");
    assert_eq!(ended["version"], held.version + 1, "{ended}");
    assert_eq!(
        sever_cause_at_the_door(&ended),
        Some(json!("party_seat_ended"))
    );
    assert!(
        mobs.received().await.is_empty(),
        "no counterpart for the new seat"
    );
}

/// The original receiver closes before either decision comes back. Reapply
/// to the new seat and replay the carrier. The earlier closure still decides
/// the sender's outcome, and the new holder of the name sees no order.
#[tokio::test]
async fn replacing_the_receiver_before_closed_feedback_preserves_the_original_closure() {
    use meerkat::{WorkOrderCloseOutcome, WorkOrderInputKind, WorkOrderState};

    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    let (sent, received) = mobs
        .offered_and_carried("count the vault", "liaison-offers")
        .await;
    let carrier = mobs.host.work_order_host();
    carrier.carry().await;
    carrier.hold_the_carrier(true);
    let accepted = mobs
        .at_the_vault(
            "accept",
            "workgraph_order_accept",
            json!({
                "order_id": received.id,
                "expected_version": received.version,
                "input_key": "teller-accepts",
            }),
        )
        .await;
    assert!(accepted.contains("committed"), "{accepted}");
    let held = the_order_of(&mobs.host, &mobs.vault, "teller", &received.id).await;
    let meerkat::WorkOrderSubject::Item { item_id, .. } = &held.subject else {
        panic!("the accepted order must name its item: {held:?}");
    };
    closed_with_evidence_in_the_vault(&mobs, "teller", item_id, &held).await;
    let closed = the_order_of(&mobs.host, &mobs.vault, "teller", &received.id).await;
    assert_eq!(closed.state, WorkOrderState::Closed);
    assert_eq!(mobs.sent().await[0].state, WorkOrderState::Offered);

    let asked = carrier.seat_end_asks();
    let (vault, _, _) = graph_of(&mobs.host, &mobs.vault).await;
    Box::pin(vault.respawn(meerkat_mob::AgentIdentity::from("teller"), None))
        .await
        .expect("a new teller seat");
    the_seat_end_pass_went_by(&mobs.host, asked).await;
    let applied = mobs.apply().await;
    assert_eq!(
        member_row(&applied, "teller")["standing"],
        "pinned",
        "{applied}"
    );
    assert_eq!(mobs.sent().await[0].state, WorkOrderState::Offered);
    carrier.hold_the_carrier(false);
    for _ in 0..4 {
        carrier.carry().await;
    }
    let orders = mobs.sent().await;
    assert_eq!(orders.len(), 1, "{orders:?}");
    let back = &orders[0];
    assert_eq!(back.id, sent.id);
    assert_eq!(back.state, WorkOrderState::Closed, "{back:?}");
    assert_eq!(
        back.decisions
            .iter()
            .map(|step| step.input)
            .collect::<Vec<_>>(),
        [
            WorkOrderInputKind::Offer,
            WorkOrderInputKind::Accept,
            WorkOrderInputKind::Close
        ],
    );
    let closure = back.closure.as_ref().expect("the original closure");
    assert_eq!(closure.outcome, WorkOrderCloseOutcome::Completed);
    assert!(matches!(
        closure.evidence.as_slice(),
        [meerkat::WorkOrderEvidenceRef::CounterpartDigest { evidence_kind, digest, .. }]
            if evidence_kind == "finding" && digest.starts_with("sha256:")
    ));
    let original = the_order_at_the_door(&mobs.host, &mobs.vault, &received.id).await;
    assert_eq!(original["state"], "closed", "{original}");
    assert_eq!(original["version"], closed.version, "{original}");
    assert!(
        mobs.received().await.is_empty(),
        "the replacement has no counterpart"
    );
}

/// A seat's end the host was not told of is caught by the operator's next
/// apply. The work the liaison offered is pending for the teller's seat; the
/// teller is placed again while the carrier is held, so the pass the end
/// of the seat asks for goes by and does nothing, as when the host's
/// reader of the mob's events lagged or the process was started again.
/// The half then stands offered. The operator's apply starts a pass
/// before it answers: the half is taken back and the offerer reads its
/// order declined, with the reason.
#[tokio::test]
async fn a_seats_end_the_host_was_not_told_of_is_caught_by_the_operators_next_apply() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    let (sent, _) = mobs
        .offered_and_carried("count the vault", "liaison-offers")
        .await;

    // A pass that was asked for before is let end before the carrier is
    // held: none is under way when the seat ends.
    mobs.host.work_order_host().carry().await;
    let asked = mobs.host.work_order_host().seat_end_asks();
    mobs.host.work_order_host().hold_the_carrier(true);
    let (vault, _, _) = graph_of(&mobs.host, &mobs.vault).await;
    Box::pin(vault.respawn(meerkat_mob::AgentIdentity::from("teller"), None))
        .await
        .expect("the teller is placed again");
    the_seat_end_pass_went_by(&mobs.host, asked).await;
    mobs.host.work_order_host().hold_the_carrier(false);
    assert_eq!(
        mobs.sent().await[0].state,
        meerkat::WorkOrderState::Offered,
        "no pass ran at the seat's end: nothing moved"
    );

    let applied = mobs.apply().await;
    assert_eq!(
        member_row(&applied, "teller")["standing"],
        "pinned",
        "{applied}"
    );
    let declined = the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Declined,
    )
    .await;
    assert_eq!(declined.id, sent.id);
    let read = mobs
        .at_the_desk(
            "liaison",
            "offerer-reads",
            "workgraph_order_get",
            json!({ "order_id": sent.id }),
        )
        .await;
    assert!(
        read.contains("declined") && read.contains("the seat this work was offered to has ended"),
        "the liaison's read of the declined order: {read}"
    );
}

/// The carrier loads no mob and marks nobody: a half sent to a mob whose
/// member has no apply in this load WAITS. The accepting mob is loaded
/// again (every load begins with no mark); the liaison's offer across is
/// admitted and stands offered, and no receiving half is written, however
/// often a pass runs. The operator's apply in that load carries it.
#[tokio::test]
async fn a_half_sent_to_an_unmarked_member_waits_for_the_apply_in_that_load() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    mobs.host
        .work_order_host()
        .exchange()
        .await
        .expect("the exchange")
        .mob_loaded(mobs.vault.as_str());

    let offered = mobs
        .at_the_desk(
            "liaison",
            "offer",
            "workgraph_order_offer",
            TwoMobs::offer_across("count the vault", "liaison-offers"),
        )
        .await;
    assert!(offered.contains("committed"), "the offer across: {offered}");
    for _ in 0..2 {
        mobs.host.work_order_host().carry().await;
    }
    assert!(
        mobs.received().await.is_empty(),
        "no receiving half is written for an unmarked member"
    );
    assert_eq!(mobs.sent().await[0].state, meerkat::WorkOrderState::Offered);

    // The apply in this load marks the teller, and carries what waited
    // before it answers.
    let applied = mobs.apply().await;
    assert_eq!(
        member_row(&applied, "teller")["standing"],
        "pinned",
        "{applied}"
    );
    let received = mobs.received().await;
    assert_eq!(received.len(), 1, "{received:?}");
    assert_eq!(received[0].state, meerkat::WorkOrderState::Offered);
}

/// The same declaration applied again leaves a receiving half as it was.
/// The operator applies the declaration once; the liaison offers across, and
/// the carrier writes the receiving half for the teller. Nothing else is
/// changed from here on: no member is placed again, no mob is loaded again,
/// the exchange is not begun again, and the carrier is not held. The
/// operator applies the same declaration a second time: the door answers
/// that it is unchanged and that the teller's seat is marked, and after
/// the apply's own pass and one more the teller is a party of the same one
/// order, read whole as before the apply (its id, its version, its state,
/// no item), and the liaison's half stands at the version it had. The teller
/// then accepts, and the accept comes back to the liaison. The operator
/// applies the same declaration a third time: the teller's half is the
/// same accepted half, read whole as before the apply, the item it created
/// is the same document (its revision and its claim), and the liaison's half
/// is accepted at the version it had.
#[tokio::test]
async fn the_same_declaration_applied_again_leaves_the_receiving_half_as_it_was() {
    // The liaison's half: its state and its version.
    async fn of_the_liaison(
        mobs: &TwoMobs,
        id: &meerkat::WorkOrderId,
    ) -> (meerkat::WorkOrderState, u64) {
        let half = the_order_of(&mobs.host, &mobs.desk, "liaison", id).await;
        (half.state, half.version)
    }
    let mobs = TwoMobs::seated().await;
    let applied = mobs.apply().await;
    assert_eq!(applied["outcome"], "applied", "{applied}");
    let (sent, received) = mobs
        .offered_and_carried("count the vault", "liaison-offers")
        .await;
    // What an apply of the same declaration answers: that nothing was
    // written, and that the teller's seat is marked.
    let unchanged_and_marked = |answer: &Value| {
        answer["outcome"] == "unchanged"
            && answer["members"].as_array().is_some_and(|rows| {
                rows.iter()
                    .any(|row| row["member"] == "teller" && row["standing"] == "pinned")
            })
    };

    // One pass more, so that the halves are read after a pass that found
    // the receiving half.
    mobs.host.work_order_host().carry().await;
    let offered = mobs.received().await;
    assert_eq!(
        offered.len(),
        1,
        "the teller is a party of one order: {offered:?}"
    );
    assert_eq!(offered[0].id, received.id, "{offered:?}");
    assert_eq!(offered[0].state, meerkat::WorkOrderState::Offered);
    assert!(
        matches!(offered[0].subject, meerkat::WorkOrderSubject::Proposed(_)),
        "an offered receiving half names no item: {offered:?}"
    );
    let sent_offered = of_the_liaison(&mobs, &sent.id).await;
    assert_eq!(sent_offered.0, meerkat::WorkOrderState::Offered);

    // The same declaration, a second time.
    let mut wrong = Vec::new();
    let second = mobs.apply().await;
    if !unchanged_and_marked(&second) {
        wrong.push(format!(
            "the second apply does not answer unchanged, with the teller's seat marked: {second}"
        ));
    }
    mobs.host.work_order_host().carry().await;
    let after = mobs.received().await;
    if after != offered {
        wrong.push(format!(
            "after the second apply the teller's orders are not the one offered half as it \
             was: {after:?}\n  before the apply: {offered:?}"
        ));
    }
    let sent_after = of_the_liaison(&mobs, &sent.id).await;
    if sent_after != sent_offered {
        wrong.push(format!(
            "after the second apply the liaison's half stands otherwise: {sent_after:?}, before \
             the apply: {sent_offered:?}"
        ));
    }
    assert!(
        wrong.is_empty(),
        "the same declaration applied again, over an offered receiving half:\n{}",
        wrong.join("\n")
    );

    // The teller accepts, and the accept comes back to the liaison.
    let accepted = mobs
        .at_the_vault(
            "accept",
            "workgraph_order_accept",
            json!({
                "order_id": received.id,
                "expected_version": offered[0].version,
                "input_key": "teller-accepts",
            }),
        )
        .await;
    assert!(accepted.contains("committed"), "the accept: {accepted}");
    the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Accepted,
    )
    .await;
    mobs.host.work_order_host().carry().await;
    let held = mobs.received().await;
    assert_eq!(
        held.len(),
        1,
        "the teller is a party of one order: {held:?}"
    );
    assert_eq!(held[0].id, received.id, "{held:?}");
    assert_eq!(held[0].state, meerkat::WorkOrderState::Accepted);
    let meerkat::WorkOrderSubject::Item { item_id, .. } = &held[0].subject else {
        panic!("the accepted receiving half names the item it created: {held:?}");
    };
    let item = item_in(&mobs.host, &mobs.vault, item_id).await;
    let sent_accepted = of_the_liaison(&mobs, &sent.id).await;
    assert_eq!(sent_accepted.0, meerkat::WorkOrderState::Accepted);

    // The same declaration, a third time.
    let third = mobs.apply().await;
    if !unchanged_and_marked(&third) {
        wrong.push(format!(
            "the third apply does not answer unchanged, with the teller's seat marked: {third}"
        ));
    }
    mobs.host.work_order_host().carry().await;
    let after = mobs.received().await;
    if after != held {
        wrong.push(format!(
            "after the third apply the teller's orders are not the one accepted half as it \
             was: {after:?}\n  before the apply: {held:?}"
        ));
    }
    let item_after = item_in(&mobs.host, &mobs.vault, item_id).await;
    if item_after != item {
        wrong.push(format!(
            "after the third apply the item the teller holds is another document: \
             {item_after}\n  before the apply: {item}"
        ));
    }
    let sent_after = of_the_liaison(&mobs, &sent.id).await;
    if sent_after != sent_accepted {
        wrong.push(format!(
            "after the third apply the liaison's half stands otherwise: {sent_after:?}, before \
             the apply: {sent_accepted:?}"
        ));
    }
    assert!(
        wrong.is_empty(),
        "the same declaration applied again, over an accepted receiving half:\n{}",
        wrong.join("\n")
    );
}

/// The carrier keeps nothing between its passes but the orders: a pass
/// that starts after the other half moved, with none having run meanwhile
/// (as after the gateway was started again), brings everything back. The
/// teller accepts and closes its half while no pass runs; the sending half
/// still reads offered. The next pass brings the accept back, and the pass
/// that commit asks for brings the closure. Passes after that write
/// nothing.
#[tokio::test]
async fn a_pass_that_starts_from_the_orders_alone_brings_back_what_moved_while_none_ran() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    let (sent, received) = mobs
        .offered_and_carried("count the vault", "liaison-offers")
        .await;

    mobs.host.work_order_host().hold_the_carrier(true);
    let accepted = mobs
        .at_the_vault(
            "accept",
            "workgraph_order_accept",
            json!({
                "order_id": received.id,
                "expected_version": received.version,
                "input_key": "teller-accepts",
            }),
        )
        .await;
    assert!(accepted.contains("committed"), "the accept: {accepted}");
    let held = the_order_in(
        &mobs.host,
        &mobs.vault,
        "teller",
        meerkat::WorkOrderState::Accepted,
    )
    .await;
    let closed = mobs
        .at_the_vault(
            "close",
            "workgraph_order_close",
            json!({
                "order_id": received.id,
                "expected_version": held.version,
                "outcome": "failed",
                "reason": { "note": "the vault was sealed" },
                "input_key": "teller-closes",
            }),
        )
        .await;
    assert!(closed.contains("committed"), "the closure: {closed}");
    mobs.host.work_order_host().carry().await;
    assert_eq!(
        mobs.sent().await[0].state,
        meerkat::WorkOrderState::Offered,
        "no pass ran: nothing came back"
    );

    mobs.host.work_order_host().hold_the_carrier(false);
    mobs.host.work_order_host().carry().await;
    let back = the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Closed,
    )
    .await;
    assert_eq!(back.id, sent.id);
    assert_eq!(
        back.closure.as_ref().map(|closure| closure.outcome),
        Some(meerkat::WorkOrderCloseOutcome::Failed)
    );
    for _ in 0..2 {
        mobs.host.work_order_host().carry().await;
    }
    let again = mobs.sent().await;
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].version, back.version, "nothing more was written");
    assert_eq!(mobs.received().await.len(), 1);
}

/// The item `item_id` of the mob `mob_id`, as the host's door reads it.
async fn item_in(host: &UnifiedRuntime, mob_id: &MobId, item_id: &WorkItemId) -> Value {
    let read = stdio(
        host,
        "meta/workgraph/get",
        naming(json!({ "id": item_id }), Some(mob_id)),
    )
    .await;
    result(&read)["item"].clone()
}

/// Every item and every attention binding of the mob `mob_id`, as the
/// host's doors list them.
async fn items_and_attention(host: &UnifiedRuntime, mob_id: &MobId) -> (Value, Value) {
    let items = stdio(host, "meta/workgraph/list", naming(json!({}), Some(mob_id))).await;
    let attention = stdio(
        host,
        "meta/workgraph/attention/list",
        naming(json!({}), Some(mob_id)),
    )
    .await;
    (result(&items).clone(), result(&attention).clone())
}

/// The order `id` as the member `member` of `mob_id` reads it from the
/// seat it holds now.
async fn the_order_of(
    host: &UnifiedRuntime,
    mob_id: &MobId,
    member: &str,
    id: &meerkat::WorkOrderId,
) -> meerkat::WorkOrderRead {
    orders_of(host, mob_id, member)
        .await
        .into_iter()
        .find(|order| &order.id == id)
        .unwrap_or_else(|| panic!("the {member} is a party of the order {id:?}"))
}

/// The order `order` reads severed, as the host's own act with the reason
/// that its exchange was withdrawn.
fn assert_severed_by_the_host(order: &meerkat::WorkOrderRead, whose: &str) {
    assert_eq!(
        order.state,
        meerkat::WorkOrderState::Severed,
        "{whose}: {order:?}"
    );
    assert_eq!(
        order
            .decisions
            .last()
            .and_then(|decision| decision.sever_cause),
        Some(meerkat::WorkOrderSeverCause::ExchangeWithdrawn),
        "{whose}: {order:?}"
    );
}

/// Two orders between the two mobs, as the rows of an ended pair begin:
/// one the teller accepted (its item is the teller's, in its own mob's
/// graph) and one still offered. Each as its two halves, the sending one
/// first.
struct AcceptedAndOffered {
    accepted: (meerkat::WorkOrderRead, meerkat::WorkOrderRead),
    offered: (meerkat::WorkOrderRead, meerkat::WorkOrderRead),
}

impl TwoMobs {
    async fn one_accepted_and_one_offered(&self) -> AcceptedAndOffered {
        let (_, first) = self
            .offered_and_carried("count the vault", "liaison-offers")
            .await;
        let accepted = self
            .at_the_vault(
                "accept",
                "workgraph_order_accept",
                json!({
                    "order_id": first.id,
                    "expected_version": first.version,
                    "input_key": "teller-accepts",
                }),
            )
            .await;
        assert!(accepted.contains("committed"), "the accept: {accepted}");
        let held = the_order_in(
            &self.host,
            &self.vault,
            "teller",
            meerkat::WorkOrderState::Accepted,
        )
        .await;
        let sent = the_order_in(
            &self.host,
            &self.desk,
            "liaison",
            meerkat::WorkOrderState::Accepted,
        )
        .await;
        let offered = self
            .offered_and_carried("count the till", "liaison-offers-again")
            .await;
        AcceptedAndOffered {
            accepted: (sent, held),
            offered,
        }
    }
}

/// The host removes a pair. Every order still open under it, the accepted
/// one and the offered one, ends on both sides as the host's own act, and
/// each party reads its half severed with the reason that the exchange was
/// withdrawn. That is all that ends: the item the teller claimed in its own
/// mob's graph is the same document before and after (its claim, its
/// attention, its revision), and no party could end a half by itself
/// before. The same removal again, and passes of the carrier after it,
/// write nothing more. The member that holds the teller's name afterwards
/// is shown no order of the removed pair. The pair is declared again and
/// the accepting mob loaded again: a new offer stands offered until the
/// operator's apply in that load.
#[tokio::test]
async fn a_pair_the_host_removes_ends_its_open_orders_and_nothing_of_the_item() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    let orders = mobs.one_accepted_and_one_offered().await;
    let (sent_accepted, held) = &orders.accepted;
    let (sent_offered, received_offered) = &orders.offered;
    let meerkat::WorkOrderSubject::Item { item_id, .. } = &held.subject else {
        panic!("the accepted receiving half names the item it created: {held:?}");
    };

    // No party ends a half of the pair by itself.
    let by_the_offerer = mobs
        .at_the_desk(
            "liaison",
            "sever-own",
            "workgraph_order_sever",
            json!({
                "order_id": sent_accepted.id,
                "expected_version": sent_accepted.version,
                "input_key": "liaison-severs",
            }),
        )
        .await;
    assert!(
        by_the_offerer.contains("counterpart_decides") && by_the_offerer.contains("is_error: true"),
        "the offerer's own sever of its sending half: {by_the_offerer}"
    );
    let by_the_holder = mobs
        .at_the_vault(
            "sever-held",
            "workgraph_order_sever",
            json!({
                "order_id": held.id,
                "expected_version": held.version,
                "input_key": "teller-severs",
            }),
        )
        .await;
    assert!(
        by_the_holder.contains("is_error: true"),
        "the holder's sever of the half it holds: {by_the_holder}"
    );
    assert_eq!(
        the_order_of(&mobs.host, &mobs.desk, "liaison", &sent_accepted.id)
            .await
            .version,
        sent_accepted.version,
        "the refused severs wrote nothing to the sending half"
    );
    assert_eq!(
        the_order_of(&mobs.host, &mobs.vault, "teller", &held.id)
            .await
            .version,
        held.version,
        "the refused severs wrote nothing to the receiving half"
    );

    // The operator removes the pair; the apply ends what was open under
    // it before it answers.
    let item_before = item_in(&mobs.host, &mobs.vault, item_id).await;
    let stores_before = (
        items_and_attention(&mobs.host, &mobs.desk).await,
        items_and_attention(&mobs.host, &mobs.vault).await,
    );
    let without_the_pair = "[work_order_exchange]\nrevision = 2\n";
    let removed = stdio(
        &mobs.host,
        APPLY,
        json!({ "declaration": without_the_pair }),
    )
    .await;
    result(&removed);
    let item_after = item_in(&mobs.host, &mobs.vault, item_id).await;
    assert_eq!(
        item_after, item_before,
        "the item, its claim, its attention and its revision are as they were"
    );
    let stores_after = (
        items_and_attention(&mobs.host, &mobs.desk).await,
        items_and_attention(&mobs.host, &mobs.vault).await,
    );
    assert_eq!(
        stores_after, stores_before,
        "every item and every attention binding of both mobs is as it was"
    );
    assert_eq!(
        item_after["claim"]["owner"]["key"],
        serde_json::to_value(member_key(&mobs.vault, "teller")).expect("the teller's key"),
        "the item is still the teller's: {item_after}"
    );

    let halves = [
        (
            &mobs.desk,
            "liaison",
            &sent_accepted.id,
            "the accepted sending half",
        ),
        (
            &mobs.desk,
            "liaison",
            &sent_offered.id,
            "the offered sending half",
        ),
        (
            &mobs.vault,
            "teller",
            &held.id,
            "the accepted receiving half",
        ),
        (
            &mobs.vault,
            "teller",
            &received_offered.id,
            "the offered receiving half",
        ),
    ];
    let mut ended = Vec::new();
    for (mob, member, id, whose) in halves {
        let order = the_order_of(&mobs.host, mob, member, id).await;
        assert_severed_by_the_host(&order, whose);
        ended.push(order.version);
    }
    let read = mobs
        .at_the_desk(
            "liaison",
            "offerer-reads",
            "workgraph_order_get",
            json!({ "order_id": sent_accepted.id }),
        )
        .await;
    assert!(
        read.contains("severed") && read.contains("exchange_withdrawn"),
        "the liaison's read of its severed order: {read}"
    );
    let read = mobs
        .at_the_vault(
            "holder-reads",
            "workgraph_order_get",
            json!({ "order_id": held.id }),
        )
        .await;
    assert!(
        read.contains("severed") && read.contains("exchange_withdrawn"),
        "the teller's read of its severed order: {read}"
    );

    // The same removal again and more passes: no second effect, and the
    // removed row is settled.
    let again = stdio(
        &mobs.host,
        APPLY,
        json!({ "declaration": without_the_pair }),
    )
    .await;
    result(&again);
    for _ in 0..2 {
        mobs.host.work_order_host().carry().await;
    }
    for ((mob, member, id, whose), version) in halves.into_iter().zip(ended) {
        let order = the_order_of(&mobs.host, mob, member, id).await;
        assert_severed_by_the_host(&order, whose);
        assert_eq!(order.version, version, "{whose}: nothing more was written");
    }
    assert!(
        mobs.host
            .work_order_host()
            .exchange()
            .await
            .expect("the exchange")
            .withdrawn_rows()
            .is_empty(),
        "nothing is open under the removed row, and it is settled"
    );
    // And the read of the exchange shows the settled row no more.
    let read = stdio(&mobs.host, GET, json!({})).await;
    assert!(
        result(&read)["pairs"]
            .as_array()
            .is_some_and(|pairs| pairs.iter().all(|pair| pair["id"] != ACROSS)),
        "the settled row has left the read: {read}"
    );

    // The member that holds the teller's name afterwards is a party of no
    // order of the removed pair.
    let (vault, _, _) = graph_of(&mobs.host, &mobs.vault).await;
    Box::pin(vault.respawn(meerkat_mob::AgentIdentity::from("teller"), None))
        .await
        .expect("the teller is placed again");
    assert!(
        mobs.received().await.is_empty(),
        "the member that holds the name now is a party of no order"
    );
    let pending = mobs
        .at_the_vault("pending-new-seat", "workgraph_order_pending", json!({}))
        .await;
    assert!(
        !pending.contains(held.id.as_str()) && !pending.contains(received_offered.id.as_str()),
        "the new seat's pending: {pending}"
    );

    // The pair is declared again, and the accepting mob is loaded again
    // (every load begins with no mark): a new offer stands offered, and no
    // receiving half is written until the operator's apply in that load.
    let declared_again = pair_between(3, ACROSS, &mobs.desk, &["liaison"], &mobs.vault, "teller");
    let applied = stdio(&mobs.host, APPLY, json!({ "declaration": declared_again })).await;
    assert_eq!(
        member_row(result(&applied), "teller")["standing"],
        "pinned",
        "{applied}"
    );
    mobs.host
        .work_order_host()
        .exchange()
        .await
        .expect("the exchange")
        .mob_loaded(mobs.vault.as_str());
    let offered = mobs
        .at_the_desk(
            "liaison",
            "offer-after",
            "workgraph_order_offer",
            TwoMobs::offer_across("count the vault again", "liaison-offers-after"),
        )
        .await;
    assert!(offered.contains("committed"), "the new offer: {offered}");
    for _ in 0..2 {
        mobs.host.work_order_host().carry().await;
    }
    assert!(
        mobs.received().await.is_empty(),
        "no receiving half is written for a member with no apply in this load"
    );
    let applied = stdio(&mobs.host, APPLY, json!({ "declaration": declared_again })).await;
    assert_eq!(
        member_row(result(&applied), "teller")["standing"],
        "pinned",
        "{applied}"
    );
    let received = mobs.received().await;
    assert_eq!(received.len(), 1, "{received:?}");
    assert_eq!(received[0].state, meerkat::WorkOrderState::Offered);
}

/// The other mob of a pair is destroyed. The halves the liaison sent to it,
/// the accepted one and the offered one, end by the host's own act with no
/// request from anyone: the table of the host's mobs ends the destroyed
/// mob's entry and the carrier severs what is still open under the pair.
/// The liaison reads each severed, with the reason that the exchange was
/// withdrawn. Passes after that write nothing.
#[tokio::test]
async fn a_destroyed_other_mob_ends_the_halves_sent_to_it() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    let orders = mobs.one_accepted_and_one_offered().await;
    let (sent_accepted, _) = &orders.accepted;
    let (sent_offered, _) = &orders.offered;

    let destroyed = Box::pin(set_of(&mobs.host).mob_destroy(&mobs.vault)).await;
    assert!(
        destroyed.is_ok(),
        "the accepting mob is destroyed: {:?}",
        destroyed.as_ref().err()
    );

    let mut severed = Vec::new();
    for _ in 0..600 {
        severed = mobs
            .sent()
            .await
            .into_iter()
            .filter(|order| order.state == meerkat::WorkOrderState::Severed)
            .collect();
        if severed.len() == 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(
        severed.len(),
        2,
        "both sending halves are severed within half a minute; the liaison's orders: {:?}; the \
         carrier: {:?}",
        mobs.sent()
            .await
            .into_iter()
            .map(|order| (order.id, order.state))
            .collect::<Vec<_>>(),
        mobs.host.work_order_host().carrier_notes()
    );
    for (id, whose) in [
        (&sent_accepted.id, "the accepted sending half"),
        (&sent_offered.id, "the offered sending half"),
    ] {
        let order = the_order_of(&mobs.host, &mobs.desk, "liaison", id).await;
        assert_severed_by_the_host(&order, whose);
    }
    let read = mobs
        .at_the_desk(
            "liaison",
            "offerer-reads",
            "workgraph_order_get",
            json!({ "order_id": sent_accepted.id }),
        )
        .await;
    assert!(
        read.contains("severed") && read.contains("exchange_withdrawn"),
        "the liaison's read of its severed order: {read}"
    );

    let versions: Vec<u64> = mobs
        .sent()
        .await
        .iter()
        .map(|order| order.version)
        .collect();
    for _ in 0..2 {
        mobs.host.work_order_host().carry().await;
    }
    assert_eq!(
        mobs.sent()
            .await
            .iter()
            .map(|order| order.version)
            .collect::<Vec<_>>(),
        versions,
        "nothing more was written"
    );
}

/// The teller declines work the liaison offered from the other mob, through
/// its own tool. Core commits a decline on no host answer; it tells the
/// host that an order an exchange carries moved, and the carrier brings
/// the decline back: the liaison reads its order declined, with the teller's
/// reason, and nothing else was committed in between.
#[tokio::test]
async fn a_members_decline_of_work_from_another_mob_reaches_the_offerer_by_itself() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    let (sent, received) = mobs
        .offered_and_carried("count the vault", "liaison-offers")
        .await;

    let declined = mobs
        .at_the_vault(
            "decline",
            "workgraph_order_decline",
            json!({
                "order_id": received.id,
                "expected_version": received.version,
                "reason": { "note": "the vault is closed today" },
                "input_key": "teller-declines",
            }),
        )
        .await;
    assert!(declined.contains("committed"), "the decline: {declined}");

    let back = the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Declined,
    )
    .await;
    assert_eq!(back.id, sent.id);
    let read = mobs
        .at_the_desk(
            "liaison",
            "offerer-reads",
            "workgraph_order_get",
            json!({ "order_id": sent.id }),
        )
        .await;
    assert!(
        read.contains("declined") && read.contains("the vault is closed today"),
        "the liaison's read of the declined order: {read}"
    );
}

/// The arguments of the liaison's offer across of `title` under `key`, with
/// an offer that runs out `seconds` from now; and that instant, which is
/// a whole number of milliseconds, as an offer's time must be.
fn offer_across_until(
    title: &str,
    key: &str,
    seconds: i64,
) -> (Value, chrono::DateTime<chrono::Utc>) {
    let later = chrono::Utc::now() + chrono::Duration::seconds(seconds);
    let until = chrono::DateTime::from_timestamp_millis(later.timestamp_millis())
        .expect("an instant of whole milliseconds");
    let mut offer = TwoMobs::offer_across(title, key);
    offer["terms"] = json!({
        "offer_expires_at": until.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    });
    (offer, until)
}

/// Wait until the instant `until` is past.
async fn past(until: chrono::DateTime<chrono::Utc>) {
    while chrono::Utc::now() <= until + chrono::Duration::milliseconds(250) {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

/// An offer across states a time, and the receiving half states the same.
/// The time runs out; the teller's accept is refused as expired, which is
/// the commit that records the expiry of the receiving half. Core tells
/// the host, and the carrier brings it back: the liaison reads its order
/// declined, with a note that the time ran out. Nothing else was committed
/// in between.
#[tokio::test]
async fn an_offer_across_whose_time_runs_out_reaches_the_offerer_by_itself() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    let (offer, until) = offer_across_until("count the vault", "liaison-offers", 8);
    let offered = mobs
        .at_the_desk("liaison", "liaison-offers", "workgraph_order_offer", offer)
        .await;
    assert!(offered.contains("committed"), "the offer across: {offered}");
    let received = the_order_in(
        &mobs.host,
        &mobs.vault,
        "teller",
        meerkat::WorkOrderState::Offered,
    )
    .await;
    assert_eq!(
        received.terms.offer_expires_at,
        mobs.sent().await[0].terms.offer_expires_at,
        "the receiving half states the sending half's time"
    );

    past(until).await;
    let late = mobs
        .at_the_vault(
            "accept-late",
            "workgraph_order_accept",
            json!({
                "order_id": received.id,
                "expected_version": received.version,
                "input_key": "teller-accepts-late",
            }),
        )
        .await;
    assert!(
        late.contains("offer_expired") && late.contains("is_error: true"),
        "the accept after the offer's time: {late}"
    );
    assert_eq!(
        the_order_of(&mobs.host, &mobs.vault, "teller", &received.id)
            .await
            .state,
        meerkat::WorkOrderState::Expired
    );

    let back = the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Declined,
    )
    .await;
    let read = mobs
        .at_the_desk(
            "liaison",
            "offerer-reads",
            "workgraph_order_get",
            json!({ "order_id": back.id }),
        )
        .await;
    assert!(
        read.contains("declined")
            && read.contains("offer_expired")
            && read.contains("the offer's time ran out before the other side accepted"),
        "the liaison's read of the order whose time ran out: {read}"
    );
    assert_eq!(
        back.decisions
            .last()
            .and_then(|decision| decision.reason.as_ref())
            .map(|reason| reason.code),
        Some(meerkat::WorkOrderReasonCode::OfferExpired),
        "{back:?}"
    );
}

/// An offer across whose time runs out before any pass carried it is
/// offered to nobody: the next pass ends the sending half, which reads
/// declined with a note that it never reached the other side, and writes
/// no receiving half.
#[tokio::test]
async fn an_offer_across_whose_time_ran_out_unsent_reads_declined_and_is_offered_to_nobody() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    mobs.host.work_order_host().hold_the_carrier(true);
    let (offer, until) = offer_across_until("count the vault", "liaison-offers", 4);
    let offered = mobs
        .at_the_desk("liaison", "liaison-offers", "workgraph_order_offer", offer)
        .await;
    assert!(offered.contains("committed"), "the offer across: {offered}");
    past(until).await;
    assert_eq!(mobs.sent().await[0].state, meerkat::WorkOrderState::Offered);

    mobs.host.work_order_host().hold_the_carrier(false);
    mobs.host.work_order_host().carry().await;
    let back = the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Declined,
    )
    .await;
    assert!(
        back.decisions.last().is_some_and(|decision| decision
            .reason
            .as_ref()
            .and_then(|reason| reason.note.as_deref())
            == Some("the offer's time ran out before it reached the other side")),
        "{back:?}"
    );
    assert_eq!(
        back.decisions
            .last()
            .and_then(|decision| decision.reason.as_ref())
            .map(|reason| reason.code),
        Some(meerkat::WorkOrderReasonCode::OfferExpired),
        "{back:?}"
    );
    assert!(
        mobs.received().await.is_empty(),
        "no receiving half was written"
    );
}

/// The offer still has time when the pass begins. The counterpart lookup
/// returns empty at the deadline. With only a title disclosed, publishing
/// it then would create a receiving order that could never expire.
#[tokio::test]
async fn an_offer_that_expires_during_the_counterpart_lookup_never_crosses() {
    let mut mobs = TwoMobs::seated().await;
    mobs.declared.push_str("disclose = [\"title\"]\n");
    mobs.apply().await;
    let host = mobs.host.work_order_host();
    host.hold_the_carrier(true);
    let (offer, until) = offer_across_until("count the vault", "liaison-offers", 3600);
    let offered = mobs
        .at_the_desk("liaison", "liaison-offers", "workgraph_order_offer", offer)
        .await;
    assert!(offered.contains("committed"), "the offer across: {offered}");
    assert_eq!(mobs.sent().await[0].state, meerkat::WorkOrderState::Offered);
    assert!(chrono::Utc::now() < until);
    host.carrier
        .lookup_finished_at
        .set(until)
        .expect("first lookup");
    host.hold_the_carrier(false);
    host.carry().await;

    let back = &mobs.sent().await[0];
    assert_eq!(back.state, meerkat::WorkOrderState::Declined, "{back:?}");
    assert_eq!(
        last_reason_of(back).map(|reason| reason.code),
        Some(meerkat::WorkOrderReasonCode::OfferExpired),
    );
    assert!(
        mobs.received().await.is_empty(),
        "no receiving half was written"
    );
}

/// Two mobs whose pair is declared with the line `disclose`, applied; the
/// liaison offers work across with a description and terms of its own, and
/// the teller has it pending: the sending half and the receiving half.
async fn carried_under(
    disclose: &str,
) -> (TwoMobs, meerkat::WorkOrderRead, meerkat::WorkOrderRead) {
    let mut mobs = TwoMobs::seated().await;
    mobs.declared.push_str(disclose);
    mobs.declared.push('\n');
    let applied = mobs.apply().await;
    assert_eq!(applied["outcome"], "applied", "{applied}");
    let mut offer = TwoMobs::offer_across("count the vault", "liaison-offers");
    offer["subject"]["proposed"]["description"] = json!("the night shift left the door open");
    offer["terms"] = json!({ "holder_lease_seconds": 600, "note": "before the audit" });
    let offered = mobs
        .at_the_desk("liaison", "liaison-offers", "workgraph_order_offer", offer)
        .await;
    assert!(offered.contains("committed"), "the offer across: {offered}");
    let received = the_order_in(
        &mobs.host,
        &mobs.vault,
        "teller",
        meerkat::WorkOrderState::Offered,
    )
    .await;
    let sent = mobs.sent().await.remove(0);
    (mobs, sent, received)
}

/// The proposed item of an order that was not accepted yet.
fn proposed(order: &meerkat::WorkOrderRead) -> &meerkat::ProposedWorkItem {
    match &order.subject {
        meerkat::WorkOrderSubject::Proposed(item) => item,
        other => panic!("the order proposes an item: {other:?}"),
    }
}

/// Only what a pair discloses crosses. The liaison's offer has a title, a
/// description and terms; its own half keeps all three. Under a pair that
/// discloses the title alone the teller's half has the title and neither
/// the description nor the terms; under a pair that discloses nothing it
/// has a title that names the pair and nothing of the work. A pair that
/// names no `disclose` carries all three.
#[tokio::test]
async fn an_offer_across_carries_only_the_fields_its_pair_discloses() {
    let (mobs, sent, received) = carried_under("disclose = [\"title\"]").await;
    assert_eq!(
        proposed(&sent).description.as_deref(),
        Some("the night shift left the door open"),
        "the offerer's own half keeps what it wrote"
    );
    assert_eq!(sent.terms.note.as_deref(), Some("before the audit"));
    assert_eq!(proposed(&received).title, "count the vault");
    assert_eq!(proposed(&received).description, None, "{received:?}");
    assert!(received.terms.is_empty(), "{received:?}");
    // The whole orders are asked for: what is not disclosed is shown
    // absent from everything the list can answer, not only from its short
    // rows.
    let pending = mobs
        .at_the_vault(
            "pending",
            "workgraph_order_pending",
            json!({ "answer": "full" }),
        )
        .await;
    assert!(
        pending.contains("count the vault")
            && !pending.contains("the night shift left the door open")
            && !pending.contains("before the audit"),
        "the teller's pending: {pending}"
    );
    let read = mobs
        .at_the_vault(
            "acceptor-reads",
            "workgraph_order_get",
            json!({ "order_id": received.id }),
        )
        .await;
    assert!(
        read.contains("count the vault")
            && !read.contains("the night shift left the door open")
            && !read.contains("before the audit")
            && !read.contains("holder_lease_seconds"),
        "the teller's read of its order: {read}"
    );

    let (mobs, _, received) = carried_under("disclose = []").await;
    assert_eq!(
        proposed(&received).title,
        format!("Work offered under {ACROSS}"),
        "{received:?}"
    );
    assert_eq!(proposed(&received).description, None, "{received:?}");
    assert!(received.terms.is_empty(), "{received:?}");
    // The whole orders again, for the same reason.
    let pending = mobs
        .at_the_vault(
            "pending",
            "workgraph_order_pending",
            json!({ "answer": "full" }),
        )
        .await;
    let read = mobs
        .at_the_vault(
            "acceptor-reads",
            "workgraph_order_get",
            json!({ "order_id": received.id }),
        )
        .await;
    for shown in [&pending, &read] {
        assert!(
            shown.contains(received.id.as_str())
                && !shown.contains("count the vault")
                && !shown.contains("the night shift left the door open")
                && !shown.contains("before the audit")
                && !shown.contains("holder_lease_seconds"),
            "what the teller is shown of an offer that discloses nothing: {shown}"
        );
    }

    for all_three in ["disclose = [\"title\", \"description\", \"terms\"]", ""] {
        let (_mobs, sent, received) = carried_under(all_three).await;
        assert_eq!(proposed(&received), proposed(&sent), "{all_three}");
        assert_eq!(received.terms, sent.terms, "{all_three}");
        assert_eq!(
            received.terms.holder_lease_seconds,
            Some(600),
            "{all_three}"
        );
    }
}

/// A name in `disclose` that this release does not know is refused at the
/// apply, with nothing applied: it is never read as "disclose less" or
/// "disclose more". The same pair without it is applied afterwards.
#[tokio::test]
async fn an_apply_refuses_a_disclosed_field_it_does_not_know() {
    let mobs = TwoMobs::seated().await;
    let unknown = format!("{}disclose = [\"title\", \"evidence\"]\n", mobs.declared);
    let refused = stdio(&mobs.host, APPLY, json!({ "declaration": unknown })).await;
    error(&refused);
    let read = stdio(&mobs.host, GET, json!({})).await;
    assert_eq!(
        result(&read)["pairs"],
        json!([]),
        "nothing was applied: {read}"
    );
    let applied = mobs.apply().await;
    assert_eq!(applied["outcome"], "applied", "{applied}");
}

/// `disclose` is literal, the time included. Under a pair that discloses
/// the title alone the liaison's offer states a time, and the teller's half
/// states none. The time passes: no pass ends either half, and the
/// teller's accept after it is admitted and comes back to the liaison.
#[tokio::test]
async fn an_offer_whose_terms_are_not_disclosed_has_no_time_on_the_other_side() {
    let mut mobs = TwoMobs::seated().await;
    mobs.declared.push_str("disclose = [\"title\"]\n");
    let applied = mobs.apply().await;
    assert_eq!(applied["outcome"], "applied", "{applied}");
    let (offer, until) = offer_across_until("count the vault", "liaison-offers", 8);
    let offered = mobs
        .at_the_desk("liaison", "liaison-offers", "workgraph_order_offer", offer)
        .await;
    assert!(offered.contains("committed"), "the offer across: {offered}");
    let received = the_order_in(
        &mobs.host,
        &mobs.vault,
        "teller",
        meerkat::WorkOrderState::Offered,
    )
    .await;
    assert_eq!(received.terms.offer_expires_at, None, "{received:?}");
    assert!(
        mobs.sent().await[0].terms.offer_expires_at.is_some(),
        "the offerer's own half states its time"
    );

    past(until).await;
    for _ in 0..2 {
        mobs.host.work_order_host().carry().await;
    }
    assert_eq!(
        the_order_of(&mobs.host, &mobs.vault, "teller", &received.id)
            .await
            .state,
        meerkat::WorkOrderState::Offered,
        "the receiving half is not ended when the sending half's time passes"
    );
    assert_eq!(mobs.sent().await[0].state, meerkat::WorkOrderState::Offered);

    let accepted = mobs
        .at_the_vault(
            "accept",
            "workgraph_order_accept",
            json!({
                "order_id": received.id,
                "expected_version": received.version,
                "input_key": "teller-accepts",
            }),
        )
        .await;
    assert!(accepted.contains("committed"), "the accept: {accepted}");
    the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Accepted,
    )
    .await;
}

/// The teller accepts the work the liaison offered across and holds its item.
/// While the teller sits in its seat an operator of its mob ends nothing.
/// The teller is placed again, and the operator acts before a pass of the
/// carrier has run (the pass the end of the seat asks for goes by held: it
/// would end the half first, and the order alone). The operator ends the
/// order in the teller's mob through the order door: it reads severed with
/// the cause that its party's seat ended, and its item is released there.
/// The carrier then ends the liaison's half by the other side's own sever of
/// it: the liaison reads its order severed with the same cause. Passes after
/// that write nothing.
#[tokio::test]
async fn an_operators_sever_of_work_whose_holder_is_gone_reaches_the_offerer_with_its_cause() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    let (_, received) = mobs
        .offered_and_carried("count the vault", "liaison-offers")
        .await;
    let accepted = mobs
        .at_the_vault(
            "accept",
            "workgraph_order_accept",
            json!({
                "order_id": received.id,
                "expected_version": received.version,
                "input_key": "teller-accepts",
            }),
        )
        .await;
    assert!(accepted.contains("committed"), "the accept: {accepted}");
    let held = the_order_in(
        &mobs.host,
        &mobs.vault,
        "teller",
        meerkat::WorkOrderState::Accepted,
    )
    .await;
    let sent = the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Accepted,
    )
    .await;
    let meerkat::WorkOrderSubject::Item { item_id, .. } = &held.subject else {
        panic!("the accepted receiving half names the item it created: {held:?}");
    };
    let sever = |key: &str| {
        naming(
            json!({
                "operation_key": key,
                "order_id": held.id,
                "expected_version": held.version,
            }),
            Some(&mobs.vault),
        )
    };

    let early = stdio(&mobs.host, SEVER, sever("operator-severs-early")).await;
    assert_eq!(
        error(&early)["data"]["kind"],
        "order_state_mismatch",
        "{early}"
    );
    assert_eq!(
        mobs.sent().await[0].state,
        meerkat::WorkOrderState::Accepted
    );

    // No pass of the carrier runs from here until the operator has
    // acted. The pass the accept's way back asked for is let end before
    // the carrier is held, and the pass the end of the seat asks for goes
    // by held.
    mobs.host.work_order_host().carry().await;
    let asked = mobs.host.work_order_host().seat_end_asks();
    mobs.host.work_order_host().hold_the_carrier(true);
    let (vault, _, _) = graph_of(&mobs.host, &mobs.vault).await;
    Box::pin(vault.respawn(meerkat_mob::AgentIdentity::from("teller"), None))
        .await
        .expect("the teller is placed again");
    the_seat_end_pass_went_by(&mobs.host, asked).await;
    let severed = stdio(&mobs.host, SEVER, sever("operator-severs")).await;
    assert_eq!(result(&severed)["outcome"], "committed", "{severed}");
    mobs.host.work_order_host().hold_the_carrier(false);
    mobs.host.work_order_host().carry().await;
    let read = stdio(
        &mobs.host,
        ORDER,
        naming(json!({ "order_id": held.id }), Some(&mobs.vault)),
    )
    .await;
    let read = result(&read);
    assert_eq!(read["state"], "severed", "{read}");
    assert_eq!(
        read["decisions"]
            .as_array()
            .and_then(|decisions| decisions.last())
            .map(|decision| decision["sever_cause"].clone()),
        Some(json!("party_seat_ended")),
        "{read}"
    );
    let item = item_in(&mobs.host, &mobs.vault, item_id).await;
    assert_eq!(
        item["claim"],
        Value::Null,
        "the item of the holder that is gone is released: {item}"
    );

    let back = the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Severed,
    )
    .await;
    assert_eq!(back.id, sent.id);
    assert_eq!(
        back.decisions
            .last()
            .and_then(|decision| decision.sever_cause),
        Some(meerkat::WorkOrderSeverCause::PartySeatEnded),
        "{back:?}"
    );
    let shown = mobs
        .at_the_desk(
            "liaison",
            "offerer-reads",
            "workgraph_order_get",
            json!({ "order_id": sent.id }),
        )
        .await;
    assert!(
        shown.contains("severed") && shown.contains("party_seat_ended"),
        "the liaison's read of its severed order: {shown}"
    );
    for _ in 0..2 {
        mobs.host.work_order_host().carry().await;
    }
    assert_eq!(
        mobs.sent().await[0].version,
        back.version,
        "nothing more was written"
    );
}

/// The order `id` of the mob `mob_id` as the host's door reads it: the read
/// of a half whose holder holds no seat any more and reads nothing itself.
async fn the_order_at_the_door(
    host: &UnifiedRuntime,
    mob_id: &MobId,
    id: &meerkat::WorkOrderId,
) -> Value {
    let read = stdio(host, ORDER, naming(json!({ "order_id": id }), Some(mob_id))).await;
    result(&read).clone()
}

/// [`the_order_at_the_door`], once the order reads `state`: a fact the
/// host's carrier writes by itself, waited for a quarter of a minute. No
/// pass is asked for here.
async fn the_order_at_the_door_once(
    host: &UnifiedRuntime,
    mob_id: &MobId,
    id: &meerkat::WorkOrderId,
    state: &str,
) -> Value {
    for _ in 0..600 {
        let read = the_order_at_the_door(host, mob_id, id).await;
        if read["state"] == state {
            return read;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let read = the_order_at_the_door(host, mob_id, id).await;
    panic!(
        "the order reads {state}: not within a quarter of a minute; it reads {read}; the carrier: {:?}",
        host.work_order_host().carrier_notes()
    );
}

/// The cause the last decision of the order `read` (a door's read) states
/// for a sever.
fn sever_cause_at_the_door(read: &Value) -> Option<Value> {
    read["decisions"]
        .as_array()
        .and_then(|decisions| decisions.last())
        .map(|decision| decision["sever_cause"].clone())
}

/// The liaison's offer across is accepted by the teller, and the teller is
/// then retired while no pass of the carrier runs: the sending half, the
/// receiving half as the teller held it, and the item it claimed. The
/// retirement is on the mob's record, and the carrier is still held.
async fn accepted_and_its_holder_retired(
    mobs: &TwoMobs,
) -> (meerkat::WorkOrderRead, meerkat::WorkOrderRead, WorkItemId) {
    let (offered, held, item_id) = accepted_across(mobs).await;
    // The pass the accept's way back asked for is let end, and no pass
    // runs from here on until the row lets the carrier go.
    mobs.host.work_order_host().carry().await;
    mobs.host.work_order_host().hold_the_carrier(true);
    // The sending half as it stands accepted, with its version.
    let sent = the_order_of(&mobs.host, &mobs.desk, "liaison", &offered.id).await;
    assert_eq!(sent.state, meerkat::WorkOrderState::Accepted);
    let (vault, _, facts) = graph_of(&mobs.host, &mobs.vault).await;
    let teller = member_key(&mobs.vault, "teller");
    Box::pin(vault.retire(meerkat_mob::AgentIdentity::from("teller")))
        .await
        .expect("the teller is retired");
    for _ in 0..400 {
        if facts.member_seat(&teller).await == WorkMemberSeatFact::NoSeat {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(
        facts.member_seat(&teller).await == WorkMemberSeatFact::NoSeat,
        "the roster holds no teller"
    );
    (sent, held, item_id)
}

/// Across a pair a holder's ended seat ends the ORDER, and nothing of the
/// holder's custody. The teller accepts the work the liaison offered across
/// and holds its item; the teller is retired, and the retirement itself
/// ends nothing. A pass of the carrier ends the teller's half by the other
/// side's own sever of it, and the liaison's half the same way: both read
/// severed with the cause that a party's seat ended. The item in the
/// teller's mob, with its claim, and every item and attention binding the
/// doors of both mobs list are the same documents before and after: the
/// teller's mob goes on with them under its own lease and retirement
/// rules. Passes after that write nothing more.
#[tokio::test]
async fn work_whose_holder_was_retired_is_ended_on_both_sides_and_the_item_stays_as_it_was() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    let (sent, held, item_id) = accepted_and_its_holder_retired(&mobs).await;

    // The retirement itself ended nothing, on either side.
    let before_the_pass = the_order_at_the_door(&mobs.host, &mobs.vault, &held.id).await;
    assert_eq!(before_the_pass["state"], "accepted", "{before_the_pass}");
    assert_eq!(
        the_order_of(&mobs.host, &mobs.desk, "liaison", &sent.id)
            .await
            .state,
        meerkat::WorkOrderState::Accepted
    );
    let item_before = item_in(&mobs.host, &mobs.vault, &item_id).await;
    assert_eq!(
        item_before["claim"]["owner"]["key"],
        serde_json::to_value(member_key(&mobs.vault, "teller")).expect("the teller's key"),
        "the retired teller's claim stands: {item_before}"
    );
    let stores_before = (
        items_and_attention(&mobs.host, &mobs.desk).await,
        items_and_attention(&mobs.host, &mobs.vault).await,
    );

    mobs.host.work_order_host().hold_the_carrier(false);
    mobs.host.work_order_host().carry().await;

    let ended = the_order_at_the_door(&mobs.host, &mobs.vault, &held.id).await;
    assert_eq!(
        ended["state"],
        "severed",
        "the teller's half after the pass: {ended}; the carrier: {:?}",
        mobs.host.work_order_host().carrier_notes()
    );
    assert_eq!(
        sever_cause_at_the_door(&ended),
        Some(json!("party_seat_ended")),
        "{ended}"
    );
    let back = the_order_of(&mobs.host, &mobs.desk, "liaison", &sent.id).await;
    assert_eq!(
        back.state,
        meerkat::WorkOrderState::Severed,
        "the liaison's half after the pass: {back:?}"
    );
    assert_eq!(
        back.decisions
            .last()
            .and_then(|decision| decision.sever_cause),
        Some(meerkat::WorkOrderSeverCause::PartySeatEnded),
        "{back:?}"
    );

    // The order alone ended: the item, its claim and its revision, and
    // every item and attention binding of both mobs, are as they were.
    let item_after = item_in(&mobs.host, &mobs.vault, &item_id).await;
    assert_eq!(
        item_after, item_before,
        "the item, its claim and its revision are as they were"
    );
    let stores_after = (
        items_and_attention(&mobs.host, &mobs.desk).await,
        items_and_attention(&mobs.host, &mobs.vault).await,
    );
    assert_eq!(
        stores_after, stores_before,
        "every item and every attention binding of both mobs is as it was"
    );

    // A pass that is repeated writes nothing twice.
    for _ in 0..2 {
        mobs.host.work_order_host().carry().await;
    }
    assert_eq!(
        the_order_of(&mobs.host, &mobs.desk, "liaison", &sent.id)
            .await
            .version,
        back.version,
        "nothing more was written to the liaison's half"
    );
    assert_eq!(
        the_order_at_the_door(&mobs.host, &mobs.vault, &held.id).await["version"],
        ended["version"],
        "nothing more was written to the teller's half"
    );
}

/// The end of a holder's seat starts the pass that ends its order: no
/// apply, no moved order and no pass asked for here. The teller accepts
/// the work the liaison offered across and is retired. Both halves come to
/// read severed with the cause that a party's seat ended, and the item in
/// the teller's mob is the document it was before the retirement, with
/// the retired teller's claim.
#[tokio::test]
async fn work_whose_holder_was_retired_is_ended_when_the_seat_ends_with_no_pass_asked_for() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    let (offered, held, item_id) = accepted_across(&mobs).await;
    // The pass the accept's way back asked for is let end: what follows
    // is moved by the end of the seat alone.
    mobs.host.work_order_host().carry().await;
    let item_before = item_in(&mobs.host, &mobs.vault, &item_id).await;

    let (vault, _, _) = graph_of(&mobs.host, &mobs.vault).await;
    Box::pin(vault.retire(meerkat_mob::AgentIdentity::from("teller")))
        .await
        .expect("the teller is retired");

    let ended = the_order_at_the_door_once(&mobs.host, &mobs.vault, &held.id, "severed").await;
    assert_eq!(
        sever_cause_at_the_door(&ended),
        Some(json!("party_seat_ended")),
        "{ended}"
    );
    let back = the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Severed,
    )
    .await;
    assert_eq!(back.id, offered.id);
    assert_eq!(
        back.decisions
            .last()
            .and_then(|decision| decision.sever_cause),
        Some(meerkat::WorkOrderSeverCause::PartySeatEnded),
        "{back:?}"
    );
    let item_after = item_in(&mobs.host, &mobs.vault, &item_id).await;
    assert_eq!(
        item_after, item_before,
        "the item is the document it was before the retirement"
    );
    assert_eq!(
        item_after["claim"]["owner"]["key"],
        serde_json::to_value(member_key(&mobs.vault, "teller")).expect("the teller's key"),
        "the retired teller's claim stands: {item_after}"
    );
}

/// Nothing is ended on an end the host cannot read. The teller holds the
/// work and is retired; while the roster of its mob is being changed the
/// host cannot read whether the seat ended, and a pass of the carrier
/// writes nothing: both halves stay accepted at their versions. Once the
/// change is over, the next pass ends both. The carrier is let go only
/// for those two passes, so that no other pass runs between them.
#[tokio::test]
async fn work_whose_holders_seat_end_cannot_be_read_stays_accepted_until_it_can() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    let (sent, held, _) = accepted_and_its_holder_retired(&mobs).await;
    let before_the_pass = the_order_at_the_door(&mobs.host, &mobs.vault, &held.id).await;
    assert_eq!(before_the_pass["state"], "accepted", "{before_the_pass}");

    let (vault, _, _) = graph_of(&mobs.host, &mobs.vault).await;
    let changing = vault.hold_roster_write_for_test().await;
    mobs.host.work_order_host().hold_the_carrier(false);
    mobs.host.work_order_host().carry().await;
    mobs.host.work_order_host().hold_the_carrier(true);
    drop(changing);
    let unread = the_order_at_the_door(&mobs.host, &mobs.vault, &held.id).await;
    assert_eq!(
        (&unread["state"], &unread["version"]),
        (&before_the_pass["state"], &before_the_pass["version"]),
        "a pass that could not read the seat's end wrote nothing to the teller's half"
    );
    let still = the_order_of(&mobs.host, &mobs.desk, "liaison", &sent.id).await;
    assert_eq!(still.state, meerkat::WorkOrderState::Accepted);
    assert_eq!(
        still.version, sent.version,
        "nor anything to the liaison's half"
    );

    mobs.host.work_order_host().hold_the_carrier(false);
    mobs.host.work_order_host().carry().await;
    let ended = the_order_at_the_door(&mobs.host, &mobs.vault, &held.id).await;
    assert_eq!(
        ended["state"],
        "severed",
        "the teller's half once the end can be read: {ended}; the carrier: {:?}",
        mobs.host.work_order_host().carrier_notes()
    );
    assert_eq!(
        sever_cause_at_the_door(&ended),
        Some(json!("party_seat_ended")),
        "{ended}"
    );
    let back = the_order_of(&mobs.host, &mobs.desk, "liaison", &sent.id).await;
    assert_eq!(back.state, meerkat::WorkOrderState::Severed, "{back:?}");
}

/// The seat the host answers for the member `key`, asked with a bound: the
/// host's answer reads the roster. An answer that is not given within 20 s
/// fails the row and says where the row stood (`stood`).
async fn the_hosts_seat_answer(
    facts: &dyn WorkOrderHostFacts,
    key: &WorkOwnerKey,
    stood: &str,
) -> WorkMemberSeatFact {
    tokio::time::timeout(std::time::Duration::from_secs(20), facts.member_seat(key))
        .await
        .unwrap_or_else(|_| {
            panic!(
                "the host's answer about a member's seat was not given within 20 s ({stood}): \
                 the host's answer reads the roster"
            )
        })
}

/// What `asked` answers, asked with a bound: an answer that is not given
/// within `seconds` fails the row and says what was asked (`what`).
async fn answered_within<T>(
    seconds: u64,
    what: &str,
    asked: impl std::future::Future<Output = T>,
) -> T {
    tokio::time::timeout(std::time::Duration::from_secs(seconds), asked)
        .await
        .unwrap_or_else(|_| panic!("{what}: not answered within {seconds} s"))
}

/// The pass a seat's end asks for is asked for when the mob says that the
/// seat ended, not at the first state the mob publishes of the
/// retirement. A mob puts a retirement on its record and publishes that
/// before it takes the member off its roster, and until its roster shows
/// the end its own answer about the seat is not "ended": a pass that runs
/// in between reads no end and writes nothing.
///
/// The row holds the teller's mob in between. The roster as loaded is held
/// (its read side, through the mob's own guard for a seat that stands)
/// while the teller, which holds the work offered across, is retired: the
/// retirement reaches the mob's record and waits for the roster. The host
/// was told of the seat's end by then. A pass meanwhile writes nothing,
/// and both halves stay accepted. The roster is then let go; the mob takes
/// the teller off it and publishes that. With no apply and no pass asked
/// for from there on, both halves come to read severed with the cause that
/// a party's seat ended.
///
/// The host's answer reads the roster, so the row asks the host about the
/// teller's seat only while it does not hold the roster: before the hold
/// is taken (the teller's seat), once the hold is released (no seat,
/// whether or not the retirement has ended by then), and once the teller
/// is retired (no seat). While it holds the roster it asks the mob's own
/// published answer, the carrier's counters and a pass. Every wait it
/// makes while it holds the roster has a bound of its own and fails the
/// row, by its name, where it is not answered in that time.
#[tokio::test]
async fn work_whose_holders_seat_end_the_mob_shows_late_is_ended_when_it_is_shown() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    let (offered, held, _) = accepted_across(&mobs).await;
    // The pass the accept's way back asked for is let end: what follows is
    // moved by the end of the seat alone.
    mobs.host.work_order_host().carry().await;
    let sent = the_order_of(&mobs.host, &mobs.desk, "liaison", &offered.id).await;
    assert_eq!(sent.state, meerkat::WorkOrderState::Accepted);

    let (vault, _, facts) = graph_of(&mobs.host, &mobs.vault).await;
    let teller = meerkat_mob::AgentIdentity::from("teller");
    let key = member_key(&mobs.vault, "teller");
    // The host is asked before the roster is held.
    let seat = the_hosts_seat_answer(facts.as_ref(), &key, "before the roster is held")
        .await
        .seat()
        .expect("the teller's seat");
    let generation = meerkat_mob::ids::Generation::new(seat.member_generation);
    let asked = mobs.host.work_order_host().seat_end_asks();
    let waited = mobs.host.work_order_host().seat_end_waits();
    // The mob's own answer about the teller's seat, from the state it
    // publishes: what the row asks while it holds the roster.
    let own = vault.work_order_host_facts();

    // The roster as loaded is held: the mob's guard for a seat that stands
    // keeps the roster's read side for as long as its operation runs, and
    // the operation runs until the row lets it go.
    let (holds, held_now) = tokio::sync::oneshot::channel::<()>();
    let (let_go, go) = std::sync::mpsc::channel::<()>();
    let mut roster = {
        let (vault, teller) = (vault.clone(), teller.clone());
        tokio::task::spawn_blocking(move || {
            vault.while_member_generation(&teller, generation, move || {
                let _ = holds.send(());
                let _ = go.recv();
            })
        })
    };
    answered_within(20, "the taking of the roster's hold", held_now)
        .await
        .expect("the roster holds the teller in its seat and is held as loaded");

    // The retirement waits for the roster, which the row holds through the
    // steps below, each with a bound of its own.
    let retired = answered_within(
        180,
        "the teller's retirement, which waits for the roster the row holds and lets go",
        async { Box::pin(vault.retire(teller.clone())).await },
    );
    let in_between = Box::pin(async {
        // The retirement is under way: by the mob's own published answer
        // the teller has no seat to act from.
        let own_answer = "the mob's own published answer about the teller's seat while the \
                          roster is held";
        for _ in 0..800 {
            let seated =
                answered_within(20, own_answer, WorkOrderHostFacts::member_seat(&own, &key)).await;
            if seated == WorkMemberSeatFact::NoSeat {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert!(
            answered_within(20, own_answer, WorkOrderHostFacts::member_seat(&own, &key)).await
                == WorkMemberSeatFact::NoSeat,
            "the teller's retirement is under way"
        );
        // Its last step is on the mob's record, and the mob published it.
        let settled = answered_within(
            30,
            "the wait for the retirement to reach the mob's record while the roster is held",
            vault.wait_member_lifecycle_settled(&teller, std::time::Duration::from_secs(20)),
        )
        .await
        .expect("the mob's published state is read");
        assert_ne!(
            settled,
            meerkat_mob::MemberLifecycleSettlement::StillInFlight,
            "the retirement reached the mob's record while its roster was held as loaded"
        );
        // The roster still holds the teller: the mob does not say that the
        // seat ended.
        assert_ne!(
            vault.member_generation_ended(&teller, generation),
            meerkat_mob::MemberGenerationEnd::Ended,
            "the mob does not say that a seat ended while its roster holds the member in it"
        );
        // The host was told of the seat's end: it asked for a pass and the
        // pass has started, or it waits for the mob to say that the seat
        // ended.
        let mut told = false;
        for _ in 0..800 {
            let carrier = mobs.host.work_order_host();
            told = (carrier.seat_end_asks() > asked && !carrier.pass_owed())
                || carrier.seat_end_waits() > waited;
            if told {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert!(told, "the host was told of the seat's end");
        // A pass now cannot read the seat's end and writes nothing. It runs
        // after any pass that was asked for before it.
        tokio::time::timeout(
            std::time::Duration::from_secs(20),
            mobs.host.work_order_host().carry(),
        )
        .await
        .expect("a pass ends while the roster is held as loaded");
        let still = answered_within(
            20,
            "the read of the sending half as the offering mob's liaison while the accepting mob's \
             roster is held",
            the_order_of(&mobs.host, &mobs.desk, "liaison", &offered.id),
        )
        .await;
        assert_eq!(
            (still.state, still.version),
            (meerkat::WorkOrderState::Accepted, sent.version),
            "a pass that could not read the seat's end wrote nothing to the sending half"
        );
        // The roster is let go: the mob takes the teller off it.
        let_go.send(()).expect("the roster's hold is let go");
        assert_eq!(
            answered_within(
                20,
                "the end of the roster's hold once it was let go",
                &mut roster
            )
            .await
            .expect("the hold of the roster ended"),
            meerkat_mob::RosterGuard::Ran(()),
            "the roster was held as loaded"
        );
        // The hold is released, and the host is asked from here on. Whether
        // or not the retirement has ended by now, it answers no seat.
        assert!(
            the_hosts_seat_answer(facts.as_ref(), &key, "once the roster's hold was released")
                .await
                == WorkMemberSeatFact::NoSeat,
            "the host answers no seat for a member whose retirement is under way or has ended"
        );
    });
    let (retired, ()) = tokio::join!(retired, in_between);
    retired.expect("the teller is retired");
    assert!(
        the_hosts_seat_answer(facts.as_ref(), &key, "once the teller was retired").await
            == WorkMemberSeatFact::NoSeat,
        "the host answers no seat for the retired teller"
    );

    // No apply and no pass asked for from here on: the end the mob shows
    // now is what ends the work.
    let ended = the_order_at_the_door_once(&mobs.host, &mobs.vault, &held.id, "severed").await;
    assert_eq!(
        sever_cause_at_the_door(&ended),
        Some(json!("party_seat_ended")),
        "{ended}"
    );
    let back = the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Severed,
    )
    .await;
    assert_eq!(back.id, offered.id);
    assert_eq!(
        back.decisions
            .last()
            .and_then(|decision| decision.sever_cause),
        Some(meerkat::WorkOrderSeverCause::PartySeatEnded),
        "{back:?}"
    );
}

/// A host answer that reads a mob's roster, asked while a change of that
/// roster is in progress, is given once the change is made and not before.
///
/// The row holds the roster of the teller's mob as loaded (its read side,
/// through the mob's own guard for a seat that stands) and retires the
/// teller. The retirement reaches the mob's record; its change of the
/// roster follows and waits for the hold. The host is asked about the
/// teller's seat again and again, each ask in a task of its own: an ask
/// made before the change waits is answered at once, with no seat, and the
/// first ask that is not answered within 2 s is kept. While the hold
/// stands, the kept ask is given no answer for 3 s more. The hold is then
/// let go: the kept ask is answered within 20 s, with no seat, and the
/// retirement ends.
///
/// The teller stands as the teller of the row above does: it accepted
/// work offered across, and the pass the accept's way back asked for was
/// let end. So the two rows retire a member of the same standing, and the
/// retirement reaches the mob's record while the roster is held.
///
/// Why the row needs that: the members of these rows run autonomously,
/// and their mob starts a first turn for each member it seats. Until that
/// turn has ended the member owes it, and the retirement of a member that
/// owes it begins by calling it off, which changes the roster: under the
/// row's hold such a retirement waits before it reaches the mob's record,
/// and the row's own requirement of that fails. The turn in which the
/// teller accepts the work comes after its first turn, so a teller that
/// accepted work owes none.
///
/// Two stated times carry the row. Within 2 s an ask that does not wait is
/// answered: it reads the state the mob publishes and one entry of its
/// roster. For 3 s the kept ask is watched to stay unanswered while the
/// hold stands. Every other wait of the row is a bound: it fails the row,
/// by its name, where it is not answered in its time. A row in which no
/// ask comes to wait fails and says so.
#[tokio::test]
async fn a_host_answer_asked_while_the_roster_changes_is_given_once_the_change_is_made() {
    // An ask that is not answered within this time waits.
    let answered_at_once = std::time::Duration::from_secs(2);
    // How long the kept ask is watched while the roster's hold stands.
    let watched = std::time::Duration::from_secs(3);

    let mobs = TwoMobs::seated().await;
    // The teller accepted work offered across, and the pass the accept's
    // way back asked for is let end, as in the row above.
    mobs.apply().await;
    let _accepted = accepted_across(&mobs).await;
    mobs.host.work_order_host().carry().await;
    let (vault, _, facts) = graph_of(&mobs.host, &mobs.vault).await;
    let teller = meerkat_mob::AgentIdentity::from("teller");
    let key = member_key(&mobs.vault, "teller");
    // The host is asked before the roster is held: the teller's seat.
    let seat = the_hosts_seat_answer(facts.as_ref(), &key, "before the roster is held")
        .await
        .seat()
        .expect("the teller's seat");
    let generation = meerkat_mob::ids::Generation::new(seat.member_generation);
    // The mob's own answer about the teller's seat, from the state it
    // publishes.
    let own = vault.work_order_host_facts();

    // The roster as loaded is held: the mob's guard for a seat that stands
    // keeps the roster's read side for as long as its operation runs, and
    // the operation runs until the row lets it go.
    let (holds, held_now) = tokio::sync::oneshot::channel::<()>();
    let (let_go, go) = std::sync::mpsc::channel::<()>();
    let mut roster = {
        let (vault, teller) = (vault.clone(), teller.clone());
        tokio::task::spawn_blocking(move || {
            vault.while_member_generation(&teller, generation, move || {
                let _ = holds.send(());
                let _ = go.recv();
            })
        })
    };
    answered_within(20, "the taking of the roster's hold", held_now)
        .await
        .expect("the roster holds the teller in its seat and is held as loaded");

    // The retirement waits for the roster, which the row holds through the
    // steps below, each with a bound of its own.
    let retired = answered_within(
        180,
        "the teller's retirement, which waits for the roster the row holds and lets go",
        async { Box::pin(vault.retire(teller.clone())).await },
    );
    let in_between = Box::pin(async {
        // The retirement is under way: by the mob's own published answer
        // the teller has no seat to act from.
        let own_answer = "the mob's own published answer about the teller's seat while the \
                          roster is held";
        for _ in 0..800 {
            let seated =
                answered_within(20, own_answer, WorkOrderHostFacts::member_seat(&own, &key)).await;
            if seated == WorkMemberSeatFact::NoSeat {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert!(
            answered_within(20, own_answer, WorkOrderHostFacts::member_seat(&own, &key)).await
                == WorkMemberSeatFact::NoSeat,
            "the teller's retirement is under way"
        );
        // Its last step is on the mob's record, and the mob published it:
        // the change of the roster is what the retirement has left to make.
        let settled = answered_within(
            30,
            "the wait for the retirement to reach the mob's record while the roster is held",
            vault.wait_member_lifecycle_settled(&teller, std::time::Duration::from_secs(20)),
        )
        .await
        .expect("the mob's published state is read");
        assert_ne!(
            settled,
            meerkat_mob::MemberLifecycleSettlement::StillInFlight,
            "the retirement reached the mob's record while its roster was held as loaded"
        );

        // The host is asked about the teller's seat again and again, each
        // ask in a task of its own. An ask made before the change of the
        // roster waits for the hold is answered at once. The first ask
        // that is not answered in that time is kept.
        let mut asks = 0_u32;
        let mut slowest = std::time::Duration::ZERO;
        let mut kept = loop {
            assert!(
                asks < 1200,
                "the change of the roster never came to wait for the roster's hold: each of \
                 {asks} asks of the host about the teller's seat was answered within \
                 {answered_at_once:?} (the slowest in {slowest:?})"
            );
            asks += 1;
            let asked_at = std::time::Instant::now();
            let mut ask = tokio::spawn({
                let (facts, key) = (Arc::clone(&facts), key.clone());
                async move { facts.member_seat(&key).await }
            });
            let Ok(answer) = tokio::time::timeout(answered_at_once, &mut ask).await else {
                break ask;
            };
            slowest = slowest.max(asked_at.elapsed());
            assert!(
                answer.expect("the task of an ask ended") == WorkMemberSeatFact::NoSeat,
                "the host answers no seat for a member whose retirement is under way"
            );
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        };
        // While the roster's hold stands the kept ask is given no answer.
        if let Ok(early) = tokio::time::timeout(watched, &mut kept).await {
            panic!(
                "the host's answer about the teller's seat, not given within \
                 {answered_at_once:?}, was given while the roster's hold stood, before the \
                 change of the roster was made: {early:?} (ask {asks}; the slowest ask \
                 answered before it took {slowest:?})"
            );
        }
        assert!(
            !roster.is_finished() && !kept.is_finished(),
            "the roster's hold stands and the kept ask is unanswered where the hold is let go"
        );
        // The roster is let go: the mob takes the teller off it.
        let_go.send(()).expect("the roster's hold is let go");
        assert_eq!(
            answered_within(
                20,
                "the end of the roster's hold once it was let go",
                &mut roster
            )
            .await
            .expect("the hold of the roster ended"),
            meerkat_mob::RosterGuard::Ran(()),
            "the roster was held as loaded"
        );
        // The change of the roster is made, and the kept ask is answered.
        let answer = answered_within(
            20,
            "the host's answer about the teller's seat, asked while the change of the roster \
             waited, once the roster's hold was let go",
            &mut kept,
        )
        .await
        .expect("the task of the kept ask ended");
        assert!(
            answer == WorkMemberSeatFact::NoSeat,
            "the host answers no seat for a member whose retirement is under way or has ended"
        );
    });
    let (retired, ()) = tokio::join!(retired, in_between);
    retired.expect("the teller is retired");
}

/// A pair has a direction: its offering members offer, and its accepting
/// member accepts. The accepting member's own offer to an offering member
/// under the pair is refused, and nothing is written in either mob's
/// graph. The pair's own direction is served as before: the liaison offers
/// and the teller accepts.
#[tokio::test]
async fn only_the_offering_side_of_a_pair_offers_under_it() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    let back = mobs
        .at_the_vault(
            "offer-back",
            "workgraph_order_offer",
            json!({
                "kind": "assign",
                "acceptor": { "kind": "counterpart", "exchange": ACROSS, "party_ref": "liaison" },
                "subject": { "proposed": { "title": "count the desk" } },
                "input_key": "teller-offers-back",
            }),
        )
        .await;
    assert!(
        back.contains("authority_not_live") && back.contains("is_error: true"),
        "the accepting member's offer under the pair: {back}"
    );
    assert!(
        mobs.received().await.is_empty(),
        "nothing was written in the accepting mob's graph"
    );
    assert!(
        mobs.sent().await.is_empty(),
        "nothing was written in the offering mob's graph"
    );

    let (_, received) = mobs
        .offered_and_carried("count the vault", "liaison-offers")
        .await;
    let accepted = mobs
        .at_the_vault(
            "accept",
            "workgraph_order_accept",
            json!({
                "order_id": received.id,
                "expected_version": received.version,
                "input_key": "teller-accepts",
            }),
        )
        .await;
    assert!(accepted.contains("committed"), "the accept: {accepted}");
    the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Accepted,
    )
    .await;
}

/// Work is accepted from the seat that offered it, not from a name. The
/// liaison offers across and is then placed again. The end of the liaison's
/// earlier seat starts a pass of the carrier by itself: with no apply and
/// no pass asked for here, the half is taken back. The teller's accept of
/// that work is refused and nothing is written: no item is created, and
/// the member that holds the liaison's name now is a party of no order. The
/// operator's next apply marks the liaison's new seat; the half stays taken
/// back and is not in the teller's pending list. An offer from the liaison's
/// new seat is accepted. (An accept that comes before that pass is refused
/// as one of work from a seat that ended:
/// `work_is_accepted_only_from_the_seat_its_half_was_written_for`.)
#[tokio::test]
async fn work_offered_from_a_seat_that_ended_is_not_accepted_and_is_taken_back() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    let (_, received) = mobs
        .offered_and_carried("count the vault", "liaison-offers")
        .await;

    let (desk, _, _) = graph_of(&mobs.host, &mobs.desk).await;
    Box::pin(desk.respawn(meerkat_mob::AgentIdentity::from("liaison"), None))
        .await
        .expect("the liaison is placed again");
    // The end of the liaison's earlier seat asked for a pass: with no apply
    // and no pass asked for here, the half written for that seat is taken
    // back.
    let mut taken_back = the_order_of(&mobs.host, &mobs.vault, "teller", &received.id).await;
    for _ in 0..600 {
        if taken_back.state == meerkat::WorkOrderState::Withdrawn {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        taken_back = the_order_of(&mobs.host, &mobs.vault, "teller", &received.id).await;
    }
    assert_eq!(
        taken_back.state,
        meerkat::WorkOrderState::Withdrawn,
        "the half written for the earlier seat is taken back when that seat ends: {taken_back:?}; the carrier: {:?}",
        mobs.host.work_order_host().carrier_notes()
    );
    let late = mobs
        .at_the_vault(
            "accept",
            "workgraph_order_accept",
            json!({
                "order_id": received.id,
                "expected_version": taken_back.version,
                "input_key": "teller-accepts",
            }),
        )
        .await;
    assert!(
        late.contains("order_state_mismatch") && late.contains("is_error: true"),
        "the accept of work that was taken back: {late}"
    );
    let still = the_order_of(&mobs.host, &mobs.vault, "teller", &received.id).await;
    assert_eq!(still.state, meerkat::WorkOrderState::Withdrawn);
    assert_eq!(still.version, taken_back.version, "nothing was written");
    assert!(
        matches!(still.subject, meerkat::WorkOrderSubject::Proposed(_)),
        "no item was created: {still:?}"
    );
    assert!(
        mobs.sent().await.is_empty(),
        "the member that holds the offering name now is a party of no order"
    );

    let applied = mobs.apply().await;
    assert_eq!(
        offerer_row(&applied, "liaison")["standing"],
        "pinned",
        "{applied}"
    );
    assert_eq!(
        the_order_of(&mobs.host, &mobs.vault, "teller", &received.id)
            .await
            .state,
        meerkat::WorkOrderState::Withdrawn,
        "the half written for the earlier seat stays taken back"
    );
    let pending = mobs
        .at_the_vault("pending", "workgraph_order_pending", json!({}))
        .await;
    assert!(
        !pending.contains(received.id.as_str()),
        "the teller's pending: {pending}"
    );

    let (_, again) = mobs
        .offered_and_carried("count the vault again", "liaison-offers-again")
        .await;
    assert_ne!(again.id, received.id);
    let accepted = mobs
        .at_the_vault(
            "accept-again",
            "workgraph_order_accept",
            json!({
                "order_id": again.id,
                "expected_version": again.version,
                "input_key": "teller-accepts-again",
            }),
        )
        .await;
    assert!(accepted.contains("committed"), "the accept: {accepted}");
    the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Accepted,
    )
    .await;
}

/// Work is accepted from the seat its half was written for, whatever seat
/// holds the offering member's name, and the operator's mark, now. The
/// liaison offers across and is placed again; the operator's apply marks the
/// liaison's new seat while no pass of the carrier runs (the pass the end of
/// the earlier seat asks for goes by held, as for a seat's end the host
/// was not told of). The teller's accept of the earlier seat's half is
/// refused and nothing is written. The next pass takes that half back.
#[tokio::test]
async fn work_is_accepted_only_from_the_seat_its_half_was_written_for() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    let (_, received) = mobs
        .offered_and_carried("count the vault", "liaison-offers")
        .await;

    // A pass that was asked for before is let end before the carrier is
    // held: none is under way when the seat ends.
    mobs.host.work_order_host().carry().await;
    let asked = mobs.host.work_order_host().seat_end_asks();
    mobs.host.work_order_host().hold_the_carrier(true);
    let (desk, _, _) = graph_of(&mobs.host, &mobs.desk).await;
    Box::pin(desk.respawn(meerkat_mob::AgentIdentity::from("liaison"), None))
        .await
        .expect("the liaison is placed again");
    the_seat_end_pass_went_by(&mobs.host, asked).await;
    let applied = mobs.apply().await;
    assert_eq!(
        offerer_row(&applied, "liaison")["standing"],
        "pinned",
        "{applied}"
    );
    let late = mobs
        .at_the_vault(
            "accept",
            "workgraph_order_accept",
            json!({
                "order_id": received.id,
                "expected_version": received.version,
                "input_key": "teller-accepts",
            }),
        )
        .await;
    assert!(
        late.contains("authority_not_live") && late.contains("is_error: true"),
        "the accept of the earlier seat's half: {late}"
    );
    let still = the_order_of(&mobs.host, &mobs.vault, "teller", &received.id).await;
    assert_eq!(still.state, meerkat::WorkOrderState::Offered);
    assert_eq!(still.version, received.version, "nothing was written");
    assert!(
        matches!(still.subject, meerkat::WorkOrderSubject::Proposed(_)),
        "no item was created: {still:?}"
    );

    mobs.host.work_order_host().hold_the_carrier(false);
    mobs.host.work_order_host().carry().await;
    assert_eq!(
        the_order_of(&mobs.host, &mobs.vault, "teller", &received.id)
            .await
            .state,
        meerkat::WorkOrderState::Withdrawn,
        "the half written for the earlier seat is taken back"
    );
}

/// A table is in force for the run that declared it. The liaison's offer
/// stands, carried to the teller. The exchange then begins again over the
/// same records as a launch that gave no declaration: the record still
/// holds the table. The teller's accept is refused and nothing is written.
/// The operator's apply in this run declares the table, and the same
/// accept, under the same key, is admitted.
#[tokio::test]
async fn work_is_not_accepted_under_a_table_this_run_did_not_declare() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    let (_, received) = mobs
        .offered_and_carried("count the vault", "liaison-offers")
        .await;

    mobs.host
        .work_order_host()
        .exchange()
        .await
        .expect("the exchange")
        .reopen_as_a_launch_without_a_declaration()
        .await;
    let read = stdio(&mobs.host, GET, json!({})).await;
    assert_eq!(result(&read)["launch"], "absent", "{read}");

    let accept = json!({
        "order_id": received.id,
        "expected_version": received.version,
        "input_key": "teller-accepts",
    });
    let refused = mobs
        .at_the_vault("accept", "workgraph_order_accept", accept.clone())
        .await;
    assert!(
        refused.contains("authority_not_live") && refused.contains("is_error: true"),
        "the accept in a run that declared no table: {refused}"
    );
    let still = the_order_of(&mobs.host, &mobs.vault, "teller", &received.id).await;
    assert_eq!(still.state, meerkat::WorkOrderState::Offered);
    assert_eq!(still.version, received.version, "nothing was written");
    assert!(
        matches!(still.subject, meerkat::WorkOrderSubject::Proposed(_)),
        "no item was created: {still:?}"
    );

    let applied = mobs.apply().await;
    assert_eq!(
        member_row(&applied, "teller")["standing"],
        "pinned",
        "{applied}"
    );
    let accepted = mobs
        .at_the_vault("accept-again", "workgraph_order_accept", accept)
        .await;
    assert!(accepted.contains("committed"), "the accept: {accepted}");
    the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Accepted,
    )
    .await;
}

/// A host that is stored: each launch is a launch of its own over one state
/// directory, as a restart of the gateway is, its mob declared over a
/// store in a file and its other mobs loaded on demand and unloaded when
/// idle. The members' model and the WorkGraph store are the same for
/// every launch.
struct StoredDesks {
    stored: StoredHost,
    desk: MobId,
    graph: Arc<dyn meerkat::WorkGraphStore>,
    model: Arc<StepCaller>,
}

impl StoredDesks {
    fn new() -> Self {
        let definition = definition("orders-desk");
        Self {
            desk: definition.id.clone(),
            stored: StoredHost::of(definition),
            graph: Arc::new(MemoryWorkGraphStore::new()),
            model: Arc::new(StepCaller::default()),
        }
    }

    /// A launch over what the earlier launches stored.
    async fn launch(&self) -> UnifiedRuntime {
        let workgraph = crate::workgraph_wiring::scoped_workgraph_service(
            Arc::clone(&self.graph),
            self.desk.as_str(),
        );
        let (spec, _, _, admission_slot) = self.stored.spec_over(|builder| {
            crate::workgraph_wiring::install_workgraph_tools(builder, &workgraph)
        });
        let model: Arc<dyn meerkat_client::LlmClient> = Arc::clone(&self.model) as _;
        let spec = spec
            .with_workgraph_service(Some(workgraph))
            .with_workgraph_admission_slot(admission_slot)
            .with_workgraph_admission_sidecar(self.stored.state_dir())
            .with_options(crate::mob_handle_runtime::MobBootstrapOptions {
                allow_ephemeral_sessions: false,
                notify_orchestrator_on_resume: true,
                default_llm_client: Some(model),
            });
        self.stored.bootstrap(spec).await
    }

    /// The member `member` of `mob_id` calls its own tool on `host`.
    async fn calls(
        &self,
        host: &UnifiedRuntime,
        mob_id: &MobId,
        member: &str,
        step: &str,
        tool: &str,
        args: Value,
    ) -> String {
        the_member_of_calls(host, mob_id, &self.model, member, step, tool, args).await
    }
}

/// Shut `host` down before a launch over the same state directory in this
/// process. The shutdown stands the root of the mob set's mobs down within
/// its terminal window, and a launch over a root still claimed is refused:
/// stand down again, bounded, until the root is released, and require that
/// it is.
async fn shut_down_for_a_launch_over_the_same_state(host: &UnifiedRuntime) {
    let released = |outcome: &crate::ChildMobStandDownOutcome| {
        matches!(
            outcome,
            crate::ChildMobStandDownOutcome::Released { .. }
                | crate::ChildMobStandDownOutcome::NotConfigured
        )
    };
    let mut stood_down = tokio::time::timeout(std::time::Duration::from_secs(30), host.shutdown())
        .await
        .expect("the runtime shuts down")
        .child_mob_stand_down;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !released(&stood_down) && std::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        stood_down = host.mob_runtime().stand_down_child_mobs(deadline).await;
    }
    assert!(
        released(&stood_down),
        "the root of the host's mobs is released for the next launch: {stood_down:?}"
    );
}

/// Have `host`'s mob set unload the mob `mob_id` once it is idle, and
/// require that it is then known and not loaded.
async fn put_to_sleep(host: &UnifiedRuntime, mob_id: &MobId) {
    for _ in 0..600 {
        set_of(host).unload_idle_mobs_for_tests().await;
        if not_loaded(host, mob_id).await {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("the mob set unloads the idle mob {mob_id} within half a minute");
}

/// The file the stored mob `mob_id` of `stored` is kept in, under the
/// state directory.
fn stored_file_of(stored: &StoredHost, mob_id: &MobId) -> std::path::PathBuf {
    crate::child_mob_storage::child_mob_databases(stored.state_dir())
        .into_iter()
        .find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.contains(mob_id.as_str()))
        })
        .expect("the stored mob's file under the state directory")
}

/// The files the store of a stored mob is kept in: the file itself and
/// the two files SQLite keeps beside a store in use, its log (`-wal`) and
/// that log's index (`-shm`).
fn store_files_of(file: &std::path::Path) -> [std::path::PathBuf; 3] {
    let beside = |suffix: &str| {
        let mut name = file.as_os_str().to_os_string();
        name.push(suffix);
        std::path::PathBuf::from(name)
    };
    [file.to_path_buf(), beside("-wal"), beside("-shm")]
}

/// What a store holds, as it stands in its files: the bytes of its file,
/// of its log and of the log's index, each `None` where the file is not
/// there.
type StoreAsItStands = [Option<Vec<u8>>; 3];

/// The store kept in `file`, as it stands in its files now.
fn store_as_it_stands(file: &std::path::Path) -> StoreAsItStands {
    store_files_of(file).map(|path| match std::fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(error) => {
            assert_eq!(
                error.kind(),
                std::io::ErrorKind::NotFound,
                "{}: {error}",
                path.display()
            );
            None
        }
    })
}

/// How long a row waits for the store of a mob that is not loaded to be
/// at rest.
const STORE_AT_REST_WITHIN: std::time::Duration = std::time::Duration::from_secs(30);

/// Bring the store kept in `file` to rest, before a row replaces it.
///
/// That the mob set lists a mob as not loaded says nothing about its
/// store's files: an operation on the store, and the store's observer,
/// can still hold the store open for a moment. The row drains this
/// process's observer of the store
/// ([`meerkat_mob::SqliteMobStores::drain_observers`]), which refuses
/// while an owner of the store or an operation on it lives, and asks
/// again until the drain says that nothing of it is left running: no
/// observer was live, or it was closed with its reads settled, every
/// worker joined and no other observer attached meanwhile. A drain that
/// does not return within 20 s, and a store that is not at rest within
/// [`STORE_AT_REST_WITHIN`], fail the row, which says what the last drain
/// answered.
///
/// The drain covers this process's observer and the operations that own
/// it. An opener that comes after it is not kept out: a row judges the
/// store it put in place afterwards.
async fn store_brought_to_rest(file: &std::path::Path) {
    let started = std::time::Instant::now();
    loop {
        let path = file.to_path_buf();
        let drained = answered_within(
            20,
            "the drain of the observer of a stored mob's store",
            tokio::task::spawn_blocking(move || {
                meerkat_mob::SqliteMobStores::drain_observers(&path)
            }),
        )
        .await
        .expect("the drain of the store's observer returns");
        let at_rest = match drained {
            Ok(meerkat_mob::SqliteMobObserverDrain::NotFound) => true,
            Ok(meerkat_mob::SqliteMobObserverDrain::Closed(report)) => {
                report.catch_up_settled
                    && report.unjoined_workers == 0
                    && report.joining_elsewhere == 0
                    && !report.replacement_registered
            }
            Err(_) => false,
        };
        if at_rest {
            return;
        }
        assert!(
            started.elapsed() < STORE_AT_REST_WITHIN,
            "the store in {} was still in use after {STORE_AT_REST_WITHIN:?}: the last drain of \
             its observer answered {drained:?}",
            file.display()
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

/// The store kept in `file`, brought to rest and taken whole: its file,
/// its log and the log's index, read while none of them moved. A store
/// that moves while it is read is read again, and the row fails where the
/// store is not there or does not stand still within two seconds.
async fn store_taken_whole(file: &std::path::Path) -> StoreAsItStands {
    store_brought_to_rest(file).await;
    for _ in 0..40 {
        let taken = store_as_it_stands(file);
        if taken[0].is_some() && store_as_it_stands(file) == taken {
            return taken;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!(
        "the store in {} is there and stands still within two seconds",
        file.display()
    );
}

/// Put `store` in the place of the store kept in `file`, whole, once that
/// store was brought to rest. SQLite reads a log that stands beside a
/// store's file with that file, whichever store wrote it, so no file of
/// the store that stood there may stay beside a file of `store`. The
/// order keeps every state on the way one store's:
///
/// 1. the log and the index of the store that stands there are removed:
///    what stands is that store's file alone, a store of its own;
/// 2. the file of `store` takes the place of that file in one step (a
///    rename of a file written beside it): what stands is the file of
///    `store` alone, a store of its own. It is another file than the one
///    a connection that is still open holds, so nothing such a connection
///    does later reaches it;
/// 3. the log of `store` and then its index are put beside it, each in
///    one step, where `store` has them.
///
/// Whoever opens the place on the way is not kept out: a row judges what
/// stands there afterwards.
async fn store_put_whole(file: &std::path::Path, store: &StoreAsItStands) {
    store_brought_to_rest(file).await;
    let [at, log, index] = store_files_of(file);
    for standing in [&log, &index] {
        if let Err(error) = std::fs::remove_file(standing) {
            assert_eq!(
                error.kind(),
                std::io::ErrorKind::NotFound,
                "{}: {error}",
                standing.display()
            );
        }
    }
    for (path, bytes) in [&at, &log, &index].into_iter().zip(store) {
        let Some(bytes) = bytes else {
            continue;
        };
        let mut staged = path.as_os_str().to_os_string();
        staged.push(".put");
        std::fs::write(&staged, bytes).expect("a file of the store is written beside its place");
        std::fs::rename(&staged, path).expect("a file of the store takes its place");
    }
}

/// A store that cannot be read: one file that is no SQLite database, and
/// neither a log nor an index.
fn a_store_that_cannot_be_read() -> StoreAsItStands {
    [Some(b"not a sqlite database".to_vec()), None, None]
}

/// Whether `host`'s mob set knows the mob `mob_id` and has not loaded it.
async fn not_loaded(host: &UnifiedRuntime, mob_id: &MobId) -> bool {
    set_of(host)
        .mob_inventory()
        .await
        .expect("the mob set's inventory")
        .dormant
        .contains(mob_id)
}

/// Work is accepted from a mob that is not loaded, and the accept loads
/// no mob. The teller offers work to the clerk of the other mob; the
/// teller's mob is then unloaded as idle. The clerk accepts: what the
/// accept stands on is read from what the teller's mob stored, and that
/// mob stays not loaded. The acceptance reaches the teller once its mob
/// is loaded again and the operator applies in that load.
#[tokio::test]
async fn work_from_a_mob_that_is_not_loaded_is_accepted_without_loading_it() {
    const BACK: &str = "vault-to-desk";
    let desks = StoredDesks::new();
    let host = desks.launch().await;
    let desk = desks.desk.clone();
    let vault = second_mob(&host, definition("orders-vault")).await;
    seated(&host, &desk, "clerk", BTreeMap::new()).await;
    seated(&host, &vault, "teller", BTreeMap::new()).await;
    let declared = pair_between(1, BACK, &vault, &["teller"], &desk, "clerk");
    let applied = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    assert_eq!(
        member_row(result(&applied), "clerk")["standing"],
        "pinned",
        "{applied}"
    );

    let offered = desks
        .calls(
            &host,
            &vault,
            "teller",
            "teller-offers",
            "workgraph_order_offer",
            json!({
                "kind": "assign",
                "acceptor": { "kind": "counterpart", "exchange": BACK, "party_ref": "clerk" },
                "subject": { "proposed": { "title": "count the desk" } },
                "input_key": "teller-offers",
            }),
        )
        .await;
    assert!(offered.contains("committed"), "the offer across: {offered}");
    let received = the_order_in(&host, &desk, "clerk", meerkat::WorkOrderState::Offered).await;

    put_to_sleep(&host, &vault).await;
    let accepted = desks
        .calls(
            &host,
            &desk,
            "clerk",
            "accept",
            "workgraph_order_accept",
            json!({
                "order_id": received.id,
                "expected_version": received.version,
                "input_key": "clerk-accepts",
            }),
        )
        .await;
    assert!(
        accepted.contains("committed"),
        "the accept of work from a mob that is not loaded: {accepted}"
    );
    assert!(not_loaded(&host, &vault).await, "the accept loaded no mob");

    // A request that names the mob loads it; the operator applies in that
    // load, and the acceptance comes back to the teller's half.
    graph_of(&host, &vault).await;
    let applied = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    assert_eq!(
        offerer_row(result(&applied), "teller")["standing"],
        "pinned",
        "{applied}"
    );
    the_order_in(&host, &vault, "teller", meerkat::WorkOrderState::Accepted).await;
    shut_down(&host, &[&vault]).await;
}

/// A table is in force for the run that declared it, across a restart of
/// the gateway. The first launch applies the declaration; the liaison's offer
/// is carried to the teller. The gateway is stopped and started again over
/// what it stored, with no declaration: the record still holds the table,
/// and the read says the launch gave none. The teller's accept is refused
/// and nothing is written. The operator's apply in this run declares the
/// table; the same accept is admitted and comes back to the liaison.
#[tokio::test]
async fn a_table_an_earlier_run_declared_admits_nothing_after_a_restart() {
    let desks = StoredDesks::new();
    let first = desks.launch().await;
    let desk = desks.desk.clone();
    let vault = second_mob(&first, definition("orders-vault")).await;
    seated(&first, &desk, "liaison", BTreeMap::new()).await;
    seated(&first, &vault, "teller", BTreeMap::new()).await;
    let declared = pair_between(1, ACROSS, &desk, &["liaison"], &vault, "teller");
    let applied = stdio(&first, APPLY, json!({ "declaration": declared })).await;
    assert_eq!(
        member_row(result(&applied), "teller")["standing"],
        "pinned",
        "{applied}"
    );
    let offered = desks
        .calls(
            &first,
            &desk,
            "liaison",
            "liaison-offers",
            "workgraph_order_offer",
            TwoMobs::offer_across("count the vault", "liaison-offers"),
        )
        .await;
    assert!(offered.contains("committed"), "the offer across: {offered}");
    let received = the_order_in(&first, &vault, "teller", meerkat::WorkOrderState::Offered).await;
    shut_down_for_a_launch_over_the_same_state(&first).await;
    drop(first);

    let second = desks.launch().await;
    let read = stdio(&second, GET, json!({})).await;
    let read = result(&read);
    assert_eq!(read["launch"], "absent", "{read}");
    assert_eq!(read["pairs"][0]["id"], ACROSS, "{read}");

    let accept = json!({
        "order_id": received.id,
        "expected_version": received.version,
        "input_key": "teller-accepts",
    });
    let refused = desks
        .calls(
            &second,
            &vault,
            "teller",
            "accept",
            "workgraph_order_accept",
            accept.clone(),
        )
        .await;
    assert!(
        refused.contains("authority_not_live") && refused.contains("is_error: true"),
        "the accept in a run that declared no table: {refused}"
    );
    let still = the_order_of(&second, &vault, "teller", &received.id).await;
    assert_eq!(still.state, meerkat::WorkOrderState::Offered);
    assert_eq!(still.version, received.version, "nothing was written");

    let applied = stdio(&second, APPLY, json!({ "declaration": declared })).await;
    assert_eq!(
        member_row(result(&applied), "teller")["standing"],
        "pinned",
        "{applied}"
    );
    let accepted = desks
        .calls(
            &second,
            &vault,
            "teller",
            "accept-again",
            "workgraph_order_accept",
            accept,
        )
        .await;
    assert!(accepted.contains("committed"), "the accept: {accepted}");
    the_order_in(&second, &desk, "liaison", meerkat::WorkOrderState::Accepted).await;
    shut_down(&second, &[&vault]).await;
}

/// The read says whether this run declared the table. A run that was
/// given no declaration reads `declared_in_this_run` false, also where
/// the record keeps a table an earlier run applied and the read lists its
/// pairs as in force. The operator's apply in the run makes it true, and
/// so does a launch whose declaration stands as the applied one.
#[tokio::test]
async fn the_read_says_whether_this_run_declared_the_table() {
    async fn declared_in_this_run(host: &UnifiedRuntime) -> Value {
        let read = stdio(host, GET, json!({})).await;
        result(&read)["declared_in_this_run"].clone()
    }
    let desks = StoredDesks::new();
    let first = desks.launch().await;
    let desk = desks.desk.clone();
    let vault = second_mob(&first, definition("orders-vault")).await;
    seated(&first, &desk, "liaison", BTreeMap::new()).await;
    seated(&first, &vault, "teller", BTreeMap::new()).await;
    assert_eq!(
        declared_in_this_run(&first).await,
        json!(false),
        "a run that was given no declaration"
    );
    let declared = pair_between(1, ACROSS, &desk, &["liaison"], &vault, "teller");
    let applied = stdio(&first, APPLY, json!({ "declaration": declared })).await;
    result(&applied);
    assert_eq!(
        declared_in_this_run(&first).await,
        json!(true),
        "after the operator's apply in the run"
    );
    shut_down_for_a_launch_over_the_same_state(&first).await;
    drop(first);

    // Started again with no declaration: the record keeps the table.
    let second = desks.launch().await;
    let read = stdio(&second, GET, json!({})).await;
    let read = result(&read);
    assert_eq!(read["launch"], "absent", "{read}");
    assert_eq!(read["pairs"][0]["state"]["kind"], "in_force", "{read}");
    assert_eq!(read["declared_in_this_run"], json!(false), "{read}");
    graph_of(&second, &vault).await;
    let applied = stdio(&second, APPLY, json!({ "declaration": declared })).await;
    // The record already holds this declaration: the apply writes nothing,
    // and its own answer says that this run declared the table.
    assert_eq!(result(&applied)["outcome"], "unchanged", "{applied}");
    assert_eq!(
        result(&applied)["declared_in_this_run"],
        json!(true),
        "{applied}"
    );
    assert_eq!(
        declared_in_this_run(&second).await,
        json!(true),
        "after the operator's apply in the second run"
    );
    shut_down_for_a_launch_over_the_same_state(&second).await;
    drop(second);

    // Started again with the declaration in the launch's options.
    let third = desks.launch().await;
    third
        .declare_work_order_exchange_toml(&declared)
        .await
        .expect("the launch's declaration is taken");
    let read = stdio(&third, GET, json!({})).await;
    let read = result(&read);
    assert!(
        matches!(read["launch"].as_str(), Some("applied" | "same_as_applied")),
        "the launch's declaration stands: {read}"
    );
    assert_eq!(read["declared_in_this_run"], json!(true), "{read}");
    shut_down(&third, &[]).await;
}

/// A launch whose options carry a declaration with a row of another
/// gateway is refused whole. The check a gateway makes before it builds
/// anything refuses the document, and so does the launch's own taking of
/// it, each in words that name `route_not_served` and the pair; the
/// refused launch serves no exchange, and its read answers the same
/// refusal, typed. Nothing is recorded: a launch over the same state with
/// no declaration reads no revision and no pair. A launch whose options
/// carry a declaration of a served row is taken.
#[tokio::test]
async fn a_launch_whose_declaration_holds_a_row_of_another_gateway_is_refused() {
    let desks = StoredDesks::new();
    let desk = desks.desk.clone();
    let served = pair_between(
        1,
        ACROSS,
        &desk,
        &["liaison"],
        &MobId::from("orders-vault"),
        "teller",
    );
    let across_gateways = format!(
        "{served}\n[[work_order_exchange.pair]]\nid = \"desk-to-finance\"\n\
         offerer_mob = \"{desk}\"\nofferer_members = [\"liaison\"]\n\
         acceptor_mob = \"finance\"\nacceptor_member = \"clerk\"\n\
         to_gateway = \"finance-gateway\"\n"
    );
    let names_the_refusal =
        |words: &str| words.contains("route_not_served") && words.contains("desk-to-finance");

    // Before anything is built.
    let checked = UnifiedRuntime::check_work_order_exchange_toml(&across_gateways)
        .expect_err("the document is refused before anything is built");
    assert!(names_the_refusal(&checked), "{checked}");
    assert_eq!(
        UnifiedRuntime::check_work_order_exchange_toml(&served),
        Ok(())
    );

    // The launch's own taking of it.
    let first = desks.launch().await;
    let taken = first
        .declare_work_order_exchange_toml(&across_gateways)
        .await
        .expect_err("the launch does not take the declaration");
    assert!(names_the_refusal(&taken), "{taken}");
    let read = stdio(&first, GET, json!({})).await;
    let read = error(&read);
    assert_eq!(read["code"], -32060, "{read}");
    assert_eq!(read["data"]["kind"], "exchange_apply_refused", "{read}");
    assert_eq!(read["data"]["refusal"], "route_not_served", "{read}");
    assert_eq!(read["data"]["pair"], "desk-to-finance", "{read}");
    shut_down_for_a_launch_over_the_same_state(&first).await;
    drop(first);

    // Nothing was recorded.
    let second = desks.launch().await;
    let read = stdio(&second, GET, json!({})).await;
    let read = result(&read);
    assert_eq!(read["revision"], Value::Null, "{read}");
    assert_eq!(read["pairs"], json!([]), "{read}");
    assert_eq!(read["launch"], "absent", "{read}");
    shut_down_for_a_launch_over_the_same_state(&second).await;
    drop(second);

    // A launch with a declaration of a served row is taken.
    let third = desks.launch().await;
    third
        .declare_work_order_exchange_toml(&served)
        .await
        .expect("the launch's declaration of a served row is taken");
    let read = stdio(&third, GET, json!({})).await;
    let read = result(&read);
    assert_eq!(read["launch"], "applied", "{read}");
    assert_eq!(read["revision"], 1, "{read}");
    assert_eq!(read["pairs"][0]["id"], ACROSS, "{read}");
    assert_eq!(read["pairs"][0]["state"]["kind"], "in_force", "{read}");
    shut_down(&third, &[]).await;
}

/// What the read of the number of the latest begin of the mob `mob`
/// answers now, as the host's part of work orders reads it from the mob
/// set.
fn begin_read(host: &UnifiedRuntime, mob: &MobId) -> crate::work_order_exchange::BeginRead {
    let mut read = None;
    host.work_order_host()
        .seats()
        .while_begins_held(&[mob.as_str().to_string()], &mut |reads| {
            read = reads.first().copied();
        });
    read.expect("the read of the mob's latest begin answers")
}

/// A mob has the number of its latest begin where the mob set first holds
/// a record of it: before the mob's entry stands in the host's table. An
/// answer read from what a mob stored holds while that number has not
/// moved, so no member placed again in a load is behind it.
#[tokio::test]
async fn a_mob_has_the_number_of_its_begin_before_its_entry_stands() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, _mob) = host(&temp).await;
    // No pass of the table runs: the mob the set builds gets no entry yet.
    host.hold_the_follower_of_host_mobs_in_tests().await;
    let named = second_mob(&host, definition("counted-at-its-build")).await;
    assert!(
        !host.mob_entries_in_tests().contains(&named),
        "no entry stands for the mob yet"
    );
    let begun = begin_read(&host, &named);
    assert!(
        matches!(begun, crate::work_order_exchange::BeginRead::Held(_)),
        "the mob set holds the number of the mob's begin before the entry stands: {begun:?}"
    );
    // A request's pass puts the entry in.
    assert!(host.resolve_mob(Some(&named)).await.is_ok());
    assert!(host.mob_entries_in_tests().contains(&named));
    shut_down(&host, &[&named]).await;
}

/// The first launch of the rows below: the teller of a second mob offers
/// work to the clerk of the launch's mob under [`BACK`], and the clerk has
/// received it. The answer: the launch, the second mob, the declaration
/// and the clerk's receiving half.
async fn work_offered_back_to_the_desk(
    desks: &StoredDesks,
) -> (UnifiedRuntime, MobId, String, meerkat::WorkOrderRead) {
    let host = desks.launch().await;
    let vault = second_mob(&host, definition("orders-vault")).await;
    seated(&host, &desks.desk, "clerk", BTreeMap::new()).await;
    seated(&host, &vault, "teller", BTreeMap::new()).await;
    let declared = pair_between(1, BACK, &vault, &["teller"], &desks.desk, "clerk");
    let applied = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    assert_eq!(
        member_row(result(&applied), "clerk")["standing"],
        "pinned",
        "{applied}"
    );
    let offered = desks
        .calls(
            &host,
            &vault,
            "teller",
            "teller-offers",
            "workgraph_order_offer",
            json!({
                "kind": "assign",
                "acceptor": { "kind": "counterpart", "exchange": BACK, "party_ref": "clerk" },
                "subject": { "proposed": { "title": "count the desk" } },
                "input_key": "teller-offers",
            }),
        )
        .await;
    assert!(offered.contains("committed"), "the offer across: {offered}");
    let received = the_order_in(
        &host,
        &desks.desk,
        "clerk",
        meerkat::WorkOrderState::Offered,
    )
    .await;
    (host, vault, declared, received)
}

/// The pair under which the second mob's teller offers to the clerk.
const BACK: &str = "vault-to-desk";

/// The clerk's accept of `received` on `host` is refused as one whose
/// authority is not current, and nothing is written.
async fn the_clerks_accept_is_refused(
    desks: &StoredDesks,
    host: &UnifiedRuntime,
    received: &meerkat::WorkOrderRead,
    what: &str,
) {
    let refused = desks
        .calls(
            host,
            &desks.desk,
            "clerk",
            "accept",
            "workgraph_order_accept",
            json!({
                "order_id": received.id,
                "expected_version": received.version,
                "input_key": "clerk-accepts",
            }),
        )
        .await;
    assert!(
        refused.contains("authority_not_live") && refused.contains("is_error: true"),
        "{what}: {refused}"
    );
    let still = the_order_of(host, &desks.desk, "clerk", &received.id).await;
    assert_eq!(still.state, meerkat::WorkOrderState::Offered);
    assert_eq!(still.version, received.version, "nothing was written");
}

/// Work from a mob this host destroyed is not accepted, and the answer is
/// the refusal, not "ask again": the host's own record says the mob is
/// gone. The teller's mob is unloaded and then destroyed, and no pass of
/// the host's table runs after it, so nothing has ended the halves yet.
#[tokio::test]
async fn work_from_a_mob_the_host_destroyed_is_refused_and_not_asked_again() {
    let desks = StoredDesks::new();
    let (host, vault, _declared, received) = work_offered_back_to_the_desk(&desks).await;

    put_to_sleep(&host, &vault).await;
    host.hold_the_follower_of_host_mobs_in_tests().await;
    host.destroys_of_host_mobs_ask_for_no_pass_in_tests();
    let begin_before_the_destroy = begin_read(&host, &vault);
    assert!(
        matches!(
            begin_before_the_destroy,
            crate::work_order_exchange::BeginRead::Held(_)
        ),
        "the fixture: the stored mob has the number of its latest begin: \
         {begin_before_the_destroy:?}"
    );
    let destroyed = Box::pin(set_of(&host).mob_destroy(&vault)).await;
    assert!(
        destroyed.is_ok(),
        "the offering mob is destroyed: {:?}",
        destroyed.as_ref().err()
    );
    // The mob set loads a mob that is not loaded before it destroys it,
    // and keeps no record of it afterwards: the read of the number of its
    // latest begin does not answer what it answered for the stored mob,
    // so an answer read from what the mob stored is not held across the
    // destroy.
    let begin_after_the_destroy = begin_read(&host, &vault);
    assert_ne!(
        begin_after_the_destroy, begin_before_the_destroy,
        "the destroy of a mob that was not loaded moved the read of its latest begin"
    );

    the_clerks_accept_is_refused(
        &desks,
        &host,
        &received,
        "the accept of work from a mob the host destroyed",
    )
    .await;
    shut_down(&host, &[]).await;
}

/// Work from a mob this host does not host is not accepted, and the
/// answer is the refusal, not "ask again". One launch stores the teller's
/// mob; its file is gone when the gateway is started again, so the mob
/// set hosts no mob under the id, and the host did not destroy one. The
/// clerk accepts through its own service, from the seat it holds.
#[tokio::test]
async fn work_from_a_mob_the_host_does_not_host_is_refused_and_not_asked_again() {
    let desks = StoredDesks::new();
    let (first, vault, declared, received) = work_offered_back_to_the_desk(&desks).await;
    let file = stored_file_of(&desks.stored, &vault);
    shut_down_for_a_launch_over_the_same_state(&first).await;
    drop(first);
    std::fs::remove_file(&file).expect("the stored mob's file is removed");

    let second = desks.launch().await;
    let applied = stdio(&second, APPLY, json!({ "declaration": declared })).await;
    assert_eq!(
        member_row(result(&applied), "clerk")["standing"],
        "pinned",
        "{applied}"
    );
    // The launch's mob takes no turn after the restart until it is
    // resumed, so the clerk accepts through its own service, from its seat.
    let (_, service, facts) = graph_of(&second, &desks.desk).await;
    let key = member_key(&desks.desk, "clerk");
    let seat = facts
        .member_seat(&key)
        .await
        .seat()
        .expect("the clerk's seat");
    let refused = refusal_code(
        service
            .bound_to(WorkActor::mob_member(key, seat).expect("the member's actor"))
            .with_order_host_facts(facts)
            .order_input(
                meerkat::WorkOrderInputRequest::new(
                    received.id.clone(),
                    received.version,
                    meerkat::WorkOrderInput::accept(),
                ),
                meerkat::WorkAdmissionKey::new("clerk-accepts".to_string()).expect("a key"),
            )
            .await,
    );
    assert_eq!(
        refused, "authority_not_live",
        "the accept of work from a mob the host does not host"
    );
    let still = the_order_of(&second, &desks.desk, "clerk", &received.id).await;
    assert_eq!(still.state, meerkat::WorkOrderState::Offered);
    assert_eq!(still.version, received.version, "nothing was written");
    shut_down(&second, &[]).await;
}

/// A use of a row an apply is changing is "not known": the host has not
/// decided, so the member is told to ask again and nothing is written. The
/// apply is a real one, of the table's next revision with other content on
/// the row, held inside its record's write. Once that write has ended and
/// the operator's apply of the table has answered, no mark stands, and the
/// same accept, under the same key, is admitted.
#[tokio::test]
async fn an_accept_under_a_row_an_apply_is_changing_is_told_to_ask_again() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    let (_, received) = mobs
        .offered_and_carried("count the vault", "liaison-offers")
        .await;
    let exchange = mobs
        .host
        .work_order_host()
        .exchange()
        .await
        .expect("the exchange");

    let relabelled = with_a_label_on_its_last_pair(&pair_between(
        2,
        ACROSS,
        &mobs.desk,
        &["liaison"],
        &mobs.vault,
        "teller",
    ));
    let changing = held_in_its_write(&exchange, &relabelled).await;
    let accept = json!({
        "order_id": received.id,
        "expected_version": received.version,
        "input_key": "teller-accepts",
    });
    let asked_again = mobs
        .at_the_vault("accept", "workgraph_order_accept", accept.clone())
        .await;
    assert!(
        asked_again.contains("authority_not_known") && asked_again.contains("is_error: true"),
        "the accept under a row an apply is changing: {asked_again}"
    );
    let still = the_order_of(&mobs.host, &mobs.vault, "teller", &received.id).await;
    assert_eq!(still.state, meerkat::WorkOrderState::Offered);
    assert_eq!(still.version, received.version, "nothing was written");

    // The call's writes end with no known outcome and wrote nothing. The
    // operator's apply of that declaration reads the record and answers
    // (applied, or unchanged where a pass of the carrier had the exchange
    // apply it again first): no mark stands after it.
    ended_with_no_known_outcome(changing).await;
    let again = stdio(&mobs.host, APPLY, json!({ "declaration": relabelled })).await;
    assert!(
        again.get("error").is_none(),
        "the operator's apply: {again}"
    );
    let accepted = mobs
        .at_the_vault("accept-again", "workgraph_order_accept", accept)
        .await;
    assert!(accepted.contains("committed"), "the accept: {accepted}");
}

/// The one read of whether a member is private to a person answers for
/// every name of a loaded mob, a member's and one no member holds: it
/// does not fail there. It fails only where a row marks a name, and then
/// for a name no member holds as for a member's, which is what the rows
/// below stand on.
#[tokio::test]
async fn the_one_read_answers_for_every_name_of_a_loaded_mob_and_fails_only_where_a_row_marks_it() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    seated(&host, &mob_id, "clerk", BTreeMap::new()).await;
    let mob = host.mob_handle();
    for name in ["clerk", "nobody"] {
        let read = crate::workgraph_admission::member_private_to_a_person(&mob, name).await;
        assert!(matches!(read, Ok(false)), "{name}: {read:?}");
    }

    for name in ["clerk", "nobody"] {
        crate::workgraph_admission::fail_the_read_of_a_member_in_tests(&mob, name, true);
        let failed = crate::workgraph_admission::member_private_to_a_person(&mob, name).await;
        crate::workgraph_admission::fail_the_read_of_a_member_in_tests(&mob, name, false);
        assert!(
            failed.is_err(),
            "{name}: the row's mark fails the read: {failed:?}"
        );
        let again = crate::workgraph_admission::member_private_to_a_person(&mob, name).await;
        assert!(
            matches!(again, Ok(false)),
            "{name}: the mark is gone: {again:?}"
        );
    }
}

/// The liaison's offer of the item `item` to the name `name` of the mob
/// `mob_id`, made on `service` under `key`: the refusal's code, and the
/// whole answer as text with the name in fixed words.
async fn offer_refused_as(
    service: &WorkGraphService,
    mob_id: &MobId,
    name: &str,
    item: &(WorkItemId, u64),
    key: &str,
) -> (String, String) {
    let answer = service
        .offer_order(
            OfferWorkOrderRequest::transfer(
                WorkOrderDesignation::local(member_key(mob_id, name)),
                item.0.clone(),
                item.1,
            ),
            meerkat::WorkAdmissionKey::new(key).expect("a key"),
        )
        .await;
    let whole = format!("{answer:?}").replace(name, "<the name>");
    (refusal_code(answer), whole)
}

/// While the mob cannot answer whether a member may be a party, the host
/// answers the same for every name: a colleague's offer to a member
/// private to a person and its offer to a name no member holds are told to
/// ask again in the same words, whole, and nothing is written. Once the
/// mob answers, both are answered as a name no member holds is: the one
/// refusal, in the same words.
#[tokio::test]
async fn an_offer_to_a_private_member_and_to_a_free_name_is_answered_alike_while_the_read_fails() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    seated(&host, &mob_id, "liaison", BTreeMap::new()).await;
    seated(&host, &mob_id, "bursar", BTreeMap::new()).await;
    let mob = host.mob_handle();
    let facts = host.work_order_host_facts(host.mob_handle());
    let liaison = member_key(&mob_id, "liaison");
    let liaison_seat = facts
        .member_seat(&liaison)
        .await
        .seat()
        .expect("the liaison's seat");
    let as_the_liaison = host
        .workgraph_service()
        .expect("the WorkGraph service")
        .bound_to(
            WorkActor::mob_member(liaison.clone(), liaison_seat).expect("the liaison's actor"),
        )
        .with_order_host_facts(Arc::clone(&facts));
    let item = item_held_by(&host, "an item the liaison hands on", liaison).await;

    // The bursar is read as private to a person in the seat it holds; no
    // member holds the name "ghost". The mob cannot answer for either.
    crate::workgraph_admission::read_a_member_as_private_in_tests(&mob_id, "bursar", true);
    for name in ["bursar", "ghost"] {
        crate::workgraph_admission::fail_the_read_of_a_member_in_tests(&mob, name, true);
    }
    let failing_private = offer_refused_as(
        &as_the_liaison,
        &mob_id,
        "bursar",
        &item,
        "to-bursar-unread",
    )
    .await;
    let failing_free =
        offer_refused_as(&as_the_liaison, &mob_id, "ghost", &item, "to-ghost-unread").await;
    for name in ["bursar", "ghost"] {
        crate::workgraph_admission::fail_the_read_of_a_member_in_tests(&mob, name, false);
    }
    // The mob answers again.
    let read_private =
        offer_refused_as(&as_the_liaison, &mob_id, "bursar", &item, "to-bursar").await;
    let read_free = offer_refused_as(&as_the_liaison, &mob_id, "ghost", &item, "to-ghost").await;
    crate::workgraph_admission::read_a_member_as_private_in_tests(&mob_id, "bursar", false);

    assert_eq!(
        failing_private.1, failing_free.1,
        "while the mob cannot answer: the same answer, whole, for a member private to a person \
         and for a name no member holds"
    );
    assert_eq!(
        failing_private.0, "authority_not_known",
        "while the mob cannot answer, an offer to either is told to ask again: {}",
        failing_private.1
    );
    assert_eq!(
        read_private.1, read_free.1,
        "once the mob answers: the same answer, whole, for both"
    );
    assert_eq!(
        read_private.0, "authority_not_live",
        "once the mob answers, both are answered as a name no member holds: {}",
        read_private.1
    );
    let (orders, _) = as_the_liaison
        .orders_page(meerkat::WorkOrderFilter::default())
        .await
        .expect("the liaison's orders");
    assert!(orders.is_empty(), "nothing was written: {orders:?}");
}

/// The host's two answers about a name, each asked by itself while the
/// mob cannot answer for the name, are "not known" for every name alike: a
/// member, a member private to a person and a name no member holds. An
/// offer does not show the answer about the seat alone, as the answer
/// about the apply says "not known" beside it. Once the mob answers, the
/// member has a seat, and the member private to a person and the name no
/// member holds have none.
#[tokio::test]
async fn the_hosts_answers_about_a_name_the_mob_could_not_answer_for_are_not_known_alike() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    seated(&host, &mob_id, "clerk", BTreeMap::new()).await;
    seated(&host, &mob_id, "bursar", BTreeMap::new()).await;
    let mob = host.mob_handle();
    let facts = host.work_order_host_facts(host.mob_handle());
    let names = ["clerk", "bursar", "ghost"];

    // The bursar is read as private to a person in the seat it holds; no
    // member holds the name "ghost". The mob cannot answer for any of the
    // three.
    crate::workgraph_admission::read_a_member_as_private_in_tests(&mob_id, "bursar", true);
    for name in names {
        crate::workgraph_admission::fail_the_read_of_a_member_in_tests(&mob, name, true);
    }
    let mut unread = Vec::new();
    for name in names {
        let key = member_key(&mob_id, name);
        let seat = facts.member_seat(&key).await;
        let apply = facts.offer_apply(&key).await;
        unread.push((name, seat, apply));
    }
    for name in names {
        crate::workgraph_admission::fail_the_read_of_a_member_in_tests(&mob, name, false);
    }
    // The mob answers again.
    let mut seated_now = Vec::new();
    for name in names {
        let seat = facts.member_seat(&member_key(&mob_id, name)).await;
        seated_now.push((name, seat.seat().is_some()));
    }
    crate::workgraph_admission::read_a_member_as_private_in_tests(&mob_id, "bursar", false);

    let not_known: Vec<_> = names
        .iter()
        .map(|name| {
            (
                *name,
                WorkMemberSeatFact::NotKnown,
                WorkOfferApplyFact::NotKnown,
            )
        })
        .collect();
    assert_eq!(
        unread, not_known,
        "while the mob cannot answer: the seat and the apply of each name"
    );
    assert_eq!(
        seated_now,
        vec![("clerk", true), ("bursar", false), ("ghost", false)],
        "once the mob answers: whether the host answers a seat for each name"
    );
}

/// A member the mob could not answer for, where the host asks whether it
/// may be a party of a work order, is not answered as a member with no
/// seat: the read was not made. Its accept is told to ask again and
/// nothing is written, and once the mob answers, the same accept, under
/// the same key, is admitted.
#[tokio::test]
async fn an_accept_by_a_member_the_mob_could_not_answer_for_is_told_to_ask_again() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    let (_, received) = mobs
        .offered_and_carried("count the vault", "liaison-offers")
        .await;
    let (vault, service, facts) = graph_of(&mobs.host, &mobs.vault).await;
    let teller = member_key(&mobs.vault, "teller");
    let seat = facts
        .member_seat(&teller)
        .await
        .seat()
        .expect("the teller's seat");
    let as_the_teller = service
        .bound_to(WorkActor::mob_member(teller, seat).expect("the teller's actor"))
        .with_order_host_facts(Arc::clone(&facts));
    let accept = || {
        meerkat::WorkOrderInputRequest::new(
            received.id.clone(),
            received.version,
            meerkat::WorkOrderInput::accept(),
        )
    };
    let admission = || meerkat::WorkAdmissionKey::new("teller-accepts").expect("a key");

    crate::workgraph_admission::fail_the_read_of_a_member_in_tests(&vault, "teller", true);
    let asked_again = refusal_code(as_the_teller.order_input(accept(), admission()).await);
    crate::workgraph_admission::fail_the_read_of_a_member_in_tests(&vault, "teller", false);
    assert_eq!(
        asked_again, "authority_not_known",
        "the accept of a member the mob could not answer for"
    );
    let still = the_order_of(&mobs.host, &mobs.vault, "teller", &received.id).await;
    assert_eq!(still.state, meerkat::WorkOrderState::Offered);
    assert_eq!(still.version, received.version, "nothing was written");

    let accepted = as_the_teller
        .order_input(accept(), admission())
        .await
        .expect("the same accept, under the same key, once the mob answers");
    assert!(
        matches!(accepted, meerkat::WorkOrderOutcome::Committed { .. }),
        "{accepted:?}"
    );
}

/// The same for an offer to such a member: a colleague's offer to a member
/// the mob could not answer for is told to ask again and nothing is
/// written, and once the mob answers, the same offer, under the same key,
/// is admitted.
#[tokio::test]
async fn an_offer_to_a_member_the_mob_could_not_answer_for_is_told_to_ask_again() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    seated(&host, &mob_id, "liaison", BTreeMap::new()).await;
    seated(&host, &mob_id, "clerk", BTreeMap::new()).await;
    let facts = host.work_order_host_facts(host.mob_handle());
    let liaison = member_key(&mob_id, "liaison");
    let clerk = member_key(&mob_id, "clerk");
    let liaison_seat = facts
        .member_seat(&liaison)
        .await
        .seat()
        .expect("the liaison's seat");
    let as_the_liaison = host
        .workgraph_service()
        .expect("the WorkGraph service")
        .bound_to(
            WorkActor::mob_member(liaison.clone(), liaison_seat).expect("the liaison's actor"),
        )
        .with_order_host_facts(Arc::clone(&facts));
    let item = item_held_by(&host, "an item the liaison hands on", liaison).await;
    let offer = || {
        OfferWorkOrderRequest::transfer(
            WorkOrderDesignation::local(clerk.clone()),
            item.0.clone(),
            item.1,
        )
    };
    let admission = || meerkat::WorkAdmissionKey::new("liaison-offers").expect("a key");

    crate::workgraph_admission::fail_the_read_of_a_member_in_tests(
        &host.mob_handle(),
        "clerk",
        true,
    );
    let asked_again = refusal_code(as_the_liaison.offer_order(offer(), admission()).await);
    crate::workgraph_admission::fail_the_read_of_a_member_in_tests(
        &host.mob_handle(),
        "clerk",
        false,
    );
    assert_eq!(
        asked_again, "authority_not_known",
        "the offer to a member the mob could not answer for"
    );
    let (orders, _) = as_the_liaison
        .orders_page(meerkat::WorkOrderFilter::default())
        .await
        .expect("the liaison's orders");
    assert!(orders.is_empty(), "nothing was written: {orders:?}");

    let offered = as_the_liaison
        .offer_order(offer(), admission())
        .await
        .expect("the same offer, under the same key, once the mob answers");
    assert!(
        matches!(offered, meerkat::WorkOrderOutcome::Committed { .. }),
        "{offered:?}"
    );
}

/// The host's answers `inner`, where the mob cannot answer for the name
/// `member` from the moment Core was given that name's seat until it was
/// given that name's apply: the seat's answer is made from a read, and the
/// read of the mob's roster that the apply's answer makes is not made.
/// `given` keeps the two answers Core was given about the name.
struct UnreadAfterTheSeat {
    inner: Arc<dyn WorkOrderHostFacts>,
    mob: meerkat_mob::MobHandle,
    member: &'static str,
    key: WorkOwnerKey,
    given: std::sync::Mutex<(Option<WorkMemberSeatFact>, Option<WorkOfferApplyFact>)>,
}

impl UnreadAfterTheSeat {
    fn new(
        inner: &Arc<dyn WorkOrderHostFacts>,
        host: &UnifiedRuntime,
        member: &'static str,
    ) -> Arc<Self> {
        let mob = host.mob_handle();
        let key = member_key(mob.mob_id(), member);
        Arc::new(Self {
            inner: Arc::clone(inner),
            mob,
            member,
            key,
            given: std::sync::Mutex::new((None, None)),
        })
    }

    /// Whether `key` is the key of the name these answers are about.
    fn names_the_member(&self, key: &WorkOwnerKey) -> bool {
        key.id.as_str() == self.key.id.as_str()
    }

    /// The seat and the apply Core was given about the name.
    fn given(&self) -> (Option<WorkMemberSeatFact>, Option<WorkOfferApplyFact>) {
        *self
            .given
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[async_trait::async_trait]
impl WorkOrderHostFacts for UnreadAfterTheSeat {
    /// The double changes nothing of this answer and hands the question
    /// on: Core's default would answer "cannot tell" in the host's place.
    async fn seat_end(&self, key: &WorkOwnerKey, seat: WorkMemberSeat) -> meerkat::WorkSeatEndFact {
        self.inner.seat_end(key, seat).await
    }

    /// The double hands the notice on: Core's default would drop it, and
    /// the host's carrier would not be asked for its pass.
    fn exchange_order_moved(&self, exchange: &WorkExchangeId) {
        self.inner.exchange_order_moved(exchange);
    }

    /// The double changes nothing of this answer and hands the question
    /// on: Core's default would answer "not known" in the host's place.
    async fn sending_half_carried(
        &self,
        exchange: &WorkExchangeId,
        generation: u64,
        order: &meerkat::WorkOrderId,
    ) -> meerkat::WorkOrderCarried {
        self.inner
            .sending_half_carried(exchange, generation, order)
            .await
    }

    async fn member_seat(&self, key: &WorkOwnerKey) -> WorkMemberSeatFact {
        let answer = self.inner.member_seat(key).await;
        if self.names_the_member(key) {
            self.given
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0 = Some(answer);
            crate::workgraph_admission::fail_the_read_of_a_member_in_tests(
                &self.mob,
                self.member,
                true,
            );
        }
        answer
    }

    async fn offer_apply(&self, key: &WorkOwnerKey) -> WorkOfferApplyFact {
        let answer = self.inner.offer_apply(key).await;
        if self.names_the_member(key) {
            crate::workgraph_admission::fail_the_read_of_a_member_in_tests(
                &self.mob,
                self.member,
                false,
            );
            self.given
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .1 = Some(answer);
        }
        answer
    }

    async fn exchange_generation(
        &self,
        exchange: &WorkExchangeId,
        usage: meerkat::WorkExchangeUse<'_>,
    ) -> meerkat::WorkExchangeAnswer {
        self.inner.exchange_generation(exchange, usage).await
    }

    fn commit_while_current(
        &self,
        answers: &[WorkOrderHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> meerkat::WorkOrderHoldAnswer {
        self.inner.commit_while_current(answers, commit)
    }
}

/// An apply the host could not read is not answered as "not applied": the
/// read was not made. The host reads the seat of a member an apply
/// reached, and the mob then cannot answer for the member where the host
/// asks how it stands under the declaration. The offer is told to ask
/// again and nothing is written, and once the mob answers, the same offer,
/// under the same key, is admitted.
#[tokio::test]
async fn an_offer_whose_apply_could_not_be_read_is_told_to_ask_again() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    seated_and_applied(&host, &mob_id, "clerk").await;
    let real = host.work_order_host_facts(host.mob_handle());
    let item = item_the_host_holds(&host, "an item for the clerk").await;
    let request = OfferWorkOrderRequest::transfer(
        WorkOrderDesignation::local(member_key(&mob_id, "clerk")),
        item.0.clone(),
        item.1,
    );
    let admission = || meerkat::WorkAdmissionKey::new("offer-unread").expect("a key");

    let unread = UnreadAfterTheSeat::new(&real, &host, "clerk");
    let refused = as_the_host(&host, Arc::clone(&unread) as Arc<dyn WorkOrderHostFacts>)
        .offer_order(request.clone(), admission())
        .await;
    let (seat, apply) = unread.given();
    assert!(
        matches!(seat, Some(WorkMemberSeatFact::Seated(_))),
        "the fixture: the host read the member's seat before the mob could not answer: {seat:?}"
    );
    assert_eq!(
        refusal_code(refused),
        "authority_not_known",
        "the offer, where the host gave the apply {apply:?}"
    );
    assert!(
        offered_by_the_host(&host).await.is_empty(),
        "nothing was written"
    );

    let admitted = as_the_host(&host, real)
        .offer_order(request, admission())
        .await
        .expect("the same offer, under the same key, once the mob answers");
    assert!(
        matches!(admitted, meerkat::WorkOrderOutcome::Committed { .. }),
        "{admitted:?}"
    );
}

/// While the mob cannot answer where the host asks how a name stands under
/// the declaration, the host answers the same for every name: a member an
/// apply reached, a member the declaration names that no apply reached,
/// and a name no member holds. Each seat is read first, a seat or none.
/// The apply is then "not known" for each, the offer to each is told to
/// ask again in the same words, whole, and nothing is written.
#[tokio::test]
async fn an_apply_that_could_not_be_read_is_answered_alike_for_every_name() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    seated(&host, &mob_id, "clerk", BTreeMap::new()).await;
    let declared = declaration(
        1,
        mob_id.as_str(),
        &[("desk-to-clerk", "clerk"), ("desk-to-intake", "intake")],
    );
    let applied = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    let applied = result(&applied);
    assert_eq!(
        member_row(applied, "clerk")["standing"],
        "pinned",
        "{applied}"
    );
    assert_eq!(
        member_row(applied, "intake")["reason"],
        "no_live_seat",
        "{applied}"
    );
    seated(&host, &mob_id, "intake", BTreeMap::new()).await;
    let real = host.work_order_host_facts(host.mob_handle());
    let item = item_the_host_holds(&host, "an item to hand on").await;

    let mut answered = Vec::new();
    for name in ["clerk", "intake", "ghost"] {
        let unread = UnreadAfterTheSeat::new(&real, &host, name);
        let service = as_the_host(&host, Arc::clone(&unread) as Arc<dyn WorkOrderHostFacts>);
        let key = format!("to-{name}-unread");
        let (code, whole) = offer_refused_as(&service, &mob_id, name, &item, &key).await;
        let (seat, apply) = unread.given();
        let seated = seat.map(|seat| seat.seat().is_some());
        answered.push((name, seated, apply, code, whole));
    }

    let given: Vec<_> = answered
        .iter()
        .map(|(name, seated, apply, _, _)| (*name, *seated, *apply))
        .collect();
    assert_eq!(
        given,
        vec![
            ("clerk", Some(true), Some(WorkOfferApplyFact::NotKnown)),
            ("intake", Some(true), Some(WorkOfferApplyFact::NotKnown)),
            ("ghost", Some(false), Some(WorkOfferApplyFact::NotKnown)),
        ],
        "for each name: whether the host read a seat for it, and the apply it then gave"
    );
    for (name, _, _, code, whole) in &answered {
        assert_eq!(
            code.as_str(),
            "authority_not_known",
            "the offer to {name}: {whole}"
        );
        assert_eq!(
            whole, &answered[0].4,
            "the offer to {name} is answered as the offer to the member an apply reached, whole"
        );
    }
    assert!(
        offered_by_the_host(&host).await.is_empty(),
        "nothing was written"
    );
}

/// `answer` is the refusal of an apply that could not read the seat of the
/// member `member` of the mob `mob`: the exchange's refusal, by its kind,
/// with the mob and the member.
fn assert_seats_not_known(answer: &Value, mob: &str, member: &str) {
    let refused = error(answer);
    assert_eq!(refused["code"], -32060, "{refused}");
    assert_eq!(
        refused["data"]["kind"], "exchange_seats_not_known",
        "{refused}"
    );
    assert_eq!(refused["data"]["mob"], mob, "{refused}");
    assert_eq!(refused["data"]["member"], member, "{refused}");
}

/// An operator's apply that could not read the seat of a member its
/// declaration names marks nobody, writes nothing and says so: it is
/// refused by its kind, with the mob and the member, and the read shows no
/// declaration and no declared member, though the seat of the other member
/// the declaration names was read. The same declaration is applied once
/// the mob answers, and marks both. An apply of the declaration that is
/// applied already is refused the same way while the mob cannot answer,
/// and the seats the earlier apply marked stay marked.
#[tokio::test]
async fn an_apply_that_could_not_read_a_declared_members_seat_marks_nobody_and_says_so() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    let mob = mob_id.as_str();
    seated(&host, &mob_id, "clerk", BTreeMap::new()).await;
    seated(&host, &mob_id, "intake", BTreeMap::new()).await;
    let handle = host.mob_handle();
    let declared = declaration(
        1,
        mob,
        &[("desk-to-clerk", "clerk"), ("desk-to-intake", "intake")],
    );

    crate::workgraph_admission::fail_the_read_of_a_member_in_tests(&handle, "clerk", true);
    let refused = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    let read = stdio(&host, GET, json!({})).await;
    crate::workgraph_admission::fail_the_read_of_a_member_in_tests(&handle, "clerk", false);
    assert_seats_not_known(&refused, mob, "clerk");
    let read = result(&read);
    assert_eq!(read["revision"], Value::Null, "nothing was written: {read}");
    assert_eq!(read["pairs"], json!([]), "{read}");
    assert_eq!(read["members"], json!([]), "nobody is marked: {read}");

    // The same declaration, once the mob answers.
    let applied = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    let applied = result(&applied);
    assert_eq!(applied["outcome"], "applied", "{applied}");
    for member in ["clerk", "intake"] {
        assert_eq!(
            member_row(applied, member)["standing"],
            "pinned",
            "the apply marks the member {member}: {applied}"
        );
    }

    // The declaration that is applied already, while the mob cannot answer
    // for the clerk: the apply is refused and the earlier marks stay.
    crate::workgraph_admission::fail_the_read_of_a_member_in_tests(&handle, "clerk", true);
    let refused = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    crate::workgraph_admission::fail_the_read_of_a_member_in_tests(&handle, "clerk", false);
    assert_seats_not_known(&refused, mob, "clerk");
    let read = stdio(&host, GET, json!({})).await;
    let read = result(&read);
    assert_eq!(read["revision"], 1, "{read}");
    for member in ["clerk", "intake"] {
        assert_eq!(
            member_row(read, member)["standing"],
            "pinned",
            "the seat the earlier apply marked for the member {member} stays marked: {read}"
        );
    }
}

/// The same under a row that admits every member of its offering mob: an
/// apply that could not read the seat of one member that mob seats marks
/// nobody, writes nothing and is refused by its kind, with the mob and the
/// member. The same declaration is applied once the mob answers, and marks
/// every member the offering mob seats.
#[tokio::test]
async fn an_apply_that_could_not_read_a_seat_under_a_row_of_every_member_marks_nobody_and_says_so()
{
    let mut mobs = TwoMobs::seated().await;
    mobs.declared = every_member_of_the_desk(&mobs, 1);
    let (desk, _, _) = graph_of(&mobs.host, &mobs.desk).await;

    crate::workgraph_admission::fail_the_read_of_a_member_in_tests(&desk, "clerk", true);
    let refused = stdio(&mobs.host, APPLY, json!({ "declaration": mobs.declared })).await;
    let read = stdio(&mobs.host, GET, json!({})).await;
    crate::workgraph_admission::fail_the_read_of_a_member_in_tests(&desk, "clerk", false);
    assert_seats_not_known(&refused, mobs.desk.as_str(), "clerk");
    let read = result(&read);
    assert_eq!(read["revision"], Value::Null, "nothing was written: {read}");
    assert_eq!(read["pairs"], json!([]), "{read}");
    assert_eq!(read["offerers"], json!([]), "nobody is marked: {read}");

    // The same declaration, once the mob answers.
    let applied = mobs.apply().await;
    assert_eq!(applied["outcome"], "applied", "{applied}");
    for member in ["clerk", "liaison"] {
        assert_eq!(
            offerer_row(&applied, member)["standing"],
            "pinned",
            "the apply marks the member {member}: {applied}"
        );
    }
    assert_eq!(
        member_row(&applied, "teller")["standing"],
        "pinned",
        "{applied}"
    );
}

/// The host's read of the exchange says that a seat could not be read: a
/// member an apply marked, for which its mob cannot answer at the read, is
/// shown as not known, with that reason and with no seat: neither pinned
/// nor not pinned, and never as a member with no live seat. No member of
/// the read stands as pending. Once the mob answers, the read shows the
/// member pinned again: the read wrote nothing. The host's own door is
/// shown every member.
#[tokio::test]
async fn the_exchange_read_says_that_a_seat_could_not_be_read() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    seated_and_applied(&host, &mob_id, "clerk").await;
    let handle = host.mob_handle();

    crate::workgraph_admission::fail_the_read_of_a_member_in_tests(&handle, "clerk", true);
    let unread = stdio(&host, GET, json!({})).await;
    crate::workgraph_admission::fail_the_read_of_a_member_in_tests(&handle, "clerk", false);
    let clerk = member_row(result(&unread), "clerk");
    assert_eq!(
        (
            clerk["standing"].clone(),
            clerk["reason"].clone(),
            clerk["seat"].clone()
        ),
        (json!("not_known"), json!("seat_not_known"), Value::Null),
        "the member whose seat could not be read: {clerk}"
    );
    for list in ["members", "offerers"] {
        for row in result(&unread)[list].as_array().into_iter().flatten() {
            assert!(
                row["standing"] != "pending" && row["reason"] != "apply_pending",
                "no member of the read stands as pending: {row}"
            );
        }
    }

    let read = stdio(&host, GET, json!({})).await;
    let clerk = member_row(result(&read), "clerk");
    assert_eq!(clerk["standing"], "pinned", "{clerk}");
    assert_eq!(clerk["reason"], Value::Null, "{clerk}");
}

/// The exchange opened over a launch mob that refuses the read of whether
/// its composition speaks is a candidate's: what was not read is never
/// taken as speaking. The launch's own declaration is not applied, nothing
/// is declared in the run, no apply is admitted in it and nothing is
/// written. The mob's own handle answers that the launch speaks, and the
/// same launch opened through it applies its declaration: the refused read
/// alone makes the difference.
#[tokio::test]
async fn an_exchange_opened_over_a_refused_read_of_its_launch_mob_is_a_candidates() {
    use crate::work_order_exchange::{APPLIED_DECLARATION_DOCUMENT, LaunchDeclaration};

    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    let own = host.mob_handle();
    assert!(
        matches!(
            crate::mob_handle_runtime::composition_authority_read_through(&own),
            Ok(authority) if authority.speaks_for_composition()
        ),
        "the fixture: the launch speaks for its composition"
    );
    let refusing = own
        .clone()
        .with_command_authority(meerkat_mob::CommandAuthority::principal(
            meerkat_mob::MobControlPrincipal::Unresolved,
        ));
    assert!(
        matches!(
            crate::mob_handle_runtime::composition_authority_read_through(&refusing),
            Err(meerkat_mob::MobError::ScopeDenied(_))
        ),
        "the fixture: the mob refuses this handle the read of its composition"
    );

    let store: Arc<dyn crate::runtime::PersistentMetadataStore> =
        Arc::new(crate::runtime::InMemoryMetadataStore::new());
    let declared = ExchangeDeclaration::from_toml(&declaration(
        1,
        mob_id.as_str(),
        &[("desk-to-clerk", "clerk")],
    ))
    .expect("a declaration");
    let launch = Arc::new(std::sync::OnceLock::new());
    launch
        .set(declared.clone())
        .expect("the launch's declaration is set once");

    let exchange = super::work_order_exchange_host::WorkOrderExchangeSlot::default()
        .open(&store, &launch, &refusing)
        .await
        .expect("the exchange opens");
    let view = exchange.view().await;
    assert_eq!(view.launch, LaunchDeclaration::NotAppliedByACandidate);
    assert_eq!(
        view.applied, None,
        "nothing of the launch's declaration is applied"
    );
    assert!(
        !view.declared_in_this_run && !exchange.launch_declaration_stands(),
        "nothing is declared in the run"
    );
    assert_eq!(
        exchange
            .apply(&declared)
            .await
            .expect_err("no apply is admitted"),
        ExchangeApplyError::CandidateLaunch
    );
    assert_eq!(
        store
            .realm_document(APPLIED_DECLARATION_DOCUMENT)
            .await
            .expect("the store reads"),
        None,
        "nothing was written"
    );

    // The same launch, opened through the mob's own handle.
    let speaking = super::work_order_exchange_host::WorkOrderExchangeSlot::default()
        .open(&store, &launch, &own)
        .await
        .expect("the exchange opens");
    assert_eq!(speaking.view().await.launch, LaunchDeclaration::Applied);
}

// The rows of an offer made while an apply is inside its record's write.
// Each holds a real apply of the exchange inside its record's write (the
// write stands still until the row lets it end, and then ends with an
// outcome that is not known), and ends what that leaves by an operator's
// apply, which reads the record. The write itself, held open
// and ended with each outcome, is rowed in the exchange's own rows.

/// An offer made while an apply is inside its record's write is told to
/// ask again: the host has not decided how the member stands. The clerk is
/// seated and no declaration names it; an apply that newly names it is
/// inside its write. The host's offer to the clerk is told to ask again
/// and nothing is written; once an operator's apply that names the clerk
/// has answered, the same offer, under the same key, is admitted. The
/// write is of one mob's names: the host answers about a member of another
/// mob, in the meantime, what it answered before.
#[tokio::test]
async fn an_offer_made_while_an_apply_writes_its_record_is_told_to_ask_again() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    let mob = mob_id.as_str();
    let vault = second_mob(&host, definition("orders-vault")).await;
    seated(&host, &mob_id, "clerk", BTreeMap::new()).await;
    seated(&host, &vault, "teller", BTreeMap::new()).await;
    let exchange = host
        .work_order_host()
        .exchange()
        .await
        .expect("the exchange");
    let real = host.work_order_host_facts(host.mob_handle());
    let (_, _, of_the_vault) = graph_of(&host, &vault).await;
    let teller = member_key(&vault, "teller");
    let before = of_the_vault.offer_apply(&teller).await;
    let item = item_the_host_holds(&host, "an item for the clerk").await;
    let request = OfferWorkOrderRequest::transfer(
        WorkOrderDesignation::local(member_key(&mob_id, "clerk")),
        item.0.clone(),
        item.1,
    );
    let admission = || meerkat::WorkAdmissionKey::new("offer-at-a-write").expect("a key");

    // A real apply of the declaration that names the clerk, inside its
    // record's write.
    let declared = declaration(1, mob, &[("desk-to-clerk", "clerk")]);
    let writing = held_in_its_write(&exchange, &declared).await;
    let refused = as_the_host(&host, Arc::clone(&real))
        .offer_order(request.clone(), admission())
        .await;
    let meanwhile = of_the_vault.offer_apply(&teller).await;
    assert_eq!(
        refusal_code(refused),
        "authority_not_known",
        "the offer to a member of the mob whose names an apply is writing"
    );
    assert!(
        offered_by_the_host(&host).await.is_empty(),
        "nothing was written"
    );
    assert_eq!(
        (before, meanwhile),
        (
            WorkOfferApplyFact::NotDeclared,
            WorkOfferApplyFact::NotDeclared
        ),
        "a member of another mob is answered, in the meantime, as before"
    );

    // That write ends with no known outcome and wrote nothing. The
    // operator's apply names the clerk: it reads the record and marks the
    // seat the clerk has.
    ended_with_no_known_outcome(writing).await;
    let applied = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    assert_eq!(
        member_row(result(&applied), "clerk")["standing"],
        "pinned",
        "{applied}"
    );
    let admitted = as_the_host(&host, real)
        .offer_order(request, admission())
        .await
        .expect("the same offer, under the same key, once the apply has answered");
    assert!(
        matches!(admitted, meerkat::WorkOrderOutcome::Committed { .. }),
        "{admitted:?}"
    );
    shut_down(&host, &[&vault]).await;
}

/// After a write whose outcome is not known, an offer to a member that
/// write may have named is told to ask again, until the record is read
/// again; every other member is answered from what stands. The clerk is
/// declared and an apply reached its seat; the intake is seated and no
/// declaration names it. An apply that newly names the intake wrote its
/// record with an outcome that is not known. The host's offer to the
/// intake is told to ask again, and nothing is written for it; its offer
/// to the clerk is admitted as before. Once an operator's apply that names
/// both has answered, the offer to the intake, under the key that was told
/// to ask again, is admitted.
#[tokio::test]
async fn an_offer_to_a_member_a_write_of_no_known_outcome_may_have_named_is_told_to_ask_again() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    let mob = mob_id.as_str();
    seated_and_applied(&host, &mob_id, "clerk").await;
    seated(&host, &mob_id, "intake", BTreeMap::new()).await;
    let exchange = host
        .work_order_host()
        .exchange()
        .await
        .expect("the exchange");
    let real = host.work_order_host_facts(host.mob_handle());
    let offer_of = |member: &str, item: &(WorkItemId, u64)| {
        OfferWorkOrderRequest::transfer(
            WorkOrderDesignation::local(member_key(&mob_id, member)),
            item.0.clone(),
            item.1,
        )
    };
    let admission = |key: &str| meerkat::WorkAdmissionKey::new(key).expect("a key");
    let for_the_intake = item_the_host_holds(&host, "an item for the intake").await;
    let for_the_clerk = item_the_host_holds(&host, "an item for the clerk").await;

    // The table's next revision names the clerk and the intake. A real
    // apply of it comes to its record's write, and the call's writes end
    // with an outcome that is not known; the record was not written. The
    // carrier is held, so that no pass has the exchange apply the lost
    // write's declaration again while the row reads what it left.
    host.work_order_host().hold_the_carrier(true);
    let declared = declaration(
        2,
        mob,
        &[("desk-to-member", "clerk"), ("desk-to-intake", "intake")],
    );
    ended_with_no_known_outcome(held_in_its_write(&exchange, &declared).await).await;
    let refused = as_the_host(&host, Arc::clone(&real))
        .offer_order(offer_of("intake", &for_the_intake), admission("to-intake"))
        .await;
    assert_eq!(
        refusal_code(refused),
        "authority_not_known",
        "the offer to the member the write may have named"
    );
    assert!(
        offered_by_the_host(&host).await.is_empty(),
        "nothing was written"
    );
    let to_the_clerk = as_the_host(&host, Arc::clone(&real))
        .offer_order(offer_of("clerk", &for_the_clerk), admission("to-clerk"))
        .await
        .expect("the offer to another member of the mob is admitted as before");
    assert!(
        matches!(to_the_clerk, meerkat::WorkOrderOutcome::Committed { .. }),
        "{to_the_clerk:?}"
    );

    // The operator's apply names both: it reads the record and marks the
    // seats both have.
    let applied = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    assert_eq!(
        member_row(result(&applied), "intake")["standing"],
        "pinned",
        "{applied}"
    );
    let admitted = as_the_host(&host, real)
        .offer_order(offer_of("intake", &for_the_intake), admission("to-intake"))
        .await
        .expect("the offer to the intake, under the refused key, once the apply has answered");
    assert!(
        matches!(admitted, meerkat::WorkOrderOutcome::Committed { .. }),
        "{admitted:?}"
    );
}

/// The host's answers `inner`, where a real apply of the declaration
/// `declaration`, which newly names a member of the asked member's mob,
/// comes to be inside its record's write once Core has been given both
/// answers about an offer's acceptor, and before its commit asks for the
/// hold. The apply stands there until the row lets it end
/// ([`Self::write_ended`]).
struct WriteBegunSinceTheAnswers {
    inner: Arc<dyn WorkOrderHostFacts>,
    exchange: Arc<crate::work_order_exchange::WorkOrderExchange>,
    declaration: String,
    asked: std::sync::Mutex<(bool, bool)>,
    held: tokio::sync::Mutex<Option<ApplyHeldInItsWrite>>,
}

impl WriteBegunSinceTheAnswers {
    fn new(
        inner: &Arc<dyn WorkOrderHostFacts>,
        exchange: &Arc<crate::work_order_exchange::WorkOrderExchange>,
        declaration: &str,
    ) -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::clone(inner),
            exchange: Arc::clone(exchange),
            declaration: declaration.to_string(),
            asked: std::sync::Mutex::new((false, false)),
            held: tokio::sync::Mutex::new(None),
        })
    }

    /// Note one answer as given; once both are, the write begins, once.
    async fn answered(&self, seat: bool) {
        let both = {
            let mut asked = self
                .asked
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let before = asked.0 && asked.1;
            if seat {
                asked.0 = true;
            } else {
                asked.1 = true;
            }
            !before && asked.0 && asked.1
        };
        if both {
            *self.held.lock().await =
                Some(held_in_its_write(&self.exchange, &self.declaration).await);
        }
    }

    /// Let the apply's write end, with an outcome that is not known.
    async fn write_ended(&self) {
        let held = self
            .held
            .lock()
            .await
            .take()
            .expect("the apply came to its record's write");
        ended_with_no_known_outcome(held).await;
    }
}

#[async_trait::async_trait]
impl WorkOrderHostFacts for WriteBegunSinceTheAnswers {
    /// The double changes nothing of this answer and hands the question
    /// on: Core's default would answer "cannot tell" in the host's place.
    async fn seat_end(&self, key: &WorkOwnerKey, seat: WorkMemberSeat) -> meerkat::WorkSeatEndFact {
        self.inner.seat_end(key, seat).await
    }

    /// The double hands the notice on: Core's default would drop it, and
    /// the host's carrier would not be asked for its pass.
    fn exchange_order_moved(&self, exchange: &WorkExchangeId) {
        self.inner.exchange_order_moved(exchange);
    }

    /// The double changes nothing of this answer and hands the question
    /// on: Core's default would answer "not known" in the host's place.
    async fn sending_half_carried(
        &self,
        exchange: &WorkExchangeId,
        generation: u64,
        order: &meerkat::WorkOrderId,
    ) -> meerkat::WorkOrderCarried {
        self.inner
            .sending_half_carried(exchange, generation, order)
            .await
    }

    async fn member_seat(&self, key: &WorkOwnerKey) -> WorkMemberSeatFact {
        let answer = self.inner.member_seat(key).await;
        self.answered(true).await;
        answer
    }

    async fn offer_apply(&self, key: &WorkOwnerKey) -> WorkOfferApplyFact {
        let answer = self.inner.offer_apply(key).await;
        self.answered(false).await;
        answer
    }

    async fn exchange_generation(
        &self,
        exchange: &WorkExchangeId,
        usage: meerkat::WorkExchangeUse<'_>,
    ) -> meerkat::WorkExchangeAnswer {
        self.inner.exchange_generation(exchange, usage).await
    }

    fn commit_while_current(
        &self,
        answers: &[WorkOrderHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> meerkat::WorkOrderHoldAnswer {
        self.inner.commit_while_current(answers, commit)
    }
}

/// An offer whose commit meets an apply inside its record's write is told
/// to ask again. The host answers about the clerk, which an apply reached:
/// its seat, and the apply to that seat. Then an apply that newly names
/// another member of the clerk's mob begins its write. The hold of the
/// offer's commit reads the clerk's apply again, and it is "not known":
/// the host could not hold its answer, so the commit does not run, the
/// offer is told to ask again and nothing is written. Once an operator's
/// apply has answered, the same offer, under the same key, is admitted.
#[tokio::test]
async fn an_offer_whose_commit_meets_an_apply_inside_its_write_is_told_to_ask_again() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    seated_and_applied(&host, &mob_id, "clerk").await;
    let exchange = host
        .work_order_host()
        .exchange()
        .await
        .expect("the exchange");
    let real = host.work_order_host_facts(host.mob_handle());
    let item = item_the_host_holds(&host, "an item for the clerk").await;
    let request = OfferWorkOrderRequest::transfer(
        WorkOrderDesignation::local(member_key(&mob_id, "clerk")),
        item.0.clone(),
        item.1,
    );
    let admission = || meerkat::WorkAdmissionKey::new("offer-into-a-write").expect("a key");

    // The table's next revision also names the intake, a member of the
    // clerk's mob that no pair named before.
    let widened = declaration(
        2,
        mob_id.as_str(),
        &[("desk-to-member", "clerk"), ("desk-to-intake", "intake")],
    );
    let writing = WriteBegunSinceTheAnswers::new(&real, &exchange, &widened);
    let refused = as_the_host(&host, Arc::clone(&writing) as Arc<dyn WorkOrderHostFacts>)
        .offer_order(request.clone(), admission())
        .await;
    assert_eq!(
        refusal_code(refused),
        "authority_not_known",
        "the offer whose commit met the write"
    );
    assert!(
        offered_by_the_host(&host).await.is_empty(),
        "nothing was written"
    );

    // The call's writes end with no known outcome and wrote nothing. The
    // operator's apply of that declaration reads the record and answers,
    // and marks the clerk's seat.
    writing.write_ended().await;
    let again = stdio(&host, APPLY, json!({ "declaration": widened })).await;
    assert_eq!(
        member_row(result(&again), "clerk")["standing"],
        "pinned",
        "{again}"
    );
    let admitted = as_the_host(&host, real)
        .offer_order(request, admission())
        .await
        .expect("the same offer, under the same key, once the apply has answered");
    assert!(
        matches!(admitted, meerkat::WorkOrderOutcome::Committed { .. }),
        "{admitted:?}"
    );
}

/// While an apply is inside its record's write, a member's own offer is
/// told to ask again for every name of the mob alike. The bursar is read
/// as private to a person in the seat it holds, and an apply that newly
/// names it is inside its write; no member holds the name "ghost". A
/// colleague's offer to the bursar and its offer to the ghost get the same
/// answer, whole, and that answer is to ask again; nothing is written.
/// Once an operator's apply that names the bursar has answered, both are
/// answered as a name no member holds is: the one refusal, in the same
/// words.
#[tokio::test]
async fn a_members_offer_while_an_apply_writes_its_record_is_asked_again_for_every_name_alike() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    let mob = mob_id.as_str();
    seated(&host, &mob_id, "liaison", BTreeMap::new()).await;
    seated(&host, &mob_id, "bursar", BTreeMap::new()).await;
    let exchange = host
        .work_order_host()
        .exchange()
        .await
        .expect("the exchange");
    let facts = host.work_order_host_facts(host.mob_handle());
    let liaison = member_key(&mob_id, "liaison");
    let liaison_seat = facts
        .member_seat(&liaison)
        .await
        .seat()
        .expect("the liaison's seat");
    let as_the_liaison = host
        .workgraph_service()
        .expect("the WorkGraph service")
        .bound_to(
            WorkActor::mob_member(liaison.clone(), liaison_seat).expect("the liaison's actor"),
        )
        .with_order_host_facts(Arc::clone(&facts));
    let item = item_held_by(&host, "an item the liaison hands on", liaison).await;

    crate::workgraph_admission::read_a_member_as_private_in_tests(&mob_id, "bursar", true);
    // A real apply of the declaration that names the bursar, inside its
    // record's write.
    let declared = declaration(1, mob, &[("desk-to-bursar", "bursar")]);
    let writing = held_in_its_write(&exchange, &declared).await;
    let writing_private = offer_refused_as(
        &as_the_liaison,
        &mob_id,
        "bursar",
        &item,
        "to-bursar-writing",
    )
    .await;
    let writing_free =
        offer_refused_as(&as_the_liaison, &mob_id, "ghost", &item, "to-ghost-writing").await;

    // That write ends with no known outcome and wrote nothing. The
    // operator's apply names the bursar: it reads the record, and marks no
    // seat for a member private to a person.
    ended_with_no_known_outcome(writing).await;
    let applied = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    let bursar = member_row(result(&applied), "bursar").clone();
    let applied_private =
        offer_refused_as(&as_the_liaison, &mob_id, "bursar", &item, "to-bursar").await;
    let applied_free = offer_refused_as(&as_the_liaison, &mob_id, "ghost", &item, "to-ghost").await;
    crate::workgraph_admission::read_a_member_as_private_in_tests(&mob_id, "bursar", false);

    assert_eq!(
        (bursar["standing"].clone(), bursar["reason"].clone()),
        (json!("not_pinned"), json!("private_member")),
        "the fixture: the apply marks no seat for the bursar: {bursar}"
    );
    assert_eq!(
        writing_private.1, writing_free.1,
        "while the apply writes: the same answer, whole, for a member private to a person and \
         for a name no member holds"
    );
    assert_eq!(
        writing_private.0, "authority_not_known",
        "while the apply writes, an offer to either is told to ask again: {}",
        writing_private.1
    );
    assert_eq!(
        applied_private.1, applied_free.1,
        "once the apply has answered: the same answer, whole, for both"
    );
    assert_eq!(
        applied_private.0, "authority_not_live",
        "once the apply has answered, both are answered as a name no member holds: {}",
        applied_private.1
    );
    let (orders, _) = as_the_liaison
        .orders_page(meerkat::WorkOrderFilter::default())
        .await
        .expect("the liaison's orders");
    assert!(orders.is_empty(), "nothing was written: {orders:?}");
}

// The rows of an offer across that was admitted and is not carried: what
// the operator's read and a follower's read say of it, and what starts
// the pass that carries it.

/// What the host's read of its exchange says the carrier left not carried
/// under the pair `pair`, once `settled` holds of it: the pair's
/// `not_carried`, and nothing where the pair holds no such member. The
/// member is absent where nothing is not carried: a read that holds it
/// with no entry fails the row. A pass is asked for off the call that
/// prompts it, so the read is asked again until it says what the row
/// waits for.
async fn not_carried_once(
    host: &UnifiedRuntime,
    pair: &str,
    settled: impl Fn(&[Value]) -> bool,
) -> Vec<Value> {
    let mut last = Vec::new();
    for _ in 0..600 {
        let read = stdio(host, GET, json!({})).await;
        let left = not_carried_in(result(&read), pair);
        assert_ne!(
            left,
            Some(json!([])),
            "`not_carried` is absent where nothing is not carried, and never empty: {read}"
        );
        let left = left
            .as_ref()
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if settled(&left) {
            return left;
        }
        last = left;
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!(
        "what the host's read says is not carried under {pair} is not what the row waits for \
         within half a minute; the last read: {last:?}; the carrier: {:?}",
        host.work_order_host().carrier_notes()
    );
}

/// What a follower of [`ACROSS`] reads at the host's door of the launch
/// mob: the list under the pair and the read of the order `id` with the
/// pair, each answer whole.
async fn followed_at_the_host_door(host: &UnifiedRuntime, id: &Value) -> (Value, Value) {
    let page = stdio(host, LIST, json!({ "exchange": ACROSS })).await;
    let read = stdio(host, ORDER, json!({ "order_id": id, "exchange": ACROSS })).await;
    (page, read)
}

/// The follower's two reads `page` and `read` say that the order `id` is
/// not yet carried, and nothing of why.
fn assert_not_yet_carried_and_no_cause(page: &Value, read: &Value, id: &Value) {
    assert_eq!(
        result(page)["not_yet_carried"],
        json!([id]),
        "the follower's list names the order as not yet carried: {page}"
    );
    assert_eq!(
        result(read)["not_yet_carried"],
        json!(true),
        "the follower's read of the order says it is not yet carried: {read}"
    );
    for told in [page, read] {
        let text = told.to_string();
        assert!(
            !text.contains("\"cause\"")
                && !text.contains("\"order_refusal\"")
                && !text.contains("authority_not_"),
            "a follower is told no cause: {told}"
        );
    }
}

/// The follower's two reads `page` and `read` say nothing of an order not
/// carried.
fn assert_nothing_not_yet_carried(page: &Value, read: &Value) {
    for told in [page, read] {
        assert!(
            result(told).get("not_yet_carried").is_none(),
            "nothing is not yet carried: {told}"
        );
    }
}

/// What the pair `pair` of the apply's or the read's result `answer` says
/// is not carried: its `not_carried`, and `None` where the pair holds no
/// such member. The answer names the pair.
fn not_carried_in(answer: &Value, pair: &str) -> Option<Value> {
    let row = answer["pairs"]
        .as_array()
        .and_then(|pairs| pairs.iter().find(|row| row["id"] == pair));
    let Some(row) = row else {
        panic!("the answer names the pair {pair}: {answer}");
    };
    row.get("not_carried").cloned()
}

/// An offer across that is admitted while the accepting mob is not loaded
/// is shown as what it is. The liaison's offer commits; the carrier loads no
/// mob, and the operator's read says under the pair that the order is not
/// carried because the accepting mob is not loaded, while a follower of
/// the pair reads that the order is not yet carried and no cause. When the
/// accepting mob is loaded, a pass runs by itself: the offer is tried, Core
/// refuses it for a member no apply reached in that load, and the
/// operator's read says so, with Core's code. The operator's apply in that
/// load carries the offer before it answers, and nothing is left to show.
#[tokio::test]
async fn an_offer_to_a_mob_that_is_not_loaded_is_shown_not_carried_and_why_until_it_is_carried() {
    let desks = StoredDesks::new();
    let host = desks.launch().await;
    let desk = desks.desk.clone();
    let vault = second_mob(&host, definition("orders-vault")).await;
    seated(&host, &desk, "liaison", BTreeMap::new()).await;
    seated(&host, &vault, "teller", BTreeMap::new()).await;
    let declared = pair_between(1, ACROSS, &desk, &["liaison"], &vault, "teller");
    let applied = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    assert_eq!(
        offerer_row(result(&applied), "liaison")["standing"],
        "pinned",
        "{applied}"
    );
    assert_eq!(
        not_carried_in(result(&applied), ACROSS),
        None,
        "before any offer the pair holds no `not_carried`: {applied}"
    );

    put_to_sleep(&host, &vault).await;
    let offered = desks
        .calls(
            &host,
            &desk,
            "liaison",
            "liaison-offers",
            "workgraph_order_offer",
            TwoMobs::offer_across("count the vault", "liaison-offers"),
        )
        .await;
    assert!(offered.contains("committed"), "the offer across: {offered}");
    let sent = orders_of(&host, &desk, "liaison").await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    let id = json!(sent[0].id);

    let asleep = not_carried_once(&host, ACROSS, |left| !left.is_empty()).await;
    assert_eq!(
        asleep,
        vec![json!({
            "order_id": id,
            "direction": "offer",
            "cause": "accepting_mob_not_loaded",
        })],
        "while the accepting mob is not loaded"
    );
    assert!(not_loaded(&host, &vault).await, "the pass loaded no mob");
    let (page, read) = followed_at_the_host_door(&host, &id).await;
    assert_not_yet_carried_and_no_cause(&page, &read, &id);

    // A request that names the mob loads it. No other step is made: the
    // pass that tries the offer is started by the mob's entry.
    graph_of(&host, &vault).await;
    let loaded = not_carried_once(&host, ACROSS, |left| {
        left.iter()
            .any(|fact| fact["order_refusal"] == "authority_not_live")
    })
    .await;
    assert_eq!(
        loaded,
        vec![json!({
            "order_id": id,
            "direction": "offer",
            "cause": "refused",
            "order_refusal": "authority_not_live",
        })],
        "once the accepting mob is loaded, and no apply was made in that load"
    );

    // The operator's apply in that load carries what waited, before it
    // answers: the pair holds no `not_carried` again.
    let applied = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    assert_eq!(
        not_carried_in(result(&applied), ACROSS),
        None,
        "the apply's answer is read after its own pass: {applied}"
    );
    the_order_in(&host, &vault, "teller", meerkat::WorkOrderState::Offered).await;
    let after = stdio(&host, GET, json!({})).await;
    assert_eq!(not_carried_in(result(&after), ACROSS), None, "{after}");
    let (page, read) = followed_at_the_host_door(&host, &id).await;
    assert_nothing_not_yet_carried(&page, &read);
    shut_down(&host, &[&vault]).await;
}

/// An offer across that Core refuses at the other side is shown not
/// carried, with the refusal. The accepting mob is loaded again, so no
/// apply stands for its member in this load. The liaison's offer commits;
/// the carrier's offer of the receiving half is refused, and nothing is
/// written there. The operator's read says under the pair that the order
/// is not carried because Core refused it, with Core's code; a follower
/// reads that it is not yet carried and no cause. The operator's apply
/// carries it before it answers: the apply's answer and the reads after it
/// show nothing not carried.
#[tokio::test]
async fn an_offer_refused_at_the_other_side_is_shown_not_carried_with_the_refusal() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    mobs.host
        .work_order_host()
        .exchange()
        .await
        .expect("the exchange")
        .mob_loaded(mobs.vault.as_str());
    let before = stdio(&mobs.host, GET, json!({})).await;
    assert_eq!(
        not_carried_in(result(&before), ACROSS),
        None,
        "before any offer the pair holds no `not_carried`: {before}"
    );

    let offered = mobs
        .at_the_desk(
            "liaison",
            "offer",
            "workgraph_order_offer",
            TwoMobs::offer_across("count the vault", "liaison-offers"),
        )
        .await;
    assert!(offered.contains("committed"), "the offer across: {offered}");
    let sent = mobs.sent().await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    let id = json!(sent[0].id);

    let refused = not_carried_once(&mobs.host, ACROSS, |left| !left.is_empty()).await;
    assert_eq!(
        refused,
        vec![json!({
            "order_id": id,
            "direction": "offer",
            "cause": "refused",
            "order_refusal": "authority_not_live",
        })],
        "the offer Core refused at the other side"
    );
    assert!(
        mobs.received().await.is_empty(),
        "nothing was written in the accepting mob's graph"
    );
    let (page, read) = followed_at_the_host_door(&mobs.host, &id).await;
    assert_not_yet_carried_and_no_cause(&page, &read, &id);

    let applied = mobs.apply().await;
    assert_eq!(
        not_carried_in(&applied, ACROSS),
        None,
        "the apply's answer is read after its own pass: {applied}"
    );
    assert_eq!(mobs.received().await.len(), 1, "the offer was carried");
    let after = stdio(&mobs.host, GET, json!({})).await;
    assert_eq!(not_carried_in(result(&after), ACROSS), None, "{after}");
    let (page, read) = followed_at_the_host_door(&mobs.host, &id).await;
    assert_nothing_not_yet_carried(&page, &read);
}

/// The answers `inner` the host's carrier acts on, where a change of the
/// roster of `mob` begins once the carrier was given the apply of the
/// member it offers a receiving half to, and is over once that offer's
/// commit was asked. It does so for one offer: while `armed` is set.
/// Where `paused` is set, the carrier's offer stands still once the
/// carrier was given the seat of the member it offers to: the double says
/// that it got there (the first of the two) and goes on when the row says
/// so (the second), so a row can make a change while the carrier's pass
/// is under way.
struct RosterChangeMeetsTheCarriersCommit {
    inner: Arc<dyn WorkOrderHostFacts>,
    mob: meerkat_mob::MobHandle,
    armed: Arc<std::sync::atomic::AtomicBool>,
    paused: Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>,
    changing: std::sync::Mutex<Option<Box<dyn std::any::Any + Send>>>,
}

#[async_trait::async_trait]
impl WorkOrderHostFacts for RosterChangeMeetsTheCarriersCommit {
    /// The double changes nothing of this answer and hands the question
    /// on: Core's default would answer "not known" in the host's place.
    async fn sending_half_carried(
        &self,
        exchange: &WorkExchangeId,
        generation: u64,
        order: &meerkat::WorkOrderId,
    ) -> meerkat::WorkOrderCarried {
        self.inner
            .sending_half_carried(exchange, generation, order)
            .await
    }

    async fn member_seat(&self, key: &WorkOwnerKey) -> WorkMemberSeatFact {
        let answer = self.inner.member_seat(key).await;
        if let Some((reached, go_on)) = &self.paused
            && self.armed.load(std::sync::atomic::Ordering::SeqCst)
        {
            reached.notify_one();
            go_on.notified().await;
        }
        answer
    }

    async fn seat_end(&self, key: &WorkOwnerKey, seat: WorkMemberSeat) -> meerkat::WorkSeatEndFact {
        self.inner.seat_end(key, seat).await
    }

    async fn offer_apply(&self, key: &WorkOwnerKey) -> WorkOfferApplyFact {
        let answer = self.inner.offer_apply(key).await;
        if self.armed.swap(false, std::sync::atomic::Ordering::SeqCst) {
            let changing = self.mob.hold_roster_write_for_test().await;
            *self
                .changing
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(changing);
        }
        answer
    }

    async fn exchange_generation(
        &self,
        exchange: &WorkExchangeId,
        usage: meerkat::WorkExchangeUse<'_>,
    ) -> meerkat::WorkExchangeAnswer {
        self.inner.exchange_generation(exchange, usage).await
    }

    fn commit_while_current(
        &self,
        answers: &[WorkOrderHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> meerkat::WorkOrderHoldAnswer {
        let ran = self.inner.commit_while_current(answers, commit);
        // The roster's change, if one was in progress, is over after the
        // commit was asked.
        self.changing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        ran
    }

    fn exchange_order_moved(&self, exchange: &WorkExchangeId) {
        self.inner.exchange_order_moved(exchange);
    }
}

// The rows of what the carrier does once Core told it to ask again. Core's
// code does not tell the cause, and nothing of an order moves when the
// cause is over. They count the carrier's asks of the offer, which the
// row's own double sees: a pass that carries an offer is followed by one
// more pass (Core tells the host of the carrier's own commit), which asks
// nothing, so the passes are not what is counted.

/// The answers `inner` the host's carrier acts on, with a count of the
/// carrier's asks of an offer: for each ask, Core asks the apply of the
/// member the offer is made to once, whatever the seat was answered.
struct TheCarriersAsksCounted {
    inner: Arc<dyn WorkOrderHostFacts>,
    asked: Arc<std::sync::atomic::AtomicUsize>,
}

#[async_trait::async_trait]
impl WorkOrderHostFacts for TheCarriersAsksCounted {
    async fn member_seat(&self, key: &WorkOwnerKey) -> WorkMemberSeatFact {
        self.inner.member_seat(key).await
    }

    async fn seat_end(&self, key: &WorkOwnerKey, seat: WorkMemberSeat) -> meerkat::WorkSeatEndFact {
        self.inner.seat_end(key, seat).await
    }

    async fn offer_apply(&self, key: &WorkOwnerKey) -> WorkOfferApplyFact {
        // Counted once the answer is given: a row that reads the count
        // knows what stood when the ask was answered.
        let answer = self.inner.offer_apply(key).await;
        self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        answer
    }

    async fn exchange_generation(
        &self,
        exchange: &WorkExchangeId,
        usage: meerkat::WorkExchangeUse<'_>,
    ) -> meerkat::WorkExchangeAnswer {
        self.inner.exchange_generation(exchange, usage).await
    }

    fn commit_while_current(
        &self,
        answers: &[WorkOrderHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> meerkat::WorkOrderHoldAnswer {
        self.inner.commit_while_current(answers, commit)
    }

    fn exchange_order_moved(&self, exchange: &WorkExchangeId) {
        self.inner.exchange_order_moved(exchange);
    }

    async fn sending_half_carried(
        &self,
        exchange: &WorkExchangeId,
        generation: u64,
        order: &meerkat::WorkOrderId,
    ) -> meerkat::WorkOrderCarried {
        self.inner
            .sending_half_carried(exchange, generation, order)
            .await
    }
}

/// Count the asks the carrier of `mobs`' host makes of an offer from now
/// on. Where `meets` names a mob and a switch, a change of that mob's
/// roster meets the commit of the carrier's next ask while the switch is
/// set ([`RosterChangeMeetsTheCarriersCommit`]): the roster's write side is
/// held from Core's questions until the commit was asked, and let go with
/// nothing published.
fn counting_the_carriers_asks(
    mobs: &TwoMobs,
    meets: Option<(meerkat_mob::MobHandle, Arc<std::sync::atomic::AtomicBool>)>,
) -> Arc<std::sync::atomic::AtomicUsize> {
    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    mobs.host
        .work_order_host()
        .wrap_the_carried_facts_in_tests(Some(Arc::new({
            let asked = Arc::clone(&asked);
            move |inner| {
                let inner = match &meets {
                    Some((mob, armed)) => Arc::new(RosterChangeMeetsTheCarriersCommit {
                        inner,
                        mob: mob.clone(),
                        armed: Arc::clone(armed),
                        paused: None,
                        changing: std::sync::Mutex::new(None),
                    }) as Arc<dyn WorkOrderHostFacts>,
                    None => inner,
                };
                Arc::new(TheCarriersAsksCounted {
                    inner,
                    asked: Arc::clone(&asked),
                }) as Arc<dyn WorkOrderHostFacts>
            }
        })));
    asked
}

/// What the two mobs of a row publish from a moment on, for the row to
/// say in a failure's text whether a mob published while the row waited:
/// a change a mob publishes is a prompt of the carrier's, so a row that
/// counts asks has to know of one it did not make.
struct Publications {
    desk: meerkat_mob::MobMachineStateChanges,
    vault: meerkat_mob::MobMachineStateChanges,
}

impl Publications {
    /// Whether `changes` holds a change that was not seen yet; it is seen
    /// from here on.
    fn unseen(changes: &mut meerkat_mob::MobMachineStateChanges) -> bool {
        futures::FutureExt::now_or_never(tokio::task::unconstrained(changes.changed())).is_some()
    }

    /// What the two mobs of `mobs` publish from now on.
    async fn from_now(mobs: &TwoMobs) -> Self {
        let (desk, _, _) = graph_of(&mobs.host, &mobs.desk).await;
        let (vault, _, _) = graph_of(&mobs.host, &mobs.vault).await;
        let mut publications = Self {
            desk: desk.machine_state_changes(),
            vault: vault.machine_state_changes(),
        };
        Self::unseen(&mut publications.desk);
        Self::unseen(&mut publications.vault);
        publications
    }

    /// Whether each mob published since this was last asked, in words.
    fn since(&mut self) -> String {
        format!(
            "published meanwhile: the offering mob {}, the accepting mob {}",
            Self::unseen(&mut self.desk),
            Self::unseen(&mut self.vault)
        )
    }
}

/// Each member of `mobs` makes one turn through its own tool. A mob
/// publishes when a member it seated ends its first run: after these
/// turns that lies behind, and the rows below make no further turn, so a
/// mob publishes nothing more by itself.
async fn every_member_has_made_a_turn(mobs: &TwoMobs) {
    for member in ["liaison", "clerk"] {
        let listed = mobs
            .at_the_desk(
                member,
                &format!("{member}-makes-a-turn"),
                "workgraph_order_list",
                json!({}),
            )
            .await;
        assert!(listed.contains("is_error: false"), "{member}: {listed}");
    }
    let listed = mobs
        .at_the_vault("teller-makes-a-turn", "workgraph_order_list", json!({}))
        .await;
    assert!(listed.contains("is_error: false"), "the teller: {listed}");
}

/// The liaison offers `title` across under `key` on its own service, in the
/// seat it holds, with the host's answers: Core's offer, as its tool
/// makes it, with no turn of the liaison's. The sending half as the liaison
/// reads it.
async fn the_liaison_offers_across_with_no_turn(
    mobs: &TwoMobs,
    title: &str,
    key: &str,
) -> meerkat::WorkOrderRead {
    let (_, service, facts) = graph_of(&mobs.host, &mobs.desk).await;
    let liaison = member_key(&mobs.desk, "liaison");
    let seat = facts
        .member_seat(&liaison)
        .await
        .seat()
        .expect("the liaison's seat");
    let service = service
        .bound_to(WorkActor::mob_member(liaison, seat).expect("the liaison's actor"))
        .with_order_host_facts(facts);
    let offered = service
        .offer_order(
            OfferWorkOrderRequest::assign(
                WorkOrderDesignation::counterpart(
                    WorkExchangeId::new(ACROSS).expect("the pair's id"),
                    meerkat::WorkCounterpartPartyRef::new("teller")
                        .expect("the accepting member's name"),
                ),
                meerkat::ProposedWorkItem::new(title),
            ),
            meerkat::WorkAdmissionKey::new(key).expect("a key"),
        )
        .await
        .expect("the offer across is admitted");
    let id = offered
        .receipt()
        .expect("the offer across commits")
        .order_id
        .clone();
    service.get_order(&id).await.expect("the sending half")
}

/// Wait until the carrier has asked the offer `wanted` times: a fact the
/// carrier makes by itself, waited for half a minute.
async fn the_carrier_asked(
    mobs: &TwoMobs,
    asked: &std::sync::atomic::AtomicUsize,
    wanted: usize,
    publications: &mut Publications,
) {
    for _ in 0..600 {
        if asked.load(std::sync::atomic::Ordering::SeqCst) >= wanted {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!(
        "the carrier asked the offer {} times and not {wanted} within half a minute; {}; the \
         carrier: {:?}",
        asked.load(std::sync::atomic::Ordering::SeqCst),
        publications.since(),
        mobs.host.work_order_host().carrier_notes()
    );
}

/// The carrier asks the offer no further time. The row waits for a
/// fact: the carrier at rest (no pass runs, none is owed and no wait for
/// the rosters is in flight, which the carrier's state says in a test
/// build), waited for half a minute. At rest it stands at `wanted` asks,
/// and nothing the carrier began asks the offer again. Half a second on
/// the clock follows as a backstop for what that fact does not count, a
/// wait for a mob's published change that has just woken: the backstop
/// can miss a late ask, and is red only where one follows. The mobs
/// published nothing meanwhile, or the row's scene did not hold.
async fn the_carrier_asks_no_further(
    mobs: &TwoMobs,
    asked: &std::sync::atomic::AtomicUsize,
    wanted: usize,
    publications: &mut Publications,
    when: &str,
) {
    let mut at_rest = false;
    for _ in 0..3000 {
        at_rest = mobs.host.work_order_host().carrier_at_rest();
        if at_rest {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(
        at_rest,
        "{when}: the carrier does not come to rest within half a minute; {}; the carrier: {:?}",
        publications.since(),
        mobs.host.work_order_host().carrier_notes()
    );
    for _ in 0..=10 {
        let now = asked.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            now,
            wanted,
            "{when}: the carrier asked the offer {now} times, and {wanted} are all it asks; {}",
            publications.since()
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

/// The teller's orders, once it has one: the receiving half, which the
/// carrier writes by itself, waited for half a minute.
async fn received_by_itself(
    mobs: &TwoMobs,
    publications: &mut Publications,
) -> Vec<meerkat::WorkOrderRead> {
    for _ in 0..600 {
        let received = mobs.received().await;
        if !received.is_empty() {
            return received;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!(
        "the receiving half is not there within half a minute; {}; the carrier: {:?}",
        publications.since(),
        mobs.host.work_order_host().carrier_notes()
    );
}

/// An offer whose commit met a change of the accepting mob's roster is
/// asked once more, and carried, with no step of anybody and nothing
/// published. The carrier's offer of the receiving half meets a change of
/// the accepting mob's roster that begins between Core's questions and its
/// commit: the host could not hold its answers, Core says to ask again,
/// and nothing is written. The roster's write side is let go with nothing
/// published. The carrier, which takes the read side of each of the two
/// mobs' rosters once after an ask-again, makes one more pass when they
/// are free: the offer is asked a second time and the receiving half is
/// there. It is asked no third time.
///
/// The change of the roster is the roster's write side held by the row's
/// double (the mob's own test hold, which publishes nothing when it is let
/// go). The double stands around the carrier's own answers because this
/// refusal cannot be reached without it: the host's answers wait behind a
/// change of the roster that is in progress, so Core says to ask again
/// only where a change begins between its questions and its commit.
#[tokio::test]
async fn an_offer_whose_commit_met_a_roster_change_is_asked_once_more_and_carried() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    every_member_has_made_a_turn(&mobs).await;
    let (vault, _, _) = graph_of(&mobs.host, &mobs.vault).await;
    let armed = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let asked = counting_the_carriers_asks(&mobs, Some((vault, Arc::clone(&armed))));
    let mut publications = Publications::from_now(&mobs).await;

    let sent =
        the_liaison_offers_across_with_no_turn(&mobs, "count the vault", "liaison-offers").await;
    assert_eq!(sent.state, meerkat::WorkOrderState::Offered);
    let received = received_by_itself(&mobs, &mut publications).await;
    assert_eq!(received.len(), 1, "{received:?}");
    assert!(
        !armed.load(std::sync::atomic::Ordering::SeqCst),
        "the fixture: the roster's change met the commit of the carrier's first ask"
    );
    assert_eq!(
        asked.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "the offer was refused once and carried at the carrier's second ask; {}",
        publications.since()
    );
    not_carried_once(&mobs.host, ACROSS, <[Value]>::is_empty).await;
    the_carrier_asks_no_further(&mobs, &asked, 2, &mut publications, "once carried").await;
}

/// An offer told to ask again for a cause that lasts is asked once more
/// and no further. The accepting mob cannot answer for the member the
/// offer is made to, and goes on not answering: the host's seat answer is
/// "not known", Core says to ask again, and nothing is written. That is
/// not a roster being changed, and Core's code does not say so: the
/// carrier takes the read side of the two rosters once, which are free,
/// and asks once more. It is told to ask again and makes no third ask:
/// that wake is used for the row, and no mob published a change. The
/// operator's read shows the order not carried, refused with Core's code,
/// and the liaison reads `not_yet` on it. When the mob answers again, nothing
/// moves by that; the operator's next apply makes a pass, and the offer is
/// carried.
#[tokio::test]
async fn an_offer_told_to_ask_again_for_a_cause_that_lasts_is_asked_once_more_and_no_further() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    every_member_has_made_a_turn(&mobs).await;
    let (vault, _, _) = graph_of(&mobs.host, &mobs.vault).await;
    let asked = counting_the_carriers_asks(&mobs, None);
    crate::workgraph_admission::fail_the_read_of_a_member_in_tests(&vault, "teller", true);
    let mut publications = Publications::from_now(&mobs).await;

    let sent =
        the_liaison_offers_across_with_no_turn(&mobs, "count the vault", "liaison-offers").await;
    the_carrier_asked(&mobs, &asked, 2, &mut publications).await;
    the_carrier_asks_no_further(&mobs, &asked, 2, &mut publications, "while the cause lasts").await;

    // What stands meanwhile: the operator reads the order not carried,
    // with Core's code, and the member that offered it reads `not_yet`.
    let left = not_carried_once(&mobs.host, ACROSS, |left| !left.is_empty()).await;
    assert_eq!(
        left,
        vec![json!({
            "order_id": sent.id,
            "direction": "offer",
            "cause": "refused",
            "order_refusal": "authority_not_known",
        })],
        "the offer Core told the carrier to ask again"
    );
    let own = mobs.sent().await;
    assert_eq!(own.len(), 1, "{own:?}");
    assert_eq!(
        own[0].carried,
        Some(meerkat::WorkOrderCarried::NotYet),
        "the liaison reads its offer as not yet carried: {own:?}"
    );

    // The cause ends, and nothing is published: no pass follows by that.
    crate::workgraph_admission::fail_the_read_of_a_member_in_tests(&vault, "teller", false);
    the_carrier_asks_no_further(&mobs, &asked, 2, &mut publications, "once the cause ended").await;
    // The operator's apply is a prompt of the carrier's: its pass carries
    // the offer.
    let applied = mobs.apply().await;
    assert_eq!(
        not_carried_in(&applied, ACROSS),
        None,
        "the apply's answer is read after its own pass: {applied}"
    );
    assert_eq!(mobs.received().await.len(), 1, "the offer was carried");
    assert_eq!(
        asked.load(std::sync::atomic::Ordering::SeqCst),
        3,
        "the apply's pass asked the offer the third time"
    );
}

/// After an ask-again that ended with nothing published, one published
/// change carries the offer. A real apply stands inside its record's write
/// and newly names a member of the accepting mob: the host has not
/// decided, its answer about the apply of any member of that mob is "not
/// known", and Core tells the carrier to ask again. The carrier asks once
/// more when the rosters are free, is told the same, and asks no further.
/// The apply's write then ends with an outcome that is not known, with no
/// prompt of the carrier's and nothing published (the apply is the
/// exchange's own, not the door's): no pass follows, and the operator's
/// read shows the order not carried still. A member is then
/// seated in the accepting mob, a change that mob publishes: the carrier,
/// which follows what the row's two mobs publish from before its pass's
/// first input, makes a pass (which first has the exchange apply the lost
/// write's declaration again), the offer is asked the third time, and the
/// receiving half is there. Nothing the mob publishes after that asks the
/// offer again.
#[tokio::test]
async fn after_an_ask_again_that_ended_unpublished_one_published_change_carries_the_offer() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    every_member_has_made_a_turn(&mobs).await;
    let exchange = mobs
        .host
        .work_order_host()
        .exchange()
        .await
        .expect("the exchange");
    let asked = counting_the_carriers_asks(&mobs, None);
    // The same table at its next revision, with one more pair, which names
    // a member of the accepting mob that no pair named before: a real
    // apply of it, inside its record's write. While it stands there, every
    // name of that mob is "not known", the teller's included.
    let widened = format!(
        "{}\n[[work_order_exchange.pair]]\nid = \"desk-to-vault-audit\"\nofferer_mob = \"{}\"\n\
         offerer_members = [\"liaison\"]\nacceptor_mob = \"{}\"\nacceptor_member = \"inspector\"\n",
        pair_between(2, ACROSS, &mobs.desk, &["liaison"], &mobs.vault, "teller"),
        mobs.desk,
        mobs.vault
    );
    let writing = held_in_its_write(&exchange, &widened).await;
    let mut publications = Publications::from_now(&mobs).await;

    let sent =
        the_liaison_offers_across_with_no_turn(&mobs, "count the vault", "liaison-offers").await;
    the_carrier_asked(&mobs, &asked, 2, &mut publications).await;
    // The write ends only once the carrier is at rest: its second ask was
    // answered and ended while the apply stood inside its write.
    the_carrier_asks_no_further(&mobs, &asked, 2, &mut publications, "while the mark stands").await;
    ended_with_no_known_outcome(writing).await;
    the_carrier_asks_no_further(&mobs, &asked, 2, &mut publications, "once the mark went").await;
    let left = not_carried_once(&mobs.host, ACROSS, |left| !left.is_empty()).await;
    assert_eq!(
        left,
        vec![json!({
            "order_id": sent.id,
            "direction": "offer",
            "cause": "refused",
            "order_refusal": "authority_not_known",
        })],
        "what the last pass left stands on the operator's read"
    );

    // One change of the accepting mob's roster, which the mob publishes.
    seated(&mobs.host, &mobs.vault, "auditor", BTreeMap::new()).await;
    let received = received_by_itself(&mobs, &mut publications).await;
    assert_eq!(received.len(), 1, "{received:?}");
    assert_eq!(
        asked.load(std::sync::atomic::Ordering::SeqCst),
        3,
        "the published change made the carrier ask the offer the third time"
    );
    not_carried_once(&mobs.host, ACROSS, <[Value]>::is_empty).await;
    the_carrier_asks_no_further(&mobs, &asked, 3, &mut publications, "once carried").await;
}

/// An offer told to ask again while an apply writes its record is tried
/// again when that write ends, whatever the apply answers. The accepting
/// mob is loaded again, so no apply stands for its teller in this load,
/// and the liaison's offer waits. An apply then newly names another member
/// of the accepting mob and stands inside its record's write: a pass made
/// meanwhile is told to ask again for the teller, as for every name of
/// that mob. The row then waits, with the apply still inside its write,
/// for the carrier's second ask of the offer and for the carrier to come
/// to rest: after an ask-again the carrier asks once more when the
/// rosters are free, that ask is told the same, and nothing the carrier
/// began asks again. Only then is the write let go. It ends with an
/// outcome that is not known, and so does the call's own second write:
/// the apply answers that error. With no other step the carrier makes a
/// pass, which the end of the apply alone can have asked for: the pass
/// has the exchange apply the lost write's declaration again, which marks
/// the teller's seat in this load, and the offer is carried. The offer
/// was asked three times.
#[tokio::test]
async fn an_offer_told_to_ask_again_while_an_apply_writes_is_tried_again_when_that_write_ends() {
    let mobs = TwoMobs::seated().await;
    let first = mobs.apply().await;
    every_member_has_made_a_turn(&mobs).await;
    let generation = first["pairs"][0]["generation"]
        .as_u64()
        .expect("the pair's generation");
    let exchange = mobs
        .host
        .work_order_host()
        .exchange()
        .await
        .expect("the exchange");
    // The accepting mob is loaded again: no apply stands for its teller.
    exchange.mob_loaded(mobs.vault.as_str());
    // No pass runs until the row says so.
    mobs.host.work_order_host().hold_the_carrier(true);
    let asked = counting_the_carriers_asks(&mobs, None);
    let mut publications = Publications::from_now(&mobs).await;
    let sent =
        the_liaison_offers_across_with_no_turn(&mobs, "count the vault", "liaison-offers").await;
    let id = json!(sent.id);

    // The same table at its next revision, with one more pair, which
    // names a member of the accepting mob that no pair named before.
    let second = format!(
        "{}\n[[work_order_exchange.pair]]\nid = \"desk-to-vault-audit\"\nofferer_mob = \"{}\"\n\
         offerer_members = [\"liaison\"]\nacceptor_mob = \"{}\"\nacceptor_member = \"auditor\"\n",
        pair_between(2, ACROSS, &mobs.desk, &["liaison"], &mobs.vault, "teller"),
        mobs.desk,
        mobs.vault
    );
    let reached = Arc::new(tokio::sync::Notify::new());
    let go_on = Arc::new(tokio::sync::Notify::new());
    exchange.end_the_next_write_with_no_known_outcome_in_tests(
        Arc::clone(&reached),
        Arc::clone(&go_on),
    );
    let (applied, ()) = tokio::join!(
        stdio(&mobs.host, APPLY, json!({ "declaration": second })),
        async {
            tokio::time::timeout(std::time::Duration::from_secs(30), reached.notified())
                .await
                .expect("the apply reaches its record's write");
            // A pass while the apply is inside its write.
            mobs.host.work_order_host().hold_the_carrier(false);
            mobs.host.work_order_host().carry().await;
            let during = mobs
                .host
                .work_order_host()
                .not_carried_json(ACROSS, generation);
            assert_eq!(during.len(), 1, "{during:?}");
            assert_eq!(during[0]["order_id"], id, "{during:?}");
            assert!(
                during[0]["cause"] == "refused"
                    && during[0].to_string().contains("authority_not_known"),
                "the fixture: the pass made while the apply writes is told to ask again: \
                 {during:?}"
            );
            // The carrier asks once more by itself when the rosters are
            // free, and is told the same. The write is let go only once
            // that ask was answered and the carrier is at rest: what asks
            // the offer again after that is asked for at the apply's end.
            the_carrier_asked(&mobs, &asked, 2, &mut publications).await;
            the_carrier_asks_no_further(
                &mobs,
                &asked,
                2,
                &mut publications,
                "while the apply writes",
            )
            .await;
            go_on.notify_one();
        }
    );
    assert_eq!(
        error(&applied)["data"]["kind"],
        "exchange_outcome_not_known",
        "the fixture: the apply's write ended with an outcome that is not known: {applied}"
    );

    // No step is made from here on. The pass the apply's end asked for
    // first has the exchange apply the lost write's declaration again
    // (the record's write answers now), which marks the teller's seat in
    // this load; then it tries the offer again, and the offer is carried.
    not_carried_once(&mobs.host, ACROSS, <[Value]>::is_empty).await;
    let received = mobs.received().await;
    assert_eq!(
        received.len(),
        1,
        "once the write ended, the offer was tried again and carried: {received:?}"
    );
    assert_eq!(
        asked.load(std::sync::atomic::Ordering::SeqCst),
        3,
        "the offer was asked a third time, at the end of the apply; {}",
        publications.since()
    );
}

/// A change the accepting mob publishes while the carrier's pass is under
/// way is not missed. The carrier follows what the row's two mobs publish
/// from before its first input. Here a member is seated in the accepting
/// mob while the carrier's offer stands still between Core's questions
/// (the mob publishes that), and the offer then meets a change of the
/// roster at its commit and is told to ask again. The seating lies before
/// the refusal, and no step is made after it: the carrier makes its next
/// pass, and the receiving half is there.
///
/// THIS ROW IS WEAK. After an ask-again the carrier is also woken once by
/// the rosters of the row's two mobs being free, and a mob publishes
/// again when a member it seated ends its first run, which may be after
/// the refusal. The row shows that the half arrives with no step after
/// the refusal, and not what woke the carrier.
#[tokio::test]
async fn a_change_published_while_the_carrier_tries_an_offer_is_not_missed() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    let (vault, _, _) = graph_of(&mobs.host, &mobs.vault).await;
    let armed = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let reached = Arc::new(tokio::sync::Notify::new());
    let go_on = Arc::new(tokio::sync::Notify::new());
    mobs.host
        .work_order_host()
        .wrap_the_carried_facts_in_tests(Some(Arc::new({
            let armed = Arc::clone(&armed);
            let paused = (Arc::clone(&reached), Arc::clone(&go_on));
            move |inner| {
                Arc::new(RosterChangeMeetsTheCarriersCommit {
                    inner,
                    mob: vault.clone(),
                    armed: Arc::clone(&armed),
                    paused: Some(paused.clone()),
                    changing: std::sync::Mutex::new(None),
                }) as Arc<dyn WorkOrderHostFacts>
            }
        })));

    let offered = mobs
        .at_the_desk(
            "liaison",
            "offer",
            "workgraph_order_offer",
            TwoMobs::offer_across("count the vault", "liaison-offers"),
        )
        .await;
    assert!(offered.contains("committed"), "the offer across: {offered}");

    // The carrier's offer stands still between Core's questions: a member
    // is seated in the accepting mob, and the offer goes on.
    tokio::time::timeout(std::time::Duration::from_secs(30), reached.notified())
        .await
        .expect("the carrier's offer reaches the seat of the member it offers to");
    seated(&mobs.host, &mobs.vault, "auditor", BTreeMap::new()).await;
    go_on.notify_one();

    // No step is made from here on: no order moves, no apply, no change of
    // a roster.
    let mut received = mobs.received().await;
    for _ in 0..600 {
        if !received.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        received = mobs.received().await;
    }
    assert!(
        !armed.load(std::sync::atomic::Ordering::SeqCst),
        "the fixture: the roster's change met the commit of the carrier's first offer"
    );
    assert_eq!(
        received.len(),
        1,
        "the receiving half is there with no step after the refusal; the carrier: {:?}",
        mobs.host.work_order_host().carrier_notes()
    );
}

/// Whether what a member's tool showed (`shown`) holds `value` as a
/// value: quoted, and not as the name of a member (no colon follows it).
/// What the model is shown of a tool result may hold a quote escaped, so
/// the escapes are taken out first.
fn shows_the_value(shown: &str, value: &str) -> bool {
    let plain = shown.replace('\\', "");
    let quoted = format!("\"{value}\"");
    plain
        .split(quoted.as_str())
        .skip(1)
        .any(|after| !after.trim_start().starts_with(':'))
}

/// Which of Core's answers about a sending half's offer (`carried`,
/// `not_yet`, `not_known`) what a member's tool showed holds as a value.
fn carried_as_shown(shown: &str) -> Vec<&'static str> {
    ["carried", "not_yet", "not_known"]
        .into_iter()
        .filter(|value| shows_the_value(shown, value))
        .collect()
}

/// What the liaison of the desk reads of whether its one order is carried, by
/// each of its reads: its own tools (the read of the order by its id, and
/// its list), which ask the answers the launch gives its members; the
/// member's page read on the answers a door is given; and the host door's
/// read of the order by its id, as the operator. The four are named, in
/// that order.
///
/// The list is called as a member calls it, with no argument: it answers
/// the short rows, and what a row says of the offer being carried is what
/// is read here.
async fn carried_as_the_liaison_reads(
    desks: &StoredDesks,
    host: &UnifiedRuntime,
    step: &str,
) -> Vec<(&'static str, Vec<String>)> {
    let own = orders_of(host, &desks.desk, "liaison").await;
    assert_eq!(own.len(), 1, "the liaison has one order: {own:?}");
    let by_tool = desks
        .calls(
            host,
            &desks.desk,
            "liaison",
            &format!("{step}-get"),
            "workgraph_order_get",
            json!({ "order_id": own[0].id }),
        )
        .await;
    let listed = desks
        .calls(
            host,
            &desks.desk,
            "liaison",
            &format!("{step}-list"),
            "workgraph_order_list",
            json!({}),
        )
        .await;
    let at_the_door = stdio(host, ORDER, json!({ "order_id": own[0].id })).await;
    let words = |shown: &str| {
        carried_as_shown(shown)
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    vec![
        ("the liaison's own tool, by id", words(&by_tool)),
        ("the liaison's own tool, its list", words(&listed)),
        (
            "the liaison's page on a door's answers",
            own[0]
                .carried
                .iter()
                .map(|carried| carried.as_str().to_string())
                .collect(),
        ),
        (
            "the host door, by id",
            result(&at_the_door)["carried"]
                .as_str()
                .map(str::to_string)
                .into_iter()
                .collect(),
        ),
    ]
}

/// Every read of [`carried_as_the_liaison_reads`] says `wanted`, and nothing
/// else.
fn assert_every_read_says(reads: &[(&'static str, Vec<String>)], wanted: &str, when: &str) {
    for (read, says) in reads {
        assert_eq!(
            says,
            &[wanted.to_string()],
            "{when}: {read} says {wanted} and nothing else"
        );
    }
}

/// The offering member reads on its own order whether the offer is
/// carried, as the host's carrier last saw it. The liaison offers across
/// while no pass of the carrier runs: no pass saw the order, and every
/// read says not known. The accepting mob is then unloaded and a pass
/// runs: the offer is not carried, and every read says not yet; neither
/// the pass nor a read loads a mob. The mob is loaded again and the
/// operator applies, which carries the offer; once a pass has read the
/// sending half with its receiving half, every read says carried.
///
/// The reads are the member's own tools, by id and by its list, which ask
/// the answers the launch gives its members; the member's page on the
/// answers a door is given; and the host door's read by id as the
/// operator ([`carried_as_the_liaison_reads`]). Each of the two kinds of
/// answers has to hand Core's question on: where one does not, its reads
/// say not known throughout, and the row is red at its second step.
///
/// The pass that offers a receiving half does not read it, so that pass
/// says nothing of the order. Core's notice of the moved order asks for
/// another pass by itself; the row asks for one here, so that its last
/// reads are made after a pass that read the half.
#[tokio::test]
async fn the_offering_member_reads_whether_its_offer_across_is_carried() {
    let desks = StoredDesks::new();
    let host = desks.launch().await;
    let desk = desks.desk.clone();
    let vault = second_mob(&host, definition("orders-vault")).await;
    seated(&host, &desk, "liaison", BTreeMap::new()).await;
    seated(&host, &vault, "teller", BTreeMap::new()).await;
    let declared = pair_between(1, ACROSS, &desk, &["liaison"], &vault, "teller");
    let applied = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    assert_eq!(
        offerer_row(result(&applied), "liaison")["standing"],
        "pinned",
        "{applied}"
    );

    // No pass of the carrier runs from here on, until the row says so.
    host.work_order_host().hold_the_carrier(true);
    let offered = desks
        .calls(
            &host,
            &desk,
            "liaison",
            "liaison-offers",
            "workgraph_order_offer",
            TwoMobs::offer_across("count the vault", "liaison-offers"),
        )
        .await;
    assert!(offered.contains("committed"), "the offer across: {offered}");

    // An order offered since the last pass: no pass saw it.
    let unseen = carried_as_the_liaison_reads(&desks, &host, "unseen").await;
    assert_every_read_says(&unseen, "not_known", "an order no pass saw");

    let id = the_order_in(&host, &desk, "liaison", meerkat::WorkOrderState::Offered)
        .await
        .id;
    assert!(
        !host
            .work_order_host()
            .passed_offers(ACROSS)
            .not_yet_carried(&id)
    );

    // The accepting mob is unloaded, and a pass runs: it reads the row's
    // orders from the store and leaves the offer not carried.
    put_to_sleep(&host, &vault).await;
    host.work_order_host().hold_the_carrier(false);
    host.work_order_host().carry().await;
    let asleep = carried_as_the_liaison_reads(&desks, &host, "asleep").await;
    assert_every_read_says(&asleep, "not_yet", "an offer to a mob that is not loaded");
    assert!(
        not_loaded(&host, &vault).await,
        "neither the pass nor a read loaded a mob"
    );

    let asleep = host.work_order_host().passed_offers(ACROSS);
    assert!(asleep.not_yet_carried(&id));
    assert!(!asleep.not_yet_carried(&meerkat::WorkOrderId::new("other").expect("another order")));

    // A request that names the mob loads it; the operator's apply in that
    // load carries the offer. One more pass reads the sending half with
    // its receiving half.
    graph_of(&host, &vault).await;
    let applied = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    assert_eq!(
        member_row(result(&applied), "teller")["standing"],
        "pinned",
        "{applied}"
    );
    the_order_in(&host, &vault, "teller", meerkat::WorkOrderState::Offered).await;
    host.work_order_host().carry().await;
    let carried = carried_as_the_liaison_reads(&desks, &host, "carried").await;
    assert_every_read_says(
        &carried,
        "carried",
        "an offer a pass read with its receiving half",
    );
    assert!(
        !host
            .work_order_host()
            .passed_offers(ACROSS)
            .not_yet_carried(&id)
    );
    assert!(
        asleep.not_yet_carried(&id),
        "an earlier page retains the observation it began with"
    );
    assert_eq!(
        host.work_order_host()
            .offer_as_last_passed(&WorkExchangeId::new(ACROSS).expect("pair"), &id),
        meerkat::WorkOrderCarried::Carried,
    );
    shut_down(&host, &[&vault]).await;
}

/// What an earlier run's carrier saw of an offer is not what this run
/// answers. In the first run the teller's offer across to the clerk of
/// the launch mob is carried, and once a pass has read the sending half
/// with its receiving half the teller reads carried, by its own tool and
/// on its page. The gateway is stopped and started again over what it
/// stored. The carrier is held before anything asks it for a pass, and
/// the operator applies the declaration in this run, so that the pair is
/// carried in it: the teller's own read of the same order says not known,
/// since no pass of this run saw the order. A pass of this run then reads
/// the order with its receiving half, and the teller reads carried again.
///
/// A table an earlier run declared carries no row until this run declares
/// it, so without the apply no pass of this run would keep anything of
/// the pair, held or not: with it, the hold is what keeps the answer from
/// being made.
#[tokio::test]
async fn the_offering_member_reads_no_answer_of_an_earlier_run_about_its_offer() {
    let desks = StoredDesks::new();
    let first = desks.launch().await;
    let desk = desks.desk.clone();
    let vault = second_mob(&first, definition("orders-vault")).await;
    seated(&first, &desk, "clerk", BTreeMap::new()).await;
    seated(&first, &vault, "teller", BTreeMap::new()).await;
    let declared = pair_between(1, BACK, &vault, &["teller"], &desk, "clerk");
    let applied = stdio(&first, APPLY, json!({ "declaration": declared })).await;
    assert_eq!(
        member_row(result(&applied), "clerk")["standing"],
        "pinned",
        "{applied}"
    );
    let offered = desks
        .calls(
            &first,
            &vault,
            "teller",
            "teller-offers",
            "workgraph_order_offer",
            json!({
                "kind": "assign",
                "acceptor": { "kind": "counterpart", "exchange": BACK, "party_ref": "clerk" },
                "subject": { "proposed": { "title": "count the desk" } },
                "input_key": "teller-offers",
            }),
        )
        .await;
    assert!(offered.contains("committed"), "the offer across: {offered}");
    the_order_in(&first, &desk, "clerk", meerkat::WorkOrderState::Offered).await;
    first.work_order_host().carry().await;
    // The row's premise: in the first run a pass saw the offer carried.
    let sent = orders_of(&first, &vault, "teller").await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(
        sent[0].carried,
        Some(meerkat::WorkOrderCarried::Carried),
        "the fixture: the first run's carrier saw the offer carried: {sent:?}"
    );
    let own_order = json!({ "order_id": sent[0].id });
    let before = desks
        .calls(
            &first,
            &vault,
            "teller",
            "teller-reads-before",
            "workgraph_order_get",
            own_order.clone(),
        )
        .await;
    assert_eq!(
        carried_as_shown(&before),
        ["carried"],
        "the fixture: the teller's own tool shows the offer carried: {before}"
    );
    shut_down_for_a_launch_over_the_same_state(&first).await;
    drop(first);

    let second = desks.launch().await;
    // No pass of this run: the carrier is held before anything asks for
    // one. This run declares the table; the apply's own pass does
    // nothing.
    second.work_order_host().hold_the_carrier(true);
    let applied = stdio(&second, APPLY, json!({ "declaration": declared })).await;
    assert_eq!(
        result(&applied)["declared_in_this_run"],
        true,
        "the fixture: this run declared the table: {applied}"
    );
    let after = desks
        .calls(
            &second,
            &vault,
            "teller",
            "teller-reads-after",
            "workgraph_order_get",
            own_order.clone(),
        )
        .await;
    assert_eq!(
        carried_as_shown(&after),
        ["not_known"],
        "before a pass of this run the teller reads not known of the order: {after}"
    );

    // A pass of this run reads the order with its receiving half.
    second.work_order_host().hold_the_carrier(false);
    second.work_order_host().carry().await;
    let again = desks
        .calls(
            &second,
            &vault,
            "teller",
            "teller-reads-again",
            "workgraph_order_get",
            own_order,
        )
        .await;
    assert_eq!(
        carried_as_shown(&again),
        ["carried"],
        "after a pass of this run the teller reads carried again: {again}"
    );
    shut_down(&second, &[&vault]).await;
}

/// The clerk's accept of `received` on `host`, under the key `key`.
async fn the_clerk_accepts(
    desks: &StoredDesks,
    host: &UnifiedRuntime,
    received: &meerkat::WorkOrderRead,
    step: &str,
) -> String {
    desks
        .calls(
            host,
            &desks.desk,
            "clerk",
            step,
            "workgraph_order_accept",
            json!({
                "order_id": received.id,
                "expected_version": received.version,
                "input_key": "clerk-accepts",
            }),
        )
        .await
}

/// The clerk's accept of `received` on `host` is told to ask again, and
/// nothing is written.
async fn the_clerks_accept_is_asked_again(
    desks: &StoredDesks,
    host: &UnifiedRuntime,
    received: &meerkat::WorkOrderRead,
    what: &str,
) {
    let asked_again = the_clerk_accepts(desks, host, received, "accept").await;
    assert!(
        asked_again.contains("authority_not_known") && asked_again.contains("is_error: true"),
        "{what}: {asked_again}"
    );
    let still = the_order_of(host, &desks.desk, "clerk", &received.id).await;
    assert_eq!(still.state, meerkat::WorkOrderState::Offered);
    assert_eq!(still.version, received.version, "nothing was written");
}

/// "Not known" where the offering mob's store is set aside. The teller's
/// mob is unloaded and its store, brought to rest, is damaged whole (one
/// file that is no database, and no log beside it); a request for the mob
/// fails, and the mob set keeps the store apart. The clerk's accept is
/// told to ask again and nothing is written. Asking again does not end
/// this by itself: the store reads again only once it is repaired.
///
/// The row bounds the read of the mob set's own records: a mob the set
/// hosts, in whatever state, is never read as one it does not host. The
/// answer was the same before that read existed, so the row shows nothing
/// new.
#[tokio::test]
async fn an_accept_while_the_offering_mobs_store_is_set_aside_is_told_to_ask_again() {
    let desks = StoredDesks::new();
    let (host, vault, _declared, received) = work_offered_back_to_the_desk(&desks).await;

    put_to_sleep(&host, &vault).await;
    let file = stored_file_of(&desks.stored, &vault);
    store_put_whole(&file, &a_store_that_cannot_be_read()).await;
    assert!(
        host.resolve_mob(Some(&vault)).await.is_err(),
        "the damaged store does not load"
    );
    let set_aside = set_of(&host)
        .mob_inventory()
        .await
        .expect("the mob set's inventory")
        .quarantined
        .iter()
        .any(|row| row.mob_id == vault);
    assert!(set_aside, "the mob set keeps the store apart");

    the_clerks_accept_is_asked_again(
        &desks,
        &host,
        &received,
        "the accept while the offering mob's store is set aside",
    )
    .await;
    shut_down(&host, &[]).await;
}

/// "Not known" where the mob set runs the offering mob and the host's
/// entry for it does not stand yet. The teller's mob is unloaded; a
/// request loads it, and the pass that makes its entry is held before it
/// puts the entry in. The clerk's accept is told to ask again and nothing
/// is written. Once the entry stands, the same accept, under the same
/// key, is admitted.
///
/// The row bounds the read of the mob set's own records, as the row
/// above does: the answer was the same before that read existed, so the
/// row shows nothing new.
#[tokio::test]
async fn an_accept_while_the_offering_mobs_entry_is_being_made_is_told_to_ask_again() {
    let desks = StoredDesks::new();
    let (host, vault, _declared, received) = work_offered_back_to_the_desk(&desks).await;

    put_to_sleep(&host, &vault).await;
    host.hold_the_follower_of_host_mobs_in_tests().await;
    host.stand_the_next_pass_of_host_mobs_still_in_tests();
    let lookup = host.resolve_mob(Some(&vault));
    tokio::pin!(lookup);
    let resolved_before_the_pass_stood_still = tokio::select! {
        biased;
        () = host.a_pass_of_host_mobs_stands_still_in_tests() => false,
        _ = &mut lookup => true,
    };
    assert!(
        !resolved_before_the_pass_stood_still,
        "the pass stands still before the entry is in"
    );

    the_clerks_accept_is_asked_again(
        &desks,
        &host,
        &received,
        "the accept while the offering mob's entry is being made",
    )
    .await;

    host.end_the_standstill_of_host_mobs_in_tests();
    assert!(lookup.await.is_ok(), "the request resolves the mob");
    let accepted = the_clerk_accepts(&desks, &host, &received, "accept-again").await;
    assert!(
        accepted.contains("committed"),
        "the same accept once the entry stands: {accepted}"
    );
    shut_down(&host, &[&vault]).await;
}

/// What `asked` answers, in words, asked with a bound of 20 s: a row
/// that prints what it read after a failure waits for none of its reads.
async fn told_within<T: std::fmt::Debug>(asked: impl std::future::Future<Output = T>) -> String {
    match tokio::time::timeout(std::time::Duration::from_secs(20), asked).await {
        Ok(answer) => format!("{answer:?}"),
        Err(_) => "not answered within 20 s".to_string(),
    }
}

/// What the clerk's accept of `received` stands on, as `host` reads it
/// now: for a row whose accept was answered otherwise than it requires.
/// The clerk is a member of the mob `desk`; the offering mob is `vault`,
/// not loaded, and `file` is the file its mob is stored in. Each read has
/// a bound of 20 s and none of them fails the row.
async fn what_the_accept_stands_on(
    host: &UnifiedRuntime,
    desk: &MobId,
    vault: &MobId,
    file: &std::path::Path,
    received: &meerkat::WorkOrderRead,
) -> String {
    let clerk = member_key(desk, "clerk");
    let facts = host.work_order_host_facts(host.mob_handle());
    let own = host.mob_handle().work_order_host_facts();
    let by_the_host = told_within(facts.member_seat(&clerk)).await;
    let by_the_mob = told_within(WorkOrderHostFacts::member_seat(&own, &clerk)).await;
    let loaded = host.work_order_host().loaded_graph(vault).is_some();
    let set = set_of(host);
    let listed =
        match tokio::time::timeout(std::time::Duration::from_secs(20), set.mob_inventory()).await {
            Err(_) => "not answered within 20 s".to_string(),
            Ok(Err(error)) => format!("not read: {error}"),
            Ok(Ok(inventory)) => format!(
                "managed: {}, held: {}, quarantined: {}, not loaded: {}",
                inventory.managed.iter().any(|(id, _)| id == vault),
                inventory.held.iter().any(|(id, _)| id == vault),
                inventory.quarantined.iter().any(|row| &row.mob_id == vault),
                inventory.dormant.contains(vault),
            ),
        };
    let teller = meerkat_mob::AgentIdentity::from("teller");
    let stored = match tokio::time::timeout(
        std::time::Duration::from_secs(20),
        set.unloaded_mob_member(vault),
    )
    .await
    {
        Err(_) => "not answered within 20 s".to_string(),
        Ok(Err(error)) => format!("not read: {error}"),
        Ok(Ok(None)) => "nothing may be read of the stored mob".to_string(),
        Ok(Ok(Some(stored))) => match stored.history {
            None => "the stored mob's history cannot be read".to_string(),
            Some(history) => format!(
                "the teller's seat in the stored mob: {:?}",
                history
                    .last_binding(&teller)
                    .filter(|binding| binding.is_live())
                    .map(|binding| {
                        meerkat::WorkMemberSeat::new(stored.incarnation, binding.generation().get())
                    })
            ),
        },
    };
    let beside = |suffix: &str| {
        let mut name = file.as_os_str().to_os_string();
        name.push(suffix);
        std::path::Path::new(&name).exists()
    };
    format!(
        "the seat the receiving half pins for the clerk: {:?}\n\
         the host's answer about the clerk's seat: {by_the_host}\n\
         the mob's own answer about the clerk's seat: {by_the_mob}\n\
         the host's part reads the offering mob as loaded: {loaded}\n\
         the mob set lists the offering mob as: {listed}\n\
         the mob set reads of the offering mob's store: {stored}\n\
         beside the stored file: a -wal file: {}, a -shm file: {}",
        received.acceptor.seat(),
        beside("-wal"),
        beside("-shm"),
    )
}

/// "Not known" where the offering mob's stored file holds another mob.
/// The teller's mob and a third mob of the host are unloaded, both
/// stores are brought to rest, and the third mob's store is put in the
/// place of the teller's, whole: its file, its log and the log's index,
/// with no file of the teller's store left beside them. Nothing of the
/// teller's mob can be read from a file that holds another mob, and the
/// mob set still hosts the teller's mob: the clerk's accept is told to
/// ask again, nothing is written and no mob is loaded.
///
/// Before the accept is made the row judges what it put there: the files
/// hold what the third mob's hold, the store names the third mob, the mob
/// set reads nothing of the teller's mob from it and still lists the
/// teller's mob as not loaded.
///
/// The row bounds the read of the mob set's own records, as the two rows
/// above do: the answer was the same before that read existed.
#[tokio::test]
async fn an_accept_while_the_offering_mobs_file_holds_another_mob_is_told_to_ask_again() {
    let desks = StoredDesks::new();
    let (host, vault, _declared, received) = work_offered_back_to_the_desk(&desks).await;
    let annex = second_mob(&host, definition("orders-annex")).await;

    put_to_sleep(&host, &vault).await;
    put_to_sleep(&host, &annex).await;
    let of_the_vault = stored_file_of(&desks.stored, &vault);
    let of_the_annex = stored_file_of(&desks.stored, &annex);
    let of_the_third_mob = store_taken_whole(&of_the_annex).await;
    store_put_whole(&of_the_vault, &of_the_third_mob).await;

    // What stands in the place of the teller's store is the third mob's
    // store, whole, and the third mob's store did not move meanwhile.
    assert!(
        store_as_it_stands(&of_the_vault) == of_the_third_mob
            && store_as_it_stands(&of_the_annex) == of_the_third_mob,
        "the third mob's store stands in the place of the teller's, whole"
    );
    let named = meerkat_mob::MobStorage::read_definition_snapshot(&of_the_vault)
        .await
        .expect("the store in the place of the teller's is read")
        .map(|snapshot| snapshot.definition().id.clone());
    assert_eq!(
        named.as_ref(),
        Some(&annex),
        "the store in the place of the teller's names the third mob"
    );
    let set = set_of(&host);
    let of_the_teller = answered_within(
        20,
        "the mob set's read of the store in the place of the teller's",
        set.unloaded_mob_member(&vault),
    )
    .await
    .expect("the mob set's read of the stored mob");
    assert!(
        of_the_teller.is_none(),
        "the mob set reads nothing of the teller's mob from a store that names another mob: \
         {of_the_teller:?}"
    );
    assert!(
        not_loaded(&host, &vault).await,
        "the mob set still hosts the teller's mob, not loaded"
    );

    // The accept is told to ask again, and nothing is written. Where it is
    // answered otherwise, the row says what the accept stood on.
    let asked_again = the_clerk_accepts(&desks, &host, &received, "accept").await;
    if !(asked_again.contains("authority_not_known") && asked_again.contains("is_error: true")) {
        let stood_on =
            what_the_accept_stands_on(&host, &desks.desk, &vault, &of_the_vault, &received).await;
        panic!(
            "the accept while the offering mob's file holds another mob: {asked_again}\n{stood_on}"
        );
    }
    let still = the_order_of(&host, &desks.desk, "clerk", &received.id).await;
    assert_eq!(still.state, meerkat::WorkOrderState::Offered);
    assert_eq!(still.version, received.version, "nothing was written");
    assert!(
        not_loaded(&host, &vault).await,
        "the question loaded no mob"
    );
    shut_down(&host, &[]).await;
}

/// [`handed_on_in`], for two members of the vault.
async fn handed_on_in_the_vault(
    mobs: &TwoMobs,
    from: &str,
    to: &str,
    item_id: &WorkItemId,
) -> meerkat::WorkOrderRead {
    handed_on_in(&mobs.host, &mobs.vault, from, to, item_id).await
}

/// The member `from` of the mob `mob` hands the item `item_id`, which it
/// holds, on to its colleague `to`, who takes it: the successor order, as
/// `to` reads it accepted. Both act through their own service, from the
/// seats they hold.
async fn handed_on_in(
    host: &UnifiedRuntime,
    mob: &MobId,
    from: &str,
    to: &str,
    item_id: &WorkItemId,
) -> meerkat::WorkOrderRead {
    let (_, service, facts) = graph_of(host, mob).await;
    let giver = member_key(mob, from);
    let taker = member_key(mob, to);
    let giver_seat = facts
        .member_seat(&giver)
        .await
        .seat()
        .expect("the giver's seat");
    let taker_seat = facts
        .member_seat(&taker)
        .await
        .seat()
        .expect("the taker's seat");
    let as_member = |key: &WorkOwnerKey, seat: WorkMemberSeat| {
        service
            .clone()
            .bound_to(WorkActor::mob_member(key.clone(), seat).expect("the member's actor"))
            .with_order_host_facts(Arc::clone(&facts))
    };
    let item = service
        .get(None, None, item_id.clone())
        .await
        .expect("the item that is handed on");
    let offered = as_member(&giver, giver_seat)
        .offer_order(
            OfferWorkOrderRequest::transfer(
                WorkOrderDesignation::local(taker.clone()),
                item_id.clone(),
                item.revision,
            ),
            meerkat::WorkAdmissionKey::new(format!("{from}-hands-on")).expect("a key"),
        )
        .await;
    assert!(
        matches!(offered, Ok(meerkat::WorkOrderOutcome::Committed { .. })),
        "the hand-on by {from}: {offered:?}"
    );
    let mut pending = meerkat::WorkOrderFilter::default();
    pending.mine = Some(meerkat::WorkOrderRole::Acceptor);
    pending.states = [meerkat::WorkOrderState::Offered].into_iter().collect();
    let (for_the_taker, _) = as_member(&taker, taker_seat)
        .orders_page(pending)
        .await
        .expect("the taker's pending orders");
    assert_eq!(for_the_taker.len(), 1, "{to} finds the hand-on pending");
    let successor = &for_the_taker[0];
    let taken = as_member(&taker, taker_seat)
        .order_input(
            meerkat::WorkOrderInputRequest::new(
                successor.id.clone(),
                successor.version,
                meerkat::WorkOrderInput::accept(),
            ),
            meerkat::WorkAdmissionKey::new(format!("{to}-takes")).expect("a key"),
        )
        .await;
    assert!(
        matches!(taken, Ok(meerkat::WorkOrderOutcome::Committed { .. })),
        "the taking by {to}: {taken:?}"
    );
    the_order_of(host, mob, to, &successor.id).await
}

/// The member `member` of the vault adds one piece of evidence to the item
/// `item_id` and closes the order `order` it holds the item under as
/// completed, both through its own tools.
async fn closed_with_evidence_in_the_vault(
    mobs: &TwoMobs,
    member: &str,
    item_id: &WorkItemId,
    order: &meerkat::WorkOrderRead,
) {
    let item = stdio(
        &mobs.host,
        "meta/workgraph/get",
        naming(json!({ "id": item_id }), Some(&mobs.vault)),
    )
    .await;
    let item = result(&item);
    let evidenced = the_member_of_calls(
        &mobs.host,
        &mobs.vault,
        &mobs.model,
        member,
        "evidence",
        "workgraph_add_evidence",
        json!({
            "id": item_id,
            "expected_revision": item["item"]["revision"],
            "evidence": {
                "kind": "finding",
                "id": "count-1",
                "summary": "the vault holds what the ledger says",
            },
        }),
    )
    .await;
    assert!(
        evidenced.contains("count-1") && evidenced.contains("is_error: false"),
        "the evidence by {member}: {evidenced}"
    );
    let closed = the_member_of_calls(
        &mobs.host,
        &mobs.vault,
        &mobs.model,
        member,
        "close",
        "workgraph_order_close",
        json!({
            "order_id": order.id,
            "expected_version": order.version,
            "outcome": "completed",
            "evidence_ids": ["count-1"],
            "input_key": format!("{member}-closes"),
        }),
    )
    .await;
    assert!(
        closed.contains("committed"),
        "the closure by {member}: {closed}"
    );
}

/// The item the clerk of the launch mob holds under the half `received`
/// it accepted.
async fn item_the_clerk_holds(
    host: &UnifiedRuntime,
    desks: &StoredDesks,
    received: &meerkat::WorkOrderRead,
) -> WorkItemId {
    let held = the_order_of(host, &desks.desk, "clerk", &received.id).await;
    let meerkat::WorkOrderSubject::Item { item_id, .. } = &held.subject else {
        panic!("the accepted receiving half names the item it created: {held:?}");
    };
    item_id.clone()
}

/// What the host's read of its exchange says is not carried under
/// [`BACK`], after one pass of the carrier made here: `None` where the
/// pair holds no `not_carried`. One pass runs at a time, so this pass
/// reads the orders as they stand when it is asked for, and every later
/// pass reads the same until an order moves.
async fn not_carried_after_a_pass(host: &UnifiedRuntime) -> Option<Value> {
    host.work_order_host().carry().await;
    let read = stdio(host, GET, json!({})).await;
    not_carried_in(result(&read), BACK)
}

/// The end of work that was handed on is shown not carried while the
/// offering mob is not loaded. The second mob's teller offers work to the
/// launch mob's clerk, who accepts; the accept comes back, and the
/// teller's mob is then unloaded as idle. The clerk hands the item on to a
/// colleague of its own mob: the work is held, nothing waits, and the
/// operator's read says nothing under the pair. The colleague closes the
/// order it holds the work under as completed. That end cannot be brought
/// back while the offering mob is not loaded, and the pass loads no mob:
/// the operator's read names the teller's order under the pair as a
/// decision not carried, because the offering mob is not loaded. Once the
/// mob is loaded and the operator applies, the closure comes back and
/// nothing is left to show.
#[tokio::test]
async fn the_end_of_handed_on_work_is_shown_not_carried_while_the_offering_mob_is_not_loaded() {
    let desks = StoredDesks::new();
    let (host, vault, declared, received) = work_offered_back_to_the_desk(&desks).await;
    seated(&host, &desks.desk, "auditor", BTreeMap::new()).await;
    let accepted = the_clerk_accepts(&desks, &host, &received, "accept").await;
    assert!(accepted.contains("committed"), "the accept: {accepted}");
    let sent = the_order_in(&host, &vault, "teller", meerkat::WorkOrderState::Accepted).await;
    let item_id = item_the_clerk_holds(&host, &desks, &received).await;

    put_to_sleep(&host, &vault).await;
    let successor = handed_on_in(&host, &desks.desk, "clerk", "auditor", &item_id).await;
    assert_eq!(
        not_carried_after_a_pass(&host).await,
        None,
        "the work is held under the colleague's order: nothing waits"
    );

    // The colleague adds evidence to the item and closes the order it
    // holds the work under, both through its own tools.
    let item = stdio(
        &host,
        "meta/workgraph/get",
        naming(json!({ "id": item_id }), None),
    )
    .await;
    let evidenced = desks
        .calls(
            &host,
            &desks.desk,
            "auditor",
            "evidence",
            "workgraph_add_evidence",
            json!({
                "id": item_id,
                "expected_revision": result(&item)["item"]["revision"],
                "evidence": {
                    "kind": "report",
                    "id": "count-1",
                    "summary": "the desk holds what the ledger says",
                },
            }),
        )
        .await;
    assert!(
        evidenced.contains("count-1") && evidenced.contains("is_error: false"),
        "the evidence by the auditor: {evidenced}"
    );
    let closed = desks
        .calls(
            &host,
            &desks.desk,
            "auditor",
            "close",
            "workgraph_order_close",
            json!({
                "order_id": successor.id,
                "expected_version": successor.version,
                "outcome": "completed",
                "evidence_ids": ["count-1"],
                "input_key": "auditor-closes",
            }),
        )
        .await;
    assert!(
        closed.contains("committed"),
        "the closure by the auditor: {closed}"
    );

    assert_eq!(
        not_carried_after_a_pass(&host).await,
        Some(json!([{
            "order_id": sent.id,
            "direction": "decision",
            "cause": "offering_mob_not_loaded",
        }])),
        "the end of the work that was handed on waits for the offering mob"
    );
    assert!(not_loaded(&host, &vault).await, "the pass loaded no mob");

    // A request that names the mob loads it; the operator applies in that
    // load, and the closure comes back to the teller's half.
    graph_of(&host, &vault).await;
    let applied = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    assert_eq!(
        offerer_row(result(&applied), "teller")["standing"],
        "pinned",
        "{applied}"
    );
    let ended = the_order_in(&host, &vault, "teller", meerkat::WorkOrderState::Closed).await;
    assert_eq!(ended.id, sent.id);
    assert_eq!(
        ended.closure.as_ref().map(|closure| closure.outcome),
        Some(meerkat::WorkOrderCloseOutcome::Completed),
        "{ended:?}"
    );
    not_carried_once(&host, BACK, <[Value]>::is_empty).await;
    shut_down(&host, &[&vault]).await;
}

/// The accept of work that was handed on since is shown not carried while
/// the offering mob is not loaded. The second mob's teller offers work to
/// the launch mob's clerk, and the teller's mob is unloaded as idle. The
/// clerk accepts: the accept cannot be brought back, and the operator's
/// read names the teller's order under the pair as a decision not carried,
/// because the offering mob is not loaded. The clerk then hands the item
/// on to a colleague of its own mob. The teller's half still reads
/// offered, and the accept waits as before: the operator's read says the
/// same. Once the mob is loaded and the operator applies, the accept comes
/// back, the work is held, and nothing is left to show.
#[tokio::test]
async fn the_accept_of_work_handed_on_since_is_shown_not_carried_for_a_mob_that_is_not_loaded() {
    let desks = StoredDesks::new();
    let (host, vault, declared, received) = work_offered_back_to_the_desk(&desks).await;
    seated(&host, &desks.desk, "auditor", BTreeMap::new()).await;
    let sent = orders_of(&host, &vault, "teller").await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    let waits = json!([{
        "order_id": sent[0].id,
        "direction": "decision",
        "cause": "offering_mob_not_loaded",
    }]);

    put_to_sleep(&host, &vault).await;
    let accepted = the_clerk_accepts(&desks, &host, &received, "accept").await;
    assert!(accepted.contains("committed"), "the accept: {accepted}");
    assert_eq!(
        not_carried_after_a_pass(&host).await,
        Some(waits.clone()),
        "the accept waits for the offering mob"
    );

    let item_id = item_the_clerk_holds(&host, &desks, &received).await;
    handed_on_in(&host, &desks.desk, "clerk", "auditor", &item_id).await;
    assert_eq!(
        not_carried_after_a_pass(&host).await,
        Some(waits),
        "the accept waits still, once the work was handed on"
    );
    assert!(not_loaded(&host, &vault).await, "the pass loaded no mob");

    // A request that names the mob loads it; the operator applies in that
    // load, and the accept comes back to the teller's half.
    graph_of(&host, &vault).await;
    let applied = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    assert_eq!(
        offerer_row(result(&applied), "teller")["standing"],
        "pinned",
        "{applied}"
    );
    the_order_in(&host, &vault, "teller", meerkat::WorkOrderState::Accepted).await;
    not_carried_once(&host, BACK, <[Value]>::is_empty).await;
    shut_down(&host, &[&vault]).await;
}

/// The liaison's offer across, accepted by the teller: the sending half, the
/// receiving half as the teller holds it, and the item it created.
async fn accepted_across(
    mobs: &TwoMobs,
) -> (meerkat::WorkOrderRead, meerkat::WorkOrderRead, WorkItemId) {
    let (sent, received) = mobs
        .offered_and_carried("count the vault", "liaison-offers")
        .await;
    let accepted = mobs
        .at_the_vault(
            "accept",
            "workgraph_order_accept",
            json!({
                "order_id": received.id,
                "expected_version": received.version,
                "input_key": "teller-accepts",
            }),
        )
        .await;
    assert!(accepted.contains("committed"), "the accept: {accepted}");
    let held = the_order_of(&mobs.host, &mobs.vault, "teller", &received.id).await;
    let meerkat::WorkOrderSubject::Item { item_id, .. } = &held.subject else {
        panic!("the accepted receiving half names the item it created: {held:?}");
    };
    let item_id = item_id.clone();
    // The accept came back to the sending half.
    the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Accepted,
    )
    .await;
    (sent, held, item_id)
}

/// A delayed carrier must send the reference that was current at close.
/// The same id named a withdrawn draft before close and a different report
/// by the time delivery resumed.
#[tokio::test]
async fn resumed_closure_carries_the_reinstated_evidence_at_close() {
    use meerkat::{AddEvidenceRequest, WorkEvidenceRef, WorkOrderEvidenceRef, WorkOrderInputKind};
    use sha2::{Digest, Sha256};

    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    let (sent, held, item_id) = accepted_across(&mobs).await;
    let carrier = mobs.host.work_order_host();
    carrier.hold_the_carrier(true);
    carrier.carry().await;
    let (_, service, _) = graph_of(&mobs.host, &mobs.vault).await;
    let append = |evidence| {
        let service = service.clone();
        let id = item_id.clone();
        async move {
            let item = service.get(None, None, id.clone()).await.expect("subject");
            service
                .add_evidence(AddEvidenceRequest {
                    id,
                    realm_id: None,
                    namespace: None,
                    expected_revision: item.revision,
                    evidence,
                })
                .await
                .expect("append evidence")
        }
    };
    append(WorkEvidenceRef::new("draft", "count-1")).await;
    append(WorkEvidenceRef::new("correction", "withdraw-draft").with_withdraws(["count-1"])).await;
    closed_with_evidence_in_the_vault(&mobs, "teller", &item_id, &held).await;
    let closed = service
        .get(None, None, item_id.clone())
        .await
        .expect("closed item");
    let finding = closed.evidence_refs.last().expect("reinstated evidence");
    assert_eq!(finding.kind, "finding");
    let bytes = serde_json::to_vec(finding).expect("encode the evidence at close");
    let expected = WorkOrderEvidenceRef::counterpart_digest(
        "finding",
        format!("sha256:{:x}", Sha256::digest(&bytes)),
    );

    append(WorkEvidenceRef::new("correction", "withdraw-finding").with_withdraws(["count-1"]))
        .await;
    append(WorkEvidenceRef::new("later-report", "count-1")).await;
    assert_eq!(
        mobs.sent().await[0].state,
        meerkat::WorkOrderState::Accepted
    );
    carrier.hold_the_carrier(false);
    for _ in 0..3 {
        carrier.carry().await;
    }
    let orders = mobs.sent().await;
    let [back] = orders.as_slice() else {
        panic!("expected one order: {orders:?}")
    };
    assert_eq!(back.id, sent.id);
    assert_eq!(
        back.decisions
            .iter()
            .filter(|decision| decision.input == WorkOrderInputKind::Close)
            .count(),
        1,
        "{back:?}"
    );
    assert_eq!(
        back.closure.as_ref().expect("mirrored closure").evidence,
        [expected]
    );
}

/// The note a holder states on its completed closure reaches the offerer.
/// The teller accepts work the other mob's member offered, adds evidence
/// to the item and closes the order completed, with a reason that states a
/// note. The closure comes back to the sending half: it reads closed,
/// completed, and its last step states the holder's reason, whole, as the
/// receiving half states it; the offering member's own tool shows the
/// note. The evidence comes back as a digest, as for every closure: the
/// note is what the holder said to the other side, and the evidence stays
/// where it is.
#[tokio::test]
async fn the_note_of_a_completed_closure_reaches_the_offerer() {
    const NOTE: &str = "counted twice; the second count is the one that stands";
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    let (sent, held, item_id) = accepted_across(&mobs).await;
    let item = stdio(
        &mobs.host,
        "meta/workgraph/get",
        naming(json!({ "id": item_id }), Some(&mobs.vault)),
    )
    .await;
    let item = result(&item);
    let evidenced = mobs
        .at_the_vault(
            "evidence",
            "workgraph_add_evidence",
            json!({
                "id": item_id,
                "expected_revision": item["item"]["revision"],
                "evidence": {
                    "kind": "report",
                    "id": "count-1",
                    "summary": "the vault holds what the ledger says",
                },
            }),
        )
        .await;
    assert!(
        evidenced.contains("count-1") && evidenced.contains("is_error: false"),
        "the evidence: {evidenced}"
    );
    let closed = mobs
        .at_the_vault(
            "close",
            "workgraph_order_close",
            json!({
                "order_id": held.id,
                "expected_version": held.version,
                "outcome": "completed",
                "evidence_ids": ["count-1"],
                "reason": { "note": NOTE },
                "input_key": "teller-closes",
            }),
        )
        .await;
    assert!(closed.contains("committed"), "the closure: {closed}");
    // The row's premise: the reason stands on the receiving half, where
    // the teller reads it.
    let stated = the_order_of(&mobs.host, &mobs.vault, "teller", &held.id).await;
    let reason = last_reason_of(&stated);
    assert_eq!(
        reason.as_ref().and_then(|reason| reason.note.as_deref()),
        Some(NOTE),
        "the fixture: the note is on the receiving half: {stated:?}"
    );

    let back = the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Closed,
    )
    .await;
    assert_eq!(back.id, sent.id);
    let closure = back.closure.as_ref().expect("the closure");
    assert_eq!(closure.outcome, meerkat::WorkOrderCloseOutcome::Completed);
    assert!(
        matches!(
            closure.evidence.as_slice(),
            [meerkat::WorkOrderEvidenceRef::CounterpartDigest { .. }]
        ),
        "the evidence comes back as a digest: {closure:?}"
    );
    assert_eq!(
        last_reason_of(&back),
        reason,
        "the sending half states the holder's reason, whole: {back:?}"
    );
    let read = mobs
        .at_the_desk(
            "liaison",
            "offerer-reads",
            "workgraph_order_get",
            json!({ "order_id": sent.id }),
        )
        .await;
    assert!(
        read.contains(NOTE),
        "the offering member's own read of its order: {read}"
    );
}

/// The member `member` of the vault adds one piece of evidence to the item
/// `item_id` and closes the order `order` it holds the item under as
/// completed, with the result text `result_text`: both through its own
/// tools.
async fn closed_with_a_result_in_the_vault(
    mobs: &TwoMobs,
    member: &str,
    item_id: &WorkItemId,
    order: &meerkat::WorkOrderRead,
    result_text: &str,
) {
    let item = stdio(
        &mobs.host,
        "meta/workgraph/get",
        naming(json!({ "id": item_id }), Some(&mobs.vault)),
    )
    .await;
    let item = result(&item);
    let evidenced = the_member_of_calls(
        &mobs.host,
        &mobs.vault,
        &mobs.model,
        member,
        "evidence",
        "workgraph_add_evidence",
        json!({
            "id": item_id,
            "expected_revision": item["item"]["revision"],
            "evidence": {
                "kind": "report",
                "id": "count-1",
                "summary": "the vault holds what the ledger says",
            },
        }),
    )
    .await;
    assert!(
        evidenced.contains("count-1") && evidenced.contains("is_error: false"),
        "the evidence by {member}: {evidenced}"
    );
    let closed = the_member_of_calls(
        &mobs.host,
        &mobs.vault,
        &mobs.model,
        member,
        "close",
        "workgraph_order_close",
        json!({
            "order_id": order.id,
            "expected_version": order.version,
            "outcome": "completed",
            "evidence_ids": ["count-1"],
            "result": result_text,
            "input_key": format!("{member}-closes"),
        }),
    )
    .await;
    assert!(
        closed.contains("committed"),
        "the closure by {member}: {closed}"
    );
}

/// The result a holder states on its completed closure reaches the
/// offerer. The teller accepts work the other mob's member offered, adds
/// evidence to the item and closes the order completed, with a result
/// text. The closure comes back to the sending half: it reads closed,
/// completed, with the holder's result text, whole; the offering member's
/// own tool shows it. The evidence comes back as a digest, as for every
/// closure: the result is what the holder says to the other side, and the
/// evidence stays where it is.
#[tokio::test]
async fn the_result_of_a_completed_closure_reaches_the_offerer() {
    const RESULT: &str = "counted twice; both counts agree with the ledger";
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    let (sent, held, item_id) = accepted_across(&mobs).await;
    closed_with_a_result_in_the_vault(&mobs, "teller", &item_id, &held, RESULT).await;
    // The row's premise: the result stands on the receiving half's
    // closure, where the teller reads it.
    let stated = the_order_of(&mobs.host, &mobs.vault, "teller", &held.id).await;
    assert_eq!(
        stated
            .closure
            .as_ref()
            .and_then(|closure| closure.result.as_deref()),
        Some(RESULT),
        "the fixture: the result is on the receiving half's closure: {stated:?}"
    );

    let back = the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Closed,
    )
    .await;
    assert_eq!(back.id, sent.id);
    let closure = back.closure.as_ref().expect("the closure");
    assert_eq!(closure.outcome, meerkat::WorkOrderCloseOutcome::Completed);
    assert!(
        matches!(
            closure.evidence.as_slice(),
            [meerkat::WorkOrderEvidenceRef::CounterpartDigest { .. }]
        ),
        "the evidence comes back as a digest: {closure:?}"
    );
    assert_eq!(
        closure.result.as_deref(),
        Some(RESULT),
        "the sending half's closure states the holder's result, whole: {back:?}"
    );
    let read = mobs
        .at_the_desk(
            "liaison",
            "offerer-reads",
            "workgraph_order_get",
            json!({ "order_id": sent.id }),
        )
        .await;
    assert!(
        read.contains(RESULT),
        "the offering member's own read of its order: {read}"
    );
}

/// The result of work that was handed on does not reach the offerer. The
/// teller accepts the work and hands the item on to a colleague of its own
/// mob, who closes the order it holds the item under as completed, with a
/// result text. That order is between two members of the accepting mob:
/// what its holder states on it is said to a colleague, and is not the
/// other side's to read. The sending half is closed completed for the
/// offerer, with the evidence as a digest and no result, and the offering
/// member's own tool shows nothing of the text.
#[tokio::test]
async fn the_result_of_work_that_was_handed_on_does_not_reach_the_offerer() {
    const RESULT: &str = "the second count, made for the teller";
    let mobs = TwoMobs::seated().await;
    seated(&mobs.host, &mobs.vault, "auditor", BTreeMap::new()).await;
    mobs.apply().await;
    let (sent, _, item_id) = accepted_across(&mobs).await;
    let successor = handed_on_in_the_vault(&mobs, "teller", "auditor", &item_id).await;
    closed_with_a_result_in_the_vault(&mobs, "auditor", &item_id, &successor, RESULT).await;
    // The row's premise: the result stands on the order the auditor held
    // the work under.
    let stated = the_order_of(&mobs.host, &mobs.vault, "auditor", &successor.id).await;
    assert_eq!(
        stated
            .closure
            .as_ref()
            .and_then(|closure| closure.result.as_deref()),
        Some(RESULT),
        "the fixture: the result is on the successor's closure: {stated:?}"
    );

    let back = the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Closed,
    )
    .await;
    assert_eq!(back.id, sent.id);
    let closure = back.closure.as_ref().expect("the closure");
    assert_eq!(closure.outcome, meerkat::WorkOrderCloseOutcome::Completed);
    assert_eq!(
        closure.result, None,
        "no result comes back from work that was handed on: {back:?}"
    );
    let read = mobs
        .at_the_desk(
            "liaison",
            "offerer-reads",
            "workgraph_order_get",
            json!({ "order_id": sent.id }),
        )
        .await;
    assert!(
        !read.contains(RESULT),
        "the offering member's own read of its order: {read}"
    );
}

/// Work that was handed on is its taker's alone, and the member that
/// handed it on reads how it ended. The teller accepts the work, which
/// makes the item the teller's, and hands the item on to a colleague of
/// its own mob, who takes it. The first read of the item at the host's
/// door after that names the colleague as its owner and as the holder of
/// its claim, and the teller's key stands nowhere in the item. The
/// colleague then closes the order it holds the item under as completed,
/// with a result text. That order is between the two members: the teller,
/// who offered it, reads it closed, completed, with the result text,
/// whole, from its own seat, and its own tool shows the result text.
#[tokio::test]
async fn work_handed_on_is_its_takers_alone_and_the_member_that_handed_it_on_reads_its_result() {
    const RESULT: &str = "the second count, made for the teller";
    // The item of the vault as the host's door reads it.
    async fn the_item(mobs: &TwoMobs, item_id: &WorkItemId) -> Value {
        let read = stdio(
            &mobs.host,
            "meta/workgraph/get",
            naming(json!({ "id": item_id }), Some(&mobs.vault)),
        )
        .await;
        result(&read)["item"].clone()
    }
    // A member's key as an item states it.
    fn as_stated(key: &WorkOwnerKey) -> Value {
        serde_json::to_value(key).expect("an owner key is JSON")
    }
    let mobs = TwoMobs::seated().await;
    seated(&mobs.host, &mobs.vault, "auditor", BTreeMap::new()).await;
    mobs.apply().await;
    let (_, _, item_id) = accepted_across(&mobs).await;
    let teller = as_stated(&member_key(&mobs.vault, "teller"));
    let auditor = as_stated(&member_key(&mobs.vault, "auditor"));
    // The row's premise: the work is held by the member that accepted it.
    let held = the_item(&mobs, &item_id).await;
    assert_eq!(
        (&held["owner"]["key"], &held["claim"]["owner"]["key"]),
        (&teller, &teller),
        "the fixture: the accepted work is the teller's: {held}"
    );

    let successor = handed_on_in_the_vault(&mobs, "teller", "auditor", &item_id).await;
    // The first read of the item at the host's door after the hand-on was
    // taken.
    let taken = the_item(&mobs, &item_id).await;
    let mut wrong = Vec::new();
    if taken["owner"]["key"] != auditor || taken["claim"]["owner"]["key"] != auditor {
        wrong.push(format!(
            "the item's owner and the holder of its claim are not the taker alone: {taken}"
        ));
    }
    let givers = teller["id"].as_str().expect("the id of the teller's key");
    if taken.to_string().contains(givers) {
        wrong.push(format!(
            "the item still names the member that handed it on: {taken}"
        ));
    }
    assert!(
        wrong.is_empty(),
        "the item, at the first read of it at the host's door after the hand-on was taken:\n{}",
        wrong.join("\n")
    );

    closed_with_a_result_in_the_vault(&mobs, "auditor", &item_id, &successor, RESULT).await;
    let ended = the_order_of(&mobs.host, &mobs.vault, "teller", &successor.id).await;
    let stated = ended
        .closure
        .as_ref()
        .map(|closure| (closure.outcome, closure.result.as_deref()));
    if ended.state != meerkat::WorkOrderState::Closed
        || stated != Some((meerkat::WorkOrderCloseOutcome::Completed, Some(RESULT)))
    {
        wrong.push(format!(
            "from its own seat it does not read the order closed, completed, with the result \
             text: {ended:?}"
        ));
    }
    let read = mobs
        .at_the_vault(
            "giver-reads",
            "workgraph_order_get",
            json!({ "order_id": successor.id }),
        )
        .await;
    if !read.contains(RESULT) {
        wrong.push(format!(
            "its own tool does not show the result text: {read}"
        ));
    }
    assert!(
        wrong.is_empty(),
        "the order the work was closed under, as the member that handed it on reads it:\n{}",
        wrong.join("\n")
    );
}

/// The offerer's half `sent` after one pass of the carrier, asked for
/// here so that what is read is read after a pass, not before one.
async fn the_sent_half_after_a_pass(
    mobs: &TwoMobs,
    sent: &meerkat::WorkOrderRead,
) -> meerkat::WorkOrderRead {
    mobs.host.work_order_host().carry().await;
    the_order_of(&mobs.host, &mobs.desk, "liaison", &sent.id).await
}

/// Work the accepting member hands on to a colleague of its own mob stays
/// accepted for the offerer while it is held, and is closed for the
/// offerer when the colleague closes it: the offerer reads the outcome and
/// a digest of the evidence, as it would of the member it offered to. The
/// receiving half reads handed over and names its successor, which is an
/// order between two members of the accepting mob; nothing else of it
/// crosses.
#[tokio::test]
async fn work_handed_on_in_the_accepting_mob_is_closed_for_the_offerer_by_its_last_holder() {
    let mobs = TwoMobs::seated().await;
    seated(&mobs.host, &mobs.vault, "auditor", BTreeMap::new()).await;
    mobs.apply().await;
    let (sent, received, item_id) = accepted_across(&mobs).await;

    let successor = handed_on_in_the_vault(&mobs, "teller", "auditor", &item_id).await;
    let half = the_order_of(&mobs.host, &mobs.vault, "teller", &received.id).await;
    assert_eq!(half.state, meerkat::WorkOrderState::Closed);
    let handed_over = half.closure.as_ref().expect("the half's closure");
    assert_eq!(
        handed_over.outcome,
        meerkat::WorkOrderCloseOutcome::HandedOver
    );
    assert_eq!(handed_over.successor.as_ref(), Some(&successor.id));
    assert_eq!(
        the_sent_half_after_a_pass(&mobs, &sent).await.state,
        meerkat::WorkOrderState::Accepted,
        "the work is held: the offerer's half stays accepted"
    );

    // The colleague's close is a step between two members of the accepting
    // mob. Core tells the host of it, and the pass it starts brings the
    // end to the offerer: nothing here asks for a pass.
    closed_with_evidence_in_the_vault(&mobs, "auditor", &item_id, &successor).await;
    let ended = the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Closed,
    )
    .await;
    let closure = ended.closure.as_ref().expect("the closure");
    assert_eq!(closure.outcome, meerkat::WorkOrderCloseOutcome::Completed);
    assert!(
        matches!(
            closure.evidence.as_slice(),
            [meerkat::WorkOrderEvidenceRef::CounterpartDigest { evidence_kind, digest, .. }]
                if evidence_kind == "finding" && digest.starts_with("sha256:")
        ),
        "{closure:?}"
    );
    // A pass that is repeated writes nothing twice.
    let again = the_sent_half_after_a_pass(&mobs, &sent).await;
    assert_eq!(again.version, ended.version);
}

/// Work handed on twice is closed for the offerer by the member that holds
/// it last: the carrier follows every successor to the order the work is
/// held under.
#[tokio::test]
async fn work_handed_on_twice_is_closed_for_the_offerer_by_its_last_holder() {
    let mobs = TwoMobs::seated().await;
    seated(&mobs.host, &mobs.vault, "auditor", BTreeMap::new()).await;
    seated(&mobs.host, &mobs.vault, "keeper", BTreeMap::new()).await;
    mobs.apply().await;
    let (sent, _, item_id) = accepted_across(&mobs).await;

    handed_on_in_the_vault(&mobs, "teller", "auditor", &item_id).await;
    let last = handed_on_in_the_vault(&mobs, "auditor", "keeper", &item_id).await;
    assert_eq!(
        the_sent_half_after_a_pass(&mobs, &sent).await.state,
        meerkat::WorkOrderState::Accepted,
        "the work is held: the offerer's half stays accepted"
    );

    closed_with_evidence_in_the_vault(&mobs, "keeper", &item_id, &last).await;
    let ended = the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Closed,
    )
    .await;
    assert_eq!(ended.id, sent.id);
    assert_eq!(
        ended.closure.as_ref().map(|closure| closure.outcome),
        Some(meerkat::WorkOrderCloseOutcome::Completed)
    );
}

/// One run of the scene of the row below, on a host of its own: work
/// offered across is accepted by the teller and handed on to the auditor,
/// a colleague of its own mob, who closes the order it holds the work
/// under as cancelled and states `note` on that closure, through its own
/// tool. Answers the offering member's read of its half once the end came
/// back, in JSON, and that order as the member's own tool shows it. The
/// fixture names its offering mob anew in every run, and that name stands
/// in the member's key and in the order's realm: in the read answered here
/// it is written as one fixed word, so that two runs can be compared. The
/// host is shut down before the next run.
async fn handed_on_and_closed_with_the_note(note: &str) -> (Value, String) {
    let mobs = TwoMobs::seated().await;
    seated(&mobs.host, &mobs.vault, "auditor", BTreeMap::new()).await;
    mobs.apply().await;
    let (sent, _, item_id) = accepted_across(&mobs).await;
    let successor = handed_on_in_the_vault(&mobs, "teller", "auditor", &item_id).await;

    let closed = the_member_of_calls(
        &mobs.host,
        &mobs.vault,
        &mobs.model,
        "auditor",
        "close",
        "workgraph_order_close",
        json!({
            "order_id": successor.id,
            "expected_version": successor.version,
            "outcome": "cancelled",
            "reason": { "note": note },
            "input_key": "auditor-closes",
        }),
    )
    .await;
    assert!(
        closed.contains("committed"),
        "the closure by the auditor: {closed}"
    );
    // The scene's premise: the note stands on the order between the two
    // members of the accepting mob, where the auditor reads it.
    let stated = the_order_of(&mobs.host, &mobs.vault, "auditor", &successor.id).await;
    assert_eq!(
        stated
            .decisions
            .last()
            .and_then(|decision| decision.reason.as_ref())
            .and_then(|reason| reason.note.as_deref()),
        Some(note),
        "the note is on the order the auditor held the work under: {stated:?}"
    );

    // The end comes back by the pass the auditor's step started; one more
    // pass is asked for here so that the read is taken after a pass.
    let ended = the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Closed,
    )
    .await;
    assert_eq!(ended.id, sent.id);
    let ended = the_sent_half_after_a_pass(&mobs, &sent).await;
    let read = serde_json::to_value(&ended).expect("the read in JSON");
    let named_alike = read
        .to_string()
        .replace(mobs.desk.as_str(), "the-offering-mob");
    let read: Value =
        serde_json::from_str(&named_alike).expect("the read with the mob's name replaced");
    let shown = mobs
        .at_the_desk(
            "liaison",
            "offerer-reads",
            "workgraph_order_get",
            json!({ "order_id": sent.id }),
        )
        .await;
    shut_down(&mobs.host, &[&mobs.vault]).await;
    (read, shown)
}

/// Whether two reads of an order, taken in two runs of one scene on two
/// hosts, may differ at `path` for no reason of the scene's: the order's
/// id, the instants of the order and of its steps, the incarnation of the
/// mob a seat is of, and the digest of the member's own input, which is
/// made over that seat.
fn a_run_makes(path: &[String]) -> bool {
    match path {
        [only] => matches!(
            only.as_str(),
            "id" | "created_at" | "updated_at" | "terminal_at"
        ),
        [.., parent, last] => {
            matches!(last.as_str(), "at" | "mob_incarnation")
                || (parent == "identity" && last == "request_digest")
        }
        [] => false,
    }
}

/// Set aside, in both reads, each value that differs at a place where a
/// run makes it ([`a_run_makes`]), and name the place. Every other value
/// is left as it was read, a difference included.
fn set_aside_what_a_run_makes(
    one: &mut Value,
    other: &mut Value,
    path: &mut Vec<String>,
    set_aside: &mut Vec<String>,
) {
    match (one, other) {
        (Value::Object(one), Value::Object(other)) => {
            for (key, one) in one.iter_mut() {
                if let Some(other) = other.get_mut(key) {
                    path.push(key.clone());
                    set_aside_what_a_run_makes(one, other, path, set_aside);
                    path.pop();
                }
            }
        }
        (Value::Array(one), Value::Array(other)) => {
            for (index, (one, other)) in one.iter_mut().zip(other.iter_mut()).enumerate() {
                path.push(index.to_string());
                set_aside_what_a_run_makes(one, other, path, set_aside);
                path.pop();
            }
        }
        (one, other) => {
            if *one != *other && a_run_makes(path) {
                set_aside.push(path.join("."));
                *one = Value::Null;
                *other = Value::Null;
            }
        }
    }
}

/// Work that was handed on inside the accepting mob is held under an order
/// between two members of that mob. What its holder states there is said
/// to a colleague, not to the other side: the offering member reads how
/// the work ended, and nothing that was written on that order.
///
/// Two runs of one scene that differ only in the note the last holder
/// states on its closure: the offering member's read of its half is the
/// same in both, byte for byte, once the values a run makes are set aside
/// (the order's id, the instants, the incarnation of the mob a seat is of
/// and the digest of the member's own offer; a difference anywhere else is
/// left in and fails the comparison), and the name the fixture gives the
/// offering mob in each run is written alike.
/// Neither note is in either read, nor
/// in the order as the member's own tool shows it, and no step of the half
/// states a reason.
#[tokio::test]
async fn a_note_stated_on_handed_on_work_inside_the_accepting_mob_does_not_reach_the_offerer() {
    const ONE: &str = "the second key is with the night shift";
    const OTHER: &str = "stopped at the March ledger: three pages are missing, ask the archive";
    let (mut one, one_shown) = handed_on_and_closed_with_the_note(ONE).await;
    let (mut other, other_shown) = handed_on_and_closed_with_the_note(OTHER).await;
    let as_read = [one.to_string(), other.to_string()];

    // How the work ended crosses, in both runs.
    for read in [&one, &other] {
        assert_eq!(read["state"], "closed", "{read}");
        assert_eq!(read["closure"]["outcome"], "cancelled", "{read}");
    }
    for shown in [&one_shown, &other_shown] {
        assert!(
            shown.contains("closed") && shown.contains("cancelled"),
            "the offering member's own read of the closed order: {shown}"
        );
    }

    let mut set_aside = Vec::new();
    set_aside_what_a_run_makes(&mut one, &mut other, &mut Vec::new(), &mut set_aside);
    assert!(
        set_aside.iter().any(|place| place == "id"),
        "the two runs are two orders: {set_aside:?}"
    );
    assert_eq!(
        one.to_string(),
        other.to_string(),
        "the offering member's read of its half in two runs that differ only in the note the \
         last holder stated; set aside as made by a run: {set_aside:?}"
    );

    for note in [ONE, OTHER] {
        for (what, text) in [
            ("the first run's read", &as_read[0]),
            ("the second run's read", &as_read[1]),
            ("the first run's order by the tool", &one_shown),
            ("the second run's order by the tool", &other_shown),
        ] {
            assert!(
                !text.contains(note),
                "{what} holds a note of the accepting mob: {text}"
            );
        }
    }
    for read in [&one, &other] {
        let steps = read["decisions"].as_array().expect("the steps of the half");
        assert!(
            steps.iter().all(|step| step.get("reason").is_none()),
            "no step of the offering member's half states a reason: {read}"
        );
    }
}

/// The declaration of the rows below, at `revision`: EVERY member of the
/// desk may offer under [`ACROSS`] to the teller of the vault.
fn every_member_of_the_desk(mobs: &TwoMobs, revision: u64) -> String {
    pair_between(revision, ACROSS, &mobs.desk, &["*"], &mobs.vault, "teller")
}

/// The member `member` of the desk offers `title` across under the key
/// `key`, and the teller has it pending: the sending half, as the member
/// reads it, and the receiving half.
async fn offered_across_by(
    mobs: &TwoMobs,
    member: &str,
    title: &str,
    key: &str,
) -> (meerkat::WorkOrderRead, meerkat::WorkOrderRead) {
    let had: Vec<meerkat::WorkOrderId> = mobs
        .received()
        .await
        .into_iter()
        .map(|order| order.id)
        .collect();
    let offered = mobs
        .at_the_desk(
            member,
            key,
            "workgraph_order_offer",
            TwoMobs::offer_across(title, key),
        )
        .await;
    assert!(
        offered.contains("committed"),
        "the offer across by the {member}: {offered}"
    );
    for _ in 0..600 {
        let new = mobs
            .received()
            .await
            .into_iter()
            .find(|order| !had.contains(&order.id));
        if let Some(received) = new {
            let sent = orders_of(&mobs.host, &mobs.desk, member)
                .await
                .into_iter()
                .find(|order| {
                    received
                        .counterpart_order
                        .as_ref()
                        .is_some_and(|theirs| theirs.as_str() == order.id.as_str())
                })
                .expect("the receiving half names the sending half");
            return (sent, received);
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!(
        "the offer of the {member} reaches the teller: not within half a minute; the carrier: {:?}",
        mobs.host.work_order_host().carrier_notes()
    );
}

/// The name the receiving half `received` gives its offerer on the other
/// side.
fn offerer_named_by(received: &meerkat::WorkOrderRead) -> String {
    match received.offerer.designation() {
        WorkOrderDesignation::Counterpart { party_ref, .. } => party_ref.as_str().to_string(),
        other => panic!("the receiving half's offerer is the other side's: {other:?}"),
    }
}

/// A row that admits EVERY member of its offering mob, between two mobs of
/// one gateway. After the operator's apply, which marks every member the
/// offering mob seats as active at that moment, a member no row names by
/// name offers
/// across through its own tool; the other mob's member receives the work
/// with that member's name as its offerer, so the accepting side can tell
/// who offered, and accepts it; and the accept comes back to the member
/// that offered. The apply's answer lists each member it marked.
///
/// Such a row is a scope, not a grant beyond it: it admits the members of
/// that one mob, to that one acceptor, in that one direction. The
/// accepting mob's member offers nothing under it.
#[tokio::test]
async fn every_member_of_the_offering_mob_offers_under_a_row_that_admits_them_all() {
    let mut mobs = TwoMobs::seated().await;
    mobs.declared = every_member_of_the_desk(&mobs, 1);
    let applied = mobs.apply().await;
    assert_eq!(applied["outcome"], "applied", "{applied}");
    assert_eq!(
        member_row(&applied, "teller")["standing"],
        "pinned",
        "{applied}"
    );

    // The clerk, which the row does not name by name, offers across.
    let (sent, received) =
        offered_across_by(&mobs, "clerk", "count the vault", "clerk-offers").await;
    assert_eq!(sent.state, meerkat::WorkOrderState::Offered);
    assert_eq!(received.state, meerkat::WorkOrderState::Offered);
    assert_eq!(
        offerer_named_by(&received),
        "clerk",
        "the receiving half names the member that offered: {received:?}"
    );
    for member in ["clerk", "liaison"] {
        assert_eq!(
            offerer_row(&applied, member)["standing"],
            "pinned",
            "the apply's answer lists the {member} as marked: {applied}"
        );
    }

    // The teller accepts, and the accept comes back to the clerk.
    let accepted = mobs
        .at_the_vault(
            "accept",
            "workgraph_order_accept",
            json!({
                "order_id": received.id,
                "expected_version": received.version,
                "input_key": "teller-accepts",
            }),
        )
        .await;
    assert!(accepted.contains("committed"), "the accept: {accepted}");
    the_order_in(
        &mobs.host,
        &mobs.desk,
        "clerk",
        meerkat::WorkOrderState::Accepted,
    )
    .await;

    // Every other member of the offering mob offers the same way.
    let (_, from_the_liaison) =
        offered_across_by(&mobs, "liaison", "count the till", "liaison-offers").await;
    assert_eq!(offerer_named_by(&from_the_liaison), "liaison");

    // The row is one direction: the accepting mob's member offers nothing
    // under it.
    let back = mobs
        .at_the_vault(
            "offer-back",
            "workgraph_order_offer",
            json!({
                "kind": "assign",
                "acceptor": { "kind": "counterpart", "exchange": ACROSS, "party_ref": "liaison" },
                "subject": { "proposed": { "title": "count the desk" } },
                "input_key": "teller-offers-back",
            }),
        )
        .await;
    assert!(
        back.contains("authority_not_live") && back.contains("is_error: true"),
        "the accepting member's offer under the row: {back}"
    );
}

/// An apply marks the members the offering mob seats as active at that
/// moment, and no other. A member seated after it, in the same load,
/// offers nothing under a row that admits every member, and nothing is
/// written; after the operator's next apply it offers as the others do.
#[tokio::test]
async fn a_member_seated_after_the_apply_offers_under_a_row_of_every_member_only_after_the_next() {
    let mut mobs = TwoMobs::seated().await;
    mobs.declared = every_member_of_the_desk(&mobs, 1);
    mobs.apply().await;

    seated(&mobs.host, &mobs.desk, "runner", BTreeMap::new()).await;
    let unmarked = mobs
        .at_the_desk(
            "runner",
            "runner-offers-unmarked",
            "workgraph_order_offer",
            TwoMobs::offer_across("count the till", "runner-offers-unmarked"),
        )
        .await;
    assert!(
        unmarked.contains("authority_not_live") && unmarked.contains("is_error: true"),
        "the offer of a member seated after the apply: {unmarked}"
    );
    assert!(
        orders_of(&mobs.host, &mobs.desk, "runner").await.is_empty(),
        "nothing was written in the offering mob's graph"
    );
    assert!(
        mobs.received().await.is_empty(),
        "nothing was written in the accepting mob's graph"
    );

    // The same declaration again is an explicit apply: it writes nothing
    // and marks the members the offering mob seats now.
    let applied = mobs.apply().await;
    assert_eq!(applied["outcome"], "unchanged", "{applied}");
    let (_, received) = offered_across_by(&mobs, "runner", "count the till", "runner-offers").await;
    assert_eq!(offerer_named_by(&received), "runner");
    assert_eq!(
        offerer_row(&applied, "runner")["standing"],
        "pinned",
        "{applied}"
    );
}

/// The host removes a row that admits every member while an offer of a
/// member it never named is open on both sides. Both halves end by the
/// host's own act, each party reads its half severed with the reason that
/// the exchange was withdrawn, and the removed row is settled: the host
/// finds the halves without a list of the members that offered.
#[tokio::test]
async fn a_removed_row_of_every_member_ends_its_open_orders_on_both_sides() {
    let mut mobs = TwoMobs::seated().await;
    mobs.declared = every_member_of_the_desk(&mobs, 1);
    mobs.apply().await;
    let (sent, received) =
        offered_across_by(&mobs, "clerk", "count the vault", "clerk-offers").await;

    let removed = stdio(
        &mobs.host,
        APPLY,
        json!({ "declaration": "[work_order_exchange]\nrevision = 2\n" }),
    )
    .await;
    result(&removed);
    assert_severed_by_the_host(
        &the_order_of(&mobs.host, &mobs.desk, "clerk", &sent.id).await,
        "the offered sending half",
    );
    assert_severed_by_the_host(
        &the_order_of(&mobs.host, &mobs.vault, "teller", &received.id).await,
        "the offered receiving half",
    );
    for _ in 0..2 {
        mobs.host.work_order_host().carry().await;
    }
    assert!(
        mobs.host
            .work_order_host()
            .exchange()
            .await
            .expect("the exchange")
            .withdrawn_rows()
            .is_empty(),
        "nothing is open under the removed row, and it is settled"
    );
    // And the read of the exchange shows the settled row no more.
    let read = stdio(&mobs.host, GET, json!({})).await;
    assert!(
        result(&read)["pairs"]
            .as_array()
            .is_some_and(|pairs| pairs.iter().all(|pair| pair["id"] != ACROSS)),
        "the settled row has left the read: {read}"
    );
}

/// The same removal after the member that offered was retired: the
/// offering mob seats it no more and no row ever named it, and its halves
/// are still found and ended on both sides. No pass runs between the
/// retirement and the removal (the pass the retirement asks for goes by
/// held), so the halves are still offered when the row goes.
#[tokio::test]
async fn a_removed_row_of_every_member_ends_the_orders_of_a_member_that_was_retired() {
    let mut mobs = TwoMobs::seated().await;
    mobs.declared = every_member_of_the_desk(&mobs, 1);
    mobs.apply().await;
    let (sent, received) =
        offered_across_by(&mobs, "clerk", "count the vault", "clerk-offers").await;

    // A pass that was asked for before is let end before the carrier is
    // held: none is under way when the seat ends.
    mobs.host.work_order_host().carry().await;
    let asked = mobs.host.work_order_host().seat_end_asks();
    mobs.host.work_order_host().hold_the_carrier(true);
    let key = member_key(&mobs.desk, "clerk");
    let facts = mobs.host.work_order_host_facts(mobs.host.mob_handle());
    Box::pin(
        mobs.host
            .mob_handle()
            .retire(meerkat_mob::AgentIdentity::from("clerk")),
    )
    .await
    .expect("the clerk is retired");
    for _ in 0..400 {
        if facts.member_seat(&key).await == WorkMemberSeatFact::NoSeat {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(
        facts.member_seat(&key).await == WorkMemberSeatFact::NoSeat,
        "the offering mob seats no clerk"
    );
    the_seat_end_pass_went_by(&mobs.host, asked).await;
    mobs.host.work_order_host().hold_the_carrier(false);

    let removed = stdio(
        &mobs.host,
        APPLY,
        json!({ "declaration": "[work_order_exchange]\nrevision = 2\n" }),
    )
    .await;
    result(&removed);
    assert_severed_by_the_host(
        &the_order_of(&mobs.host, &mobs.vault, "teller", &received.id).await,
        "the offered receiving half",
    );
    // The member that sent the other half is gone: the host's door reads
    // that half as an operator, in the launch's own mob.
    let read = stdio(&mobs.host, ORDER, json!({ "order_id": sent.id })).await;
    let read = result(&read);
    assert_eq!(read["state"], "severed", "{read}");
    assert_eq!(
        read["decisions"]
            .as_array()
            .and_then(|decisions| decisions.last())
            .map(|decision| decision["sever_cause"].clone()),
        Some(json!("exchange_withdrawn")),
        "{read}"
    );
    for _ in 0..2 {
        mobs.host.work_order_host().carry().await;
    }
    assert!(
        mobs.host
            .work_order_host()
            .exchange()
            .await
            .expect("the exchange")
            .withdrawn_rows()
            .is_empty(),
        "nothing is open under the removed row, and it is settled"
    );
    // And the read of the exchange shows the settled row no more.
    let read = stdio(&mobs.host, GET, json!({})).await;
    assert!(
        result(&read)["pairs"]
            .as_array()
            .is_some_and(|pairs| pairs.iter().all(|pair| pair["id"] != ACROSS)),
        "the settled row has left the read: {read}"
    );
}

/// The read of the exchange says "pinned" only for a seat a member holds
/// now. An apply marks the teller, which the row names as its acceptor,
/// and every member the desk seats, under a row of every member. Then,
/// with no apply in between:
/// - the runner is placed again: the read says that it is not pinned,
///   that no apply in this load reached the seat it has now, and shows no
///   seat. The operator's next apply marks the new seat, and the answer
///   shows that one;
/// - the clerk is retired: the read says that it is not pinned and has no
///   live seat;
/// - the teller is retired: the same for the member the row names.
///
/// The member `liaison`, whose seat stands, reads pinned with the seat the
/// apply marked, before and after. What the read gives is what the
/// member's mob says of the member's seat at the read, by the read an
/// apply makes: the mark an apply made is of one seat and is never
/// repeated for another.
///
/// This is a row of what the host is shown. No offer was admitted by the
/// mark of a seat that ended: an offer to a member is checked against the
/// seat its mob gives it at the offer, and a member's own offer against
/// the seat it acts from
/// (`a_member_placed_again_between_the_answers_and_the_commit_is_offered_nothing`,
/// `work_offered_from_a_seat_that_ended_is_not_accepted_and_is_taken_back`).
/// A retirement that is only under way is not rowed here: a retire in
/// these rows runs to its end in one call.
#[tokio::test]
async fn the_read_says_pinned_only_for_the_seat_a_member_holds_now() {
    let mut mobs = TwoMobs::seated().await;
    seated(&mobs.host, &mobs.desk, "runner", BTreeMap::new()).await;
    mobs.declared = every_member_of_the_desk(&mobs, 1);
    let applied = mobs.apply().await;
    assert_eq!(applied["outcome"], "applied", "{applied}");
    assert_eq!(
        member_row(&applied, "teller")["standing"],
        "pinned",
        "{applied}"
    );
    for member in ["clerk", "liaison", "runner"] {
        assert_eq!(
            offerer_row(&applied, member)["standing"],
            "pinned",
            "the apply marks the member {member}: {applied}"
        );
    }
    let stands = offerer_row(&applied, "liaison").clone();
    let marked_for_the_runner = offerer_row(&applied, "runner")["seat"].clone();
    let marked_generation = marked_for_the_runner["member_generation"]
        .as_u64()
        .expect("the generation of the seat the apply marked");
    // What the read says of a member: how it stands, the reason and the
    // seat.
    let said = |row: &Value| {
        (
            row["standing"].clone(),
            row["reason"].clone(),
            row["seat"].clone(),
        )
    };

    // The runner is placed again: its mob gives it a seat of another
    // generation, and no apply is made.
    let (desk, _, desk_facts) = graph_of(&mobs.host, &mobs.desk).await;
    let runner = member_key(&mobs.desk, "runner");
    Box::pin(desk.respawn(meerkat_mob::AgentIdentity::from("runner"), None))
        .await
        .expect("the runner is placed again");
    let mut now = desk_facts.member_seat(&runner).await.seat();
    for _ in 0..400 {
        if now.is_some_and(|seat| seat.member_generation != marked_generation) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        now = desk_facts.member_seat(&runner).await.seat();
    }
    assert!(
        now.is_some_and(|seat| seat.member_generation != marked_generation),
        "the runner holds a seat of another generation: {now:?}"
    );
    let read = stdio(&mobs.host, GET, json!({})).await;
    let read = result(&read);
    let of_the_runner = said(offerer_row(read, "runner"));
    assert_eq!(
        offerer_row(read, "liaison"),
        &stands,
        "a member whose seat stands reads as the apply answered"
    );

    // The operator's next apply marks the seat the runner has now.
    let again = mobs.apply().await;
    assert_eq!(again["outcome"], "unchanged", "{again}");
    let marked_again = offerer_row(&again, "runner");
    assert_eq!(marked_again["standing"], "pinned", "{marked_again}");
    assert_ne!(
        marked_again["seat"], marked_for_the_runner,
        "the mark is of the seat the runner has now: {marked_again}"
    );

    // The clerk and the teller are retired, and no apply is made.
    let clerk = member_key(&mobs.desk, "clerk");
    Box::pin(desk.retire(meerkat_mob::AgentIdentity::from("clerk")))
        .await
        .expect("the clerk is retired");
    let (vault, _, vault_facts) = graph_of(&mobs.host, &mobs.vault).await;
    let teller = member_key(&mobs.vault, "teller");
    Box::pin(vault.retire(meerkat_mob::AgentIdentity::from("teller")))
        .await
        .expect("the teller is retired");
    for _ in 0..400 {
        if desk_facts.member_seat(&clerk).await == WorkMemberSeatFact::NoSeat
            && vault_facts.member_seat(&teller).await == WorkMemberSeatFact::NoSeat
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(
        desk_facts.member_seat(&clerk).await == WorkMemberSeatFact::NoSeat,
        "the desk seats no clerk"
    );
    assert!(
        vault_facts.member_seat(&teller).await == WorkMemberSeatFact::NoSeat,
        "the vault seats no teller"
    );
    let read = stdio(&mobs.host, GET, json!({})).await;
    let read = result(&read);
    let of_the_clerk = said(offerer_row(read, "clerk"));
    let of_the_teller = said(member_row(read, "teller"));
    assert_eq!(
        offerer_row(read, "liaison"),
        &stands,
        "a member whose seat stands reads as the apply answered"
    );
    assert_eq!(
        offerer_row(read, "runner")["standing"],
        "pinned",
        "the runner, in the seat the second apply marked: {read}"
    );

    // What the read said of each member whose marked seat had ended.
    let not_pinned = |reason: &str| (json!("not_pinned"), json!(reason), Value::Null);
    assert_eq!(
        vec![
            ("the runner, placed again", of_the_runner),
            ("the clerk, retired", of_the_clerk),
            ("the teller, retired", of_the_teller),
        ],
        vec![
            (
                "the runner, placed again",
                not_pinned("no_apply_in_this_load")
            ),
            ("the clerk, retired", not_pinned("no_live_seat")),
            ("the teller, retired", not_pinned("no_live_seat")),
        ],
        "the read says pinned only for the seat a member holds now"
    );
}

/// The part of the host's source `source` from `opening` to the first
/// `closing` after it: the body of one function.
fn body_in<'a>(source: &'a str, opening: &str, closing: &str) -> &'a str {
    let (_, after) = source
        .split_once(opening)
        .unwrap_or_else(|| panic!("the host's source has `{opening}`"));
    after.split_once(closing).map_or(after, |(body, _)| body)
}

/// The body of the host's method `name`, where its work stands: in the
/// helper `name_boxed` that a method written out by hand hands on to, or,
/// under the attribute, in the `async fn` itself.
fn method_body_in<'a>(source: &'a str, name: &str) -> &'a str {
    let helper = format!("fn {name}_boxed");
    if source.contains(&helper) {
        body_in(source, &helper, "\n    }\n")
    } else {
        body_in(source, &format!("async fn {name}("), "\n    }\n")
    }
}

/// Which seat an apply marks is the mob's own answer, by typed state, and
/// it is ONE read for both kinds of row: for a member a row names (as its
/// acceptor, or as one that may offer) and for each member under a row of
/// every member, the host asks the member's mob for the seat that member
/// holds for work orders, and marks the seat that answer gives. A member
/// whose retirement is under way has no such seat, though the mob's
/// roster still holds it: it is not pinned and not marked, and the apply
/// and the read say that it has no live seat, never "pinned". A temporary
/// helper the mob seats has a seat and is marked under a row of every
/// member, like any other member. The host makes no seat from a roster
/// entry by itself, which would pin a member that is leaving.
///
/// This row reads the host's source. The behaviour at the host is not
/// rowed by a real retirement: no fixture here holds a retirement under
/// way, or a helper seated, across an operator's apply. A retire in these
/// rows runs to its end in one call, and the roster entry is gone with
/// it, so both reads answer the same before and after.
#[test]
fn an_apply_marks_the_seat_the_mob_itself_answers_for_a_named_member_and_for_every_member() {
    let source = include_str!("work_order_exchange_host.rs");
    let named = method_body_in(source, "seat_now");
    assert!(
        named.contains("active_seat("),
        "a named member's seat is the mob's own answer: {named}"
    );
    let every = method_body_in(source, "seats_of");
    assert!(
        every.contains("active_seat("),
        "each member's seat under a row of every member is the same answer: {every}"
    );
    let asked = body_in(source, "async fn active_seat(", "\n}\n");
    assert!(
        asked.contains(".work_order_host_facts()") && asked.contains(".member_seat(&key)"),
        "the one read asks the mob for the member's seat: {asked}"
    );
    for of_the_roster in ["get_by_identity(", "entry.generation"] {
        assert!(
            !source.contains(of_the_roster),
            "the host makes no seat from a roster entry (`{of_the_roster}`)"
        );
    }
}

/// What changes between the host's answer about an exchange and the hold
/// of the commit that stands on that answer.
// One value per row; the mob handle is held as it is handed out.
#[allow(clippy::large_enum_variant)]
enum SinceTheAnswer {
    /// The offering mob, which the answer read loaded, is unloaded.
    Unloaded,
    /// The offering mob, which the answer read as stored, is loaded and
    /// unloaded again: it stands stored as the answer read it, and the
    /// number of its latest begin moved.
    BeganAgain,
    /// The offering member, whose seat the answer carries, is placed
    /// again in its mob (given here as that mob's handle).
    SenderPlacedAgain(meerkat_mob::MobHandle),
    /// The answer goes on to Core without the seat the host answered
    /// with the generation, so the hold is handed none.
    SeatNotHandedBack,
    /// A real apply marks the row: it stands inside its record's write,
    /// kept in the slot until the row lets it end.
    RowMarked(HeldApplySlot),
    /// A real apply declared the row again with other parties and swapped,
    /// and a later one marked the row it left and stands inside its
    /// record's write, kept in the slot until the row lets it end.
    RowDeclaredAgainAndMarked(HeldApplySlot),
}

/// Where a row keeps an apply that stands inside its record's write.
type HeldApplySlot = Arc<tokio::sync::Mutex<Option<ApplyHeldInItsWrite>>>;

/// The table of [`work_offered_back_to_the_desk`] at `revision`, with the
/// members `offerers` of the second mob as the ones that may offer.
fn back_to_the_desk(revision: u64, vault: &MobId, offerers: &[&str], desk: &MobId) -> String {
    pair_between(revision, BACK, vault, offerers, desk, "clerk")
}

/// The host's answers, with `what` done once the host has answered about
/// the exchange and before the commit asks for the hold.
struct ChangedSinceTheAnswer {
    inner: Arc<dyn WorkOrderHostFacts>,
    orders: super::work_order_exchange_host::WorkOrderHost,
    set: Arc<meerkat_mob_mcp::MobMcpState>,
    vault: MobId,
    desk: MobId,
    what: SinceTheAnswer,
    done: std::sync::atomic::AtomicBool,
}

impl ChangedSinceTheAnswer {
    /// The offering mob is unloaded: the mob set unloads its idle mobs
    /// until the host holds no loaded graph of it.
    async fn the_offering_mob_is_unloaded(&self) {
        for _ in 0..600 {
            self.set.unload_idle_mobs_for_tests().await;
            if self.orders.loaded_graph(&self.vault).is_none() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(
            self.orders.loaded_graph(&self.vault).is_none(),
            "the offering mob is unloaded within half a minute"
        );
    }
}

#[async_trait::async_trait]
impl WorkOrderHostFacts for ChangedSinceTheAnswer {
    /// The double changes nothing of this answer and hands the question
    /// on: Core's default would answer "cannot tell" in the host's place.
    async fn seat_end(&self, key: &WorkOwnerKey, seat: WorkMemberSeat) -> meerkat::WorkSeatEndFact {
        self.inner.seat_end(key, seat).await
    }

    /// The double hands the notice on: Core's default would drop it, and
    /// the host's carrier would not be asked for its pass.
    fn exchange_order_moved(&self, exchange: &WorkExchangeId) {
        self.inner.exchange_order_moved(exchange);
    }

    /// The double changes nothing of this answer and hands the question
    /// on: Core's default would answer "not known" in the host's place.
    async fn sending_half_carried(
        &self,
        exchange: &WorkExchangeId,
        generation: u64,
        order: &meerkat::WorkOrderId,
    ) -> meerkat::WorkOrderCarried {
        self.inner
            .sending_half_carried(exchange, generation, order)
            .await
    }

    async fn member_seat(&self, key: &WorkOwnerKey) -> WorkMemberSeatFact {
        self.inner.member_seat(key).await
    }

    async fn offer_apply(&self, key: &WorkOwnerKey) -> WorkOfferApplyFact {
        self.inner.offer_apply(key).await
    }

    async fn exchange_generation(
        &self,
        exchange: &WorkExchangeId,
        usage: meerkat::WorkExchangeUse<'_>,
    ) -> meerkat::WorkExchangeAnswer {
        let answer = self.inner.exchange_generation(exchange, usage).await;
        if self.done.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return answer;
        }
        match self.what {
            SinceTheAnswer::Unloaded => self.the_offering_mob_is_unloaded().await,
            SinceTheAnswer::BeganAgain => {
                let loaded = Box::pin(self.set.handle_for(&self.vault)).await;
                assert!(
                    loaded.is_ok(),
                    "the offering mob is loaded: {:?}",
                    loaded.as_ref().err()
                );
                drop(loaded);
                self.the_offering_mob_is_unloaded().await;
            }
            SinceTheAnswer::SenderPlacedAgain(ref tellers_mob) => {
                Box::pin(tellers_mob.respawn(meerkat_mob::AgentIdentity::from("teller"), None))
                    .await
                    .expect("the teller is placed again");
            }
            SinceTheAnswer::SeatNotHandedBack => {
                return match answer {
                    meerkat::WorkExchangeAnswer::DeclaredFrom(generation, _) => {
                        meerkat::WorkExchangeAnswer::Declared(generation)
                    }
                    other => other,
                };
            }
            SinceTheAnswer::RowMarked(ref slot) => {
                // The table's next revision with other content on the row:
                // the row keeps its generation and is marked.
                let exchange = self.orders.exchange().await.expect("the exchange");
                let relabelled = with_a_label_on_its_last_pair(&back_to_the_desk(
                    2,
                    &self.vault,
                    &["teller"],
                    &self.desk,
                ));
                *slot.lock().await = Some(held_in_its_write(&exchange, &relabelled).await);
            }
            SinceTheAnswer::RowDeclaredAgainAndMarked(ref slot) => {
                // Revision 2 declares the row again with one more member
                // that may offer, and is applied: the row stands at a new
                // generation. Revision 3 puts other content on that row
                // and stands inside its record's write: the row of the new
                // generation is marked.
                let exchange = self.orders.exchange().await.expect("the exchange");
                let again = back_to_the_desk(2, &self.vault, &["teller", "auditor"], &self.desk);
                exchange
                    .apply(&ExchangeDeclaration::from_toml(&again).expect("a declaration"))
                    .await
                    .expect("the row is declared again with other parties");
                let relabelled = with_a_label_on_its_last_pair(&back_to_the_desk(
                    3,
                    &self.vault,
                    &["teller", "auditor"],
                    &self.desk,
                ));
                *slot.lock().await = Some(held_in_its_write(&exchange, &relabelled).await);
            }
        }
        answer
    }

    fn commit_while_current(
        &self,
        answers: &[WorkOrderHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> meerkat::WorkOrderHoldAnswer {
        self.inner.commit_while_current(answers, commit)
    }
}

/// The clerk's accept of `received` through the clerk's own service on
/// `host`, with `what` done between the host's answer and the hold of the
/// commit: the code of the refusal. Nothing is written by it.
async fn the_clerks_accept_is_refused_after(
    desks: &StoredDesks,
    host: &UnifiedRuntime,
    vault: &MobId,
    received: &meerkat::WorkOrderRead,
    what: SinceTheAnswer,
) -> String {
    let (_, service, facts) = graph_of(host, &desks.desk).await;
    let key = member_key(&desks.desk, "clerk");
    let seat = facts
        .member_seat(&key)
        .await
        .seat()
        .expect("the clerk's seat");
    let changed: Arc<dyn WorkOrderHostFacts> = Arc::new(ChangedSinceTheAnswer {
        inner: facts,
        orders: host.work_order_host().clone(),
        set: set_of(host),
        vault: vault.clone(),
        desk: desks.desk.clone(),
        what,
        done: std::sync::atomic::AtomicBool::new(false),
    });
    let code = refusal_code(
        service
            .bound_to(WorkActor::mob_member(key, seat).expect("the member's actor"))
            .with_order_host_facts(changed)
            .order_input(
                meerkat::WorkOrderInputRequest::new(
                    received.id.clone(),
                    received.version,
                    meerkat::WorkOrderInput::accept(),
                ),
                meerkat::WorkAdmissionKey::new("clerk-accepts").expect("a key"),
            )
            .await,
    );
    let still = the_order_of(host, &desks.desk, "clerk", &received.id).await;
    assert_eq!(still.state, meerkat::WorkOrderState::Offered);
    assert_eq!(still.version, received.version, "nothing was written");
    code
}

/// The clerk's accept of `received` through the clerk's own service on
/// `host`, under the key a refused accept of it was made under, with the
/// host's own answers: admitted.
async fn the_same_accept_is_admitted(
    desks: &StoredDesks,
    host: &UnifiedRuntime,
    received: &meerkat::WorkOrderRead,
) {
    let (_, service, facts) = graph_of(host, &desks.desk).await;
    let key = member_key(&desks.desk, "clerk");
    let seat = facts
        .member_seat(&key)
        .await
        .seat()
        .expect("the clerk's seat");
    let accepted = service
        .bound_to(WorkActor::mob_member(key, seat).expect("the member's actor"))
        .with_order_host_facts(facts)
        .order_input(
            meerkat::WorkOrderInputRequest::new(
                received.id.clone(),
                received.version,
                meerkat::WorkOrderInput::accept(),
            ),
            meerkat::WorkAdmissionKey::new("clerk-accepts").expect("a key"),
        )
        .await;
    assert!(
        accepted.is_ok(),
        "the same accept under the same key: {accepted:?}"
    );
    let now = the_order_of(host, &desks.desk, "clerk", &received.id).await;
    assert_eq!(now.state, meerkat::WorkOrderState::Accepted);
}

/// An answer the host could not hold across the commit is "not known",
/// not "not current": the offering mob, which the answer read loaded, was
/// unloaded before the hold, and nothing says that its member's seat
/// ended. The caller is told to ask again.
#[tokio::test]
async fn an_accept_whose_offering_mob_was_unloaded_since_the_answer_is_told_to_ask_again() {
    let desks = StoredDesks::new();
    let (host, vault, _declared, received) = work_offered_back_to_the_desk(&desks).await;
    assert_eq!(
        the_clerks_accept_is_refused_after(
            &desks,
            &host,
            &vault,
            &received,
            SinceTheAnswer::Unloaded
        )
        .await,
        "authority_not_known"
    );
    shut_down(&host, &[]).await;
}

/// An answer the host could not hold across the commit is "not known":
/// the answer read what the offering mob stored, and the mob was loaded
/// and unloaded again before the hold. The mob stands stored as the answer
/// read it, and the number of its latest begin, which the mob set keeps
/// and the answer carries, moved: the caller is told to ask again.
#[tokio::test]
async fn an_accept_whose_offering_mob_began_a_load_since_the_answer_is_told_to_ask_again() {
    let desks = StoredDesks::new();
    let (host, vault, _declared, received) = work_offered_back_to_the_desk(&desks).await;
    put_to_sleep(&host, &vault).await;
    assert_eq!(
        the_clerks_accept_is_refused_after(
            &desks,
            &host,
            &vault,
            &received,
            SinceTheAnswer::BeganAgain
        )
        .await,
        "authority_not_known"
    );
    shut_down(&host, &[]).await;
}

/// An answer that changed is "not current": the teller, whose seat the
/// host answered together with the row's generation, was placed again
/// between the answer and the hold. The hold is handed the answered seat
/// back; the teller's mob holds its member at another seat now, so its
/// own hold of the answered seat does not hold and the commit does not
/// run. The accept is refused, not told to ask again. The carrier is
/// held meanwhile, so nothing but the accept could have written the half.
#[tokio::test]
async fn an_accept_whose_sender_was_placed_again_since_the_answer_is_refused() {
    let desks = StoredDesks::new();
    let (host, vault, _declared, received) = work_offered_back_to_the_desk(&desks).await;
    let (tellers_mob, _, _) = graph_of(&host, &vault).await;
    host.work_order_host().hold_the_carrier(true);
    assert_eq!(
        the_clerks_accept_is_refused_after(
            &desks,
            &host,
            &vault,
            &received,
            SinceTheAnswer::SenderPlacedAgain(tellers_mob)
        )
        .await,
        "authority_not_live"
    );
    host.work_order_host().hold_the_carrier(false);
    shut_down(&host, &[&vault]).await;
}

/// A hold that is handed no seat for a member's act on a half it received
/// commits nothing. The host answered the seat the half was sent from
/// together with the row's generation; here Core is given that answer
/// without the seat, so the hold of the accept is handed none and has
/// nothing of the sending seat to hold. The accept is refused, not told to
/// ask again, and the same accept, under the same key, with the host's own
/// answers is admitted.
#[tokio::test]
async fn an_accept_whose_hold_is_handed_no_sending_seat_is_refused() {
    let desks = StoredDesks::new();
    let (host, vault, _declared, received) = work_offered_back_to_the_desk(&desks).await;
    assert_eq!(
        the_clerks_accept_is_refused_after(
            &desks,
            &host,
            &vault,
            &received,
            SinceTheAnswer::SeatNotHandedBack
        )
        .await,
        "authority_not_live"
    );
    the_same_accept_is_admitted(&desks, &host, &received).await;
    shut_down(&host, &[&vault]).await;
}

/// An answer the host could not hold across the commit is "not known": a
/// real apply marked the row between the answer and the hold, and stands
/// inside its record's write. The caller is told to ask again. Once that
/// write has ended and the operator's apply of the table has answered, no
/// mark stands, and the same accept, under the same key, is admitted.
#[tokio::test]
async fn an_accept_whose_row_an_apply_marked_since_the_answer_is_told_to_ask_again() {
    let desks = StoredDesks::new();
    let (host, vault, _declared, received) = work_offered_back_to_the_desk(&desks).await;
    let marking = HeldApplySlot::default();
    assert_eq!(
        the_clerks_accept_is_refused_after(
            &desks,
            &host,
            &vault,
            &received,
            SinceTheAnswer::RowMarked(Arc::clone(&marking))
        )
        .await,
        "authority_not_known"
    );
    // The call's writes end with no known outcome and wrote nothing. The
    // operator's apply of that declaration (the table's next revision,
    // with other content on the row) reads the record and answers, applied
    // or, where a pass of the carrier had the exchange apply it again
    // first, unchanged: no mark stands after it, and the clerk's seat is
    // marked.
    let held = marking
        .lock()
        .await
        .take()
        .expect("the apply came to its record's write");
    ended_with_no_known_outcome(held).await;
    let relabelled =
        with_a_label_on_its_last_pair(&back_to_the_desk(2, &vault, &["teller"], &desks.desk));
    let again = stdio(&host, APPLY, json!({ "declaration": relabelled })).await;
    assert_eq!(
        member_row(result(&again), "clerk")["standing"],
        "pinned",
        "{again}"
    );
    the_same_accept_is_admitted(&desks, &host, &received).await;
    shut_down(&host, &[&vault]).await;
}

/// An answer that changed is "not current", also where an apply has
/// marked the row since. Between the answer and the hold one apply
/// declared the row again with other parties and swapped, so the row
/// stands at a later generation than the answer's, and a second apply
/// marked that row and has not swapped. The host reads the generation of
/// the marked row: it is no longer the answer's, whatever the second apply
/// decides. The accept is refused, not told to ask again.
#[tokio::test]
async fn an_accept_whose_row_was_declared_again_and_marked_since_the_answer_is_refused() {
    let desks = StoredDesks::new();
    let (host, vault, _declared, received) = work_offered_back_to_the_desk(&desks).await;
    // The row of the answer's generation is withdrawn by the first of the
    // two applies, and the carrier's next pass owes its open halves an
    // end. The row is of what the accept is answered before any pass.
    host.work_order_host().hold_the_carrier(true);
    let marking = HeldApplySlot::default();
    assert_eq!(
        the_clerks_accept_is_refused_after(
            &desks,
            &host,
            &vault,
            &received,
            SinceTheAnswer::RowDeclaredAgainAndMarked(Arc::clone(&marking))
        )
        .await,
        "authority_not_live"
    );
    let held = marking
        .lock()
        .await
        .take()
        .expect("the second apply came to its record's write");
    ended_with_no_known_outcome(held).await;
    shut_down(&host, &[&vault]).await;
}

/// The host's answers as the mob gave them before it was made again
/// under its id: the member `key` sits in `seat`, a seat of an earlier
/// incarnation, and every hold holds. Every other question is the host's
/// own. No fixture keeps an order across a mob that is destroyed and made
/// again under its id, so the earlier mob is stood in for by this double,
/// for the offer and the accept that make the order and for nothing else.
struct BeforeTheMobWasMadeAgain {
    inner: Arc<dyn WorkOrderHostFacts>,
    key: WorkOwnerKey,
    seat: WorkMemberSeat,
}

#[async_trait::async_trait]
impl WorkOrderHostFacts for BeforeTheMobWasMadeAgain {
    /// The double changes nothing of this answer and hands the question
    /// on: Core's default would answer "cannot tell" in the host's place.
    async fn seat_end(&self, key: &WorkOwnerKey, seat: WorkMemberSeat) -> meerkat::WorkSeatEndFact {
        self.inner.seat_end(key, seat).await
    }

    /// The double hands the notice on: Core's default would drop it, and
    /// the host's carrier would not be asked for its pass.
    fn exchange_order_moved(&self, exchange: &WorkExchangeId) {
        self.inner.exchange_order_moved(exchange);
    }

    /// The double changes nothing of this answer and hands the question
    /// on: Core's default would answer "not known" in the host's place.
    async fn sending_half_carried(
        &self,
        exchange: &WorkExchangeId,
        generation: u64,
        order: &meerkat::WorkOrderId,
    ) -> meerkat::WorkOrderCarried {
        self.inner
            .sending_half_carried(exchange, generation, order)
            .await
    }

    async fn member_seat(&self, key: &WorkOwnerKey) -> WorkMemberSeatFact {
        if key == &self.key {
            return WorkMemberSeatFact::Seated(self.seat);
        }
        self.inner.member_seat(key).await
    }

    async fn offer_apply(&self, key: &WorkOwnerKey) -> WorkOfferApplyFact {
        self.inner.offer_apply(key).await
    }

    async fn exchange_generation(
        &self,
        exchange: &WorkExchangeId,
        usage: meerkat::WorkExchangeUse<'_>,
    ) -> meerkat::WorkExchangeAnswer {
        self.inner.exchange_generation(exchange, usage).await
    }

    fn commit_while_current(
        &self,
        _answers: &[WorkOrderHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> meerkat::WorkOrderHoldAnswer {
        commit();
        meerkat::WorkOrderHoldAnswer::Held
    }
}

/// The host's own answers over the handle `mob`, with that mob unloaded
/// as idle once the host has answered that a seat ended and before the
/// commit asks for the hold. The answer must be "ended", and the hold must
/// be asked: the row reads both.
struct UnloadedSinceTheSeatEnded {
    inner: Arc<dyn WorkOrderHostFacts>,
    set: Arc<meerkat_mob_mcp::MobMcpState>,
    mob: meerkat_mob::MobHandle,
    hold_asked: std::sync::atomic::AtomicBool,
}

impl UnloadedSinceTheSeatEnded {
    /// Whether the admission of the handle's mob is closed: it runs no
    /// more.
    fn closed(&self) -> bool {
        self.mob.admission_closed().borrow().is_some()
    }
}

#[async_trait::async_trait]
impl WorkOrderHostFacts for UnloadedSinceTheSeatEnded {
    /// The double hands the notice on: Core's default would drop it, and
    /// the host's carrier would not be asked for its pass.
    fn exchange_order_moved(&self, exchange: &WorkExchangeId) {
        self.inner.exchange_order_moved(exchange);
    }

    /// The double changes nothing of this answer and hands the question
    /// on: Core's default would answer "not known" in the host's place.
    async fn sending_half_carried(
        &self,
        exchange: &WorkExchangeId,
        generation: u64,
        order: &meerkat::WorkOrderId,
    ) -> meerkat::WorkOrderCarried {
        self.inner
            .sending_half_carried(exchange, generation, order)
            .await
    }

    async fn member_seat(&self, key: &WorkOwnerKey) -> WorkMemberSeatFact {
        self.inner.member_seat(key).await
    }

    async fn seat_end(&self, key: &WorkOwnerKey, seat: WorkMemberSeat) -> meerkat::WorkSeatEndFact {
        let answer = self.inner.seat_end(key, seat).await;
        assert_eq!(
            answer,
            meerkat::WorkSeatEndFact::Ended,
            "a seat of another incarnation has ended while the handle's mob runs"
        );
        for _ in 0..600 {
            if self.closed() {
                break;
            }
            self.set.unload_idle_mobs_for_tests().await;
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(
            self.closed(),
            "the mob is unloaded as idle within half a minute"
        );
        answer
    }

    async fn offer_apply(&self, key: &WorkOwnerKey) -> WorkOfferApplyFact {
        self.inner.offer_apply(key).await
    }

    async fn exchange_generation(
        &self,
        exchange: &WorkExchangeId,
        usage: meerkat::WorkExchangeUse<'_>,
    ) -> meerkat::WorkExchangeAnswer {
        self.inner.exchange_generation(exchange, usage).await
    }

    fn commit_while_current(
        &self,
        answers: &[WorkOrderHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> meerkat::WorkOrderHoldAnswer {
        self.hold_asked
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.inner.commit_while_current(answers, commit)
    }
}

/// The end of an order whose holder's seat is of an earlier incarnation of
/// its mob stands on the mob that runs: the host says that such a seat has
/// ended only while the mob its handle runs is the one under the id. Where
/// that mob was unloaded between the answer and the hold of the commit,
/// the host read nothing of what stands under the id now. The operator is
/// told to ask again, not that the answer changed, and nothing is written.
///
/// The order is made through a double that stands in for the mob before
/// it was made again ([`BeforeTheMobWasMadeAgain`]). The sever asks the
/// host's own answers over the mob's handle, as the host door does for
/// one request.
#[tokio::test]
async fn a_sever_whose_holders_mob_was_unloaded_since_the_answer_is_told_to_ask_again() {
    let desks = StoredDesks::new();
    let host = desks.launch().await;
    let vault = second_mob(&host, definition("orders-vault")).await;
    seated(&host, &vault, "teller", BTreeMap::new()).await;
    let (handle, service, facts) = graph_of(&host, &vault).await;
    let teller = member_key(&vault, "teller");
    let now = facts
        .member_seat(&teller)
        .await
        .seat()
        .expect("the teller's seat");
    // The seat the teller held in the mob as it was before it was made
    // again: another incarnation.
    let earlier = WorkMemberSeat::new(
        meerkat_core::service::MobIncarnationId::mint(),
        now.member_generation,
    );
    let before: Arc<dyn WorkOrderHostFacts> = Arc::new(BeforeTheMobWasMadeAgain {
        inner: Arc::clone(&facts),
        key: teller.clone(),
        seat: earlier,
    });
    let the_host = || {
        WorkActor::host_principal(WorkOwnerKey::principal("host").expect("the host's key"))
            .expect("the host's actor")
    };
    let admission = |text: &str| meerkat::WorkAdmissionKey::new(text).expect("a key");

    // An item of the vault the host holds, offered to the teller and taken
    // from the earlier seat.
    let created = stdio(
        &host,
        "meta/workgraph/create",
        naming(json!({ "title": "count the vault" }), Some(&vault)),
    )
    .await;
    let created = result(&created);
    let item = created.get("item").unwrap_or(created);
    let item_id: WorkItemId = serde_json::from_value(item["id"].clone()).expect("the item's id");
    let claimed = service
        .claim(ClaimWorkItemRequest {
            id: item_id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: item["revision"].as_u64().expect("the item's revision"),
            owner: WorkOwner::new(WorkOwnerKey::principal("host").expect("the host's key")),
            lease_seconds: None,
            lease_expires_at: None,
        })
        .await
        .expect("the host claims the item");
    let offered = service
        .clone()
        .bound_to(the_host())
        .with_order_host_facts(Arc::clone(&before))
        .offer_order(
            OfferWorkOrderRequest::transfer(
                WorkOrderDesignation::local(teller.clone()),
                item_id,
                claimed.revision,
            ),
            admission("host-offers"),
        )
        .await;
    assert!(
        matches!(offered, Ok(meerkat::WorkOrderOutcome::Committed { .. })),
        "the offer to the earlier seat: {offered:?}"
    );
    let from_the_earlier_seat = service
        .clone()
        .bound_to(WorkActor::mob_member(teller.clone(), earlier).expect("the member's actor"))
        .with_order_host_facts(before);
    let mut pending = meerkat::WorkOrderFilter::default();
    pending.mine = Some(meerkat::WorkOrderRole::Acceptor);
    pending.states = [meerkat::WorkOrderState::Offered].into_iter().collect();
    let (for_the_teller, _) = from_the_earlier_seat
        .orders_page(pending)
        .await
        .expect("the earlier seat's pending orders");
    let order = for_the_teller.first().expect("the offer is pending");
    let accepted = from_the_earlier_seat
        .order_input(
            meerkat::WorkOrderInputRequest::new(
                order.id.clone(),
                order.version,
                meerkat::WorkOrderInput::accept(),
            ),
            admission("teller-accepts"),
        )
        .await;
    assert!(
        matches!(accepted, Ok(meerkat::WorkOrderOutcome::Committed { .. })),
        "the accept from the earlier seat: {accepted:?}"
    );
    let held = from_the_earlier_seat
        .get_order(&order.id)
        .await
        .expect("the accepted order");
    assert_eq!(held.state, meerkat::WorkOrderState::Accepted);

    // The operator's sever, with the host's own answers over the handle
    // the request took: the mob is unloaded after the answer.
    let closing = Arc::new(UnloadedSinceTheSeatEnded {
        inner: facts,
        set: set_of(&host),
        mob: handle,
        hold_asked: std::sync::atomic::AtomicBool::new(false),
    });
    let operator = service
        .clone()
        .with_order_host_facts(Arc::clone(&closing) as Arc<dyn WorkOrderHostFacts>)
        .bound_to(the_host())
        .as_order_operator();
    let code = refusal_code(
        operator
            .order_input(
                meerkat::WorkOrderInputRequest::new(
                    held.id.clone(),
                    held.version,
                    meerkat::WorkOrderInput::sever(),
                ),
                admission("host-severs"),
            )
            .await,
    );
    assert!(
        closing.hold_asked.load(std::sync::atomic::Ordering::SeqCst),
        "the sever reached the hold of the answer that the seat ended"
    );
    assert_eq!(
        code, "authority_not_known",
        "nothing was read of the mob that stands under the id now"
    );
    let still = operator
        .get_order(&held.id)
        .await
        .expect("the operator reads the order");
    assert_eq!(still.state, meerkat::WorkOrderState::Accepted);
    assert_eq!(still.version, held.version, "nothing was written");
    shut_down(&host, &[]).await;
}

/// What the host cannot read is "not known", and decides nothing. The
/// teller's mob is unloaded, and the file it is stored in cannot be read.
/// The clerk's accept of the teller's work is answered "not known, ask
/// again": nothing is written, the order stands offered, and no mob is
/// loaded for the question. Once the file reads again, the same accept,
/// under the same key, is admitted, and the teller's mob is still not
/// loaded.
#[tokio::test]
async fn an_accept_the_host_cannot_read_the_offering_mob_for_is_told_to_ask_again() {
    const BACK: &str = "vault-to-desk";
    let desks = StoredDesks::new();
    let host = desks.launch().await;
    let desk = desks.desk.clone();
    let vault = second_mob(&host, definition("orders-vault")).await;
    seated(&host, &desk, "clerk", BTreeMap::new()).await;
    seated(&host, &vault, "teller", BTreeMap::new()).await;
    let declared = pair_between(1, BACK, &vault, &["teller"], &desk, "clerk");
    let applied = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    result(&applied);
    let offered = desks
        .calls(
            &host,
            &vault,
            "teller",
            "teller-offers",
            "workgraph_order_offer",
            json!({
                "kind": "assign",
                "acceptor": { "kind": "counterpart", "exchange": BACK, "party_ref": "clerk" },
                "subject": { "proposed": { "title": "count the desk" } },
                "input_key": "teller-offers",
            }),
        )
        .await;
    assert!(offered.contains("committed"), "the offer across: {offered}");
    let received = the_order_in(&host, &desk, "clerk", meerkat::WorkOrderState::Offered).await;

    put_to_sleep(&host, &vault).await;
    let file = stored_file_of(&desks.stored, &vault);
    // The stored mob's store is brought to rest and kept, whole, and a
    // store that cannot be read is put in its place, whole.
    let kept = store_taken_whole(&file).await;
    store_put_whole(&file, &a_store_that_cannot_be_read()).await;

    let accept = json!({
        "order_id": received.id,
        "expected_version": received.version,
        "input_key": "clerk-accepts",
    });
    let asked_again = desks
        .calls(
            &host,
            &desk,
            "clerk",
            "accept",
            "workgraph_order_accept",
            accept.clone(),
        )
        .await;
    assert!(
        asked_again.contains("authority_not_known") && asked_again.contains("is_error: true"),
        "the accept while the offering mob cannot be read: {asked_again}"
    );
    let still = the_order_of(&host, &desk, "clerk", &received.id).await;
    assert_eq!(still.state, meerkat::WorkOrderState::Offered);
    assert_eq!(still.version, received.version, "nothing was written");
    assert!(
        matches!(still.subject, meerkat::WorkOrderSubject::Proposed(_)),
        "no item was created: {still:?}"
    );
    assert!(
        not_loaded(&host, &vault).await,
        "the question loaded no mob"
    );

    // The stored mob's store is put back, whole.
    store_put_whole(&file, &kept).await;
    let accepted = desks
        .calls(
            &host,
            &desk,
            "clerk",
            "accept-again",
            "workgraph_order_accept",
            accept,
        )
        .await;
    assert!(
        accepted.contains("committed"),
        "the same accept once the mob can be read: {accepted}"
    );
    assert!(not_loaded(&host, &vault).await, "the accept loaded no mob");
    shut_down(&host, &[]).await;
}

/// The host's own door follows every pair. With an order carried between
/// two mobs, the host door's list that names the pair, asked of the
/// offering mob, holds the sending half as the other side is told it: the
/// offering member by no key of its own. The same list asked of the
/// accepting mob is empty (an order is read where it was sent), and a list
/// that names no pair is the host's own orders, which are none.
#[tokio::test]
async fn the_host_door_lists_the_orders_a_pair_carries_as_the_other_side_is_told_them() {
    let mobs = TwoMobs::seated().await;
    let applied = mobs.apply().await;
    assert_eq!(applied["outcome"], "applied", "{applied}");
    let (sent, _received) = mobs
        .offered_and_carried("count the vault", "liaison-offers")
        .await;

    let page = stdio(&mobs.host, LIST, json!({ "exchange": ACROSS })).await;
    let listed = result(&page)["orders"]
        .as_array()
        .expect("the list answers its orders")
        .clone();
    assert_eq!(
        listed.len(),
        1,
        "the host's door lists the half the pair carries: {page}"
    );
    assert_eq!(listed[0]["id"], json!(sent.id), "{page}");
    let liaison = member_key(&mobs.desk, "liaison");
    assert!(
        !listed[0].to_string().contains(liaison.id.as_str()),
        "the offering member is read by no key of its own: {page}"
    );

    let there = stdio(
        &mobs.host,
        LIST,
        naming(json!({ "exchange": ACROSS }), Some(&mobs.vault)),
    )
    .await;
    assert_eq!(result(&there)["orders"], json!([]), "{there}");
    let own = stdio(&mobs.host, LIST, json!({})).await;
    assert_eq!(result(&own)["orders"], json!([]), "{own}");
}

/// The order `id` of the member `member` of `mob_id`, once it stands in
/// `state`: a fact the host's carrier writes after a commit, waited for
/// half a minute as [`the_order_in`] waits. A row that does not get it
/// prints how the order stands and what the carrier was refused or failed
/// at.
async fn the_order_becomes(
    host: &UnifiedRuntime,
    mob_id: &MobId,
    member: &str,
    id: &meerkat::WorkOrderId,
    state: meerkat::WorkOrderState,
) -> meerkat::WorkOrderRead {
    for _ in 0..600 {
        let order = the_order_of(host, mob_id, member, id).await;
        if order.state == state {
            return order;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let order = the_order_of(host, mob_id, member, id).await;
    panic!(
        "the order {:?} of {member} is {state:?}: not within half a minute; it is {:?} at version {}; the carrier: {:?}",
        order.id,
        order.state,
        order.version,
        host.work_order_host().carrier_notes()
    );
}

/// The reason of the step an order took last, as its reader is shown it.
fn last_reason_of(order: &meerkat::WorkOrderRead) -> Option<meerkat::WorkOrderReason> {
    order
        .decisions
        .last()
        .and_then(|decision| decision.reason.clone())
}

impl TwoMobs {
    /// The liaison asks, through its own tool, to take back the sending half
    /// `sent`, stating `reason` where one is given. Core records the
    /// withdraw of an offer the other side decides as a request that ends
    /// nothing: the tool's answer names that step. The half as the liaison
    /// reads it afterwards.
    async fn the_liaison_asks_back(
        &self,
        sent: &meerkat::WorkOrderRead,
        step: &str,
        reason: Option<Value>,
    ) -> meerkat::WorkOrderRead {
        let mut args = json!({
            "order_id": sent.id,
            "expected_version": sent.version,
            "input_key": step,
        });
        if let Some(reason) = reason {
            args["reason"] = reason;
        }
        let asked = self
            .at_the_desk("liaison", step, "workgraph_order_withdraw", args)
            .await;
        assert!(
            asked.contains("committed") && asked.contains("take_back"),
            "the liaison's withdraw of an offer across is a request: {asked}"
        );
        let asked = the_order_of(&self.host, &self.desk, "liaison", &sent.id).await;
        assert!(asked.take_back_requested(), "{asked:?}");
        asked
    }
}

/// An offer across is decided on the other side, so its offerer asks for
/// it back: the liaison's withdraw of its sending half is a request that ends
/// nothing (while no pass runs, the half stays offered, one version on,
/// and the teller's half is as it was). A pass carries the request: the
/// teller's half, still offered, is withdrawn by its offerer, and the
/// liaison's half is ended by the other side's own withdraw of it. Both read
/// withdrawn; the liaison's half holds its three steps (the offer, the
/// request, the other side's withdrawal) and stands at the third version.
/// The teller has nothing pending, and passes afterwards write nothing.
#[tokio::test]
async fn an_offer_across_that_its_offerer_asks_back_is_withdrawn_on_both_sides() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    let (sent, received) = mobs
        .offered_and_carried("count the vault", "liaison-offers")
        .await;

    mobs.host.work_order_host().hold_the_carrier(true);
    let asked = mobs
        .the_liaison_asks_back(&sent, "liaison-asks-back", None)
        .await;
    assert_eq!(
        (asked.state, asked.version),
        (meerkat::WorkOrderState::Offered, 2),
        "a request ends nothing: {asked:?}"
    );
    let untouched = the_order_of(&mobs.host, &mobs.vault, "teller", &received.id).await;
    assert_eq!(
        (untouched.state, untouched.version),
        (meerkat::WorkOrderState::Offered, received.version),
        "no pass ran: the teller's half is as it was"
    );

    mobs.host.work_order_host().hold_the_carrier(false);
    mobs.host.work_order_host().carry().await;
    let taken = the_order_becomes(
        &mobs.host,
        &mobs.vault,
        "teller",
        &received.id,
        meerkat::WorkOrderState::Withdrawn,
    )
    .await;
    assert_eq!(taken.version, 2, "{taken:?}");
    let back = the_order_becomes(
        &mobs.host,
        &mobs.desk,
        "liaison",
        &sent.id,
        meerkat::WorkOrderState::Withdrawn,
    )
    .await;
    assert_eq!(back.version, 3, "{back:?}");
    assert_eq!(
        back.decisions
            .iter()
            .map(|decision| (decision.step, decision.input))
            .collect::<Vec<_>>(),
        [
            (
                meerkat::WorkOrderStep::Offer,
                meerkat::WorkOrderInputKind::Offer
            ),
            (
                meerkat::WorkOrderStep::TakeBack,
                meerkat::WorkOrderInputKind::TakeBack
            ),
            (
                meerkat::WorkOrderStep::Decision,
                meerkat::WorkOrderInputKind::Withdraw
            ),
        ],
        "the liaison's half: the offer, the request, the other side's withdrawal: {back:?}"
    );

    let pending = mobs
        .at_the_vault("pending", "workgraph_order_pending", json!({}))
        .await;
    assert!(
        !pending.contains(received.id.as_str()),
        "the teller has nothing pending: {pending}"
    );
    for _ in 0..2 {
        mobs.host.work_order_host().carry().await;
    }
    assert_eq!(
        the_order_of(&mobs.host, &mobs.desk, "liaison", &sent.id)
            .await
            .version,
        back.version,
        "nothing more was written to the liaison's half"
    );
    assert_eq!(
        the_order_of(&mobs.host, &mobs.vault, "teller", &received.id)
            .await
            .version,
        taken.version,
        "nor to the teller's"
    );
}

/// The note of a request to take an offer back is its writer's own. Three
/// offers are asked back: with a note alone, with no reason, and with a
/// typed cause and a note. What the teller reads of the withdrawal of its
/// half is the same for the first two (no reason at all, so its read does
/// not tell whether a note exists) and the typed cause alone for the
/// third; no note is in any of the teller's reads, nor in the other side's
/// withdrawal on the liaison's half. The liaison reads its own note on its own
/// request.
#[tokio::test]
async fn the_note_of_a_request_to_take_an_offer_back_stays_with_the_offerer() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    let cases = [
        (
            "with-a-note",
            Some(json!({ "note": "we count it ourselves after all" })),
        ),
        ("with-no-reason", None),
        (
            "with-a-cause",
            Some(json!({ "code": "protocol_unsupported", "note": "ask the night shift instead" })),
        ),
    ];
    let mut told = Vec::new();
    for (case, reason) in cases {
        let (sent, received) = mobs
            .offered_and_carried("count the vault", &format!("liaison-offers-{case}"))
            .await;
        mobs.the_liaison_asks_back(&sent, &format!("liaison-asks-back-{case}"), reason)
            .await;
        let taken = the_order_becomes(
            &mobs.host,
            &mobs.vault,
            "teller",
            &received.id,
            meerkat::WorkOrderState::Withdrawn,
        )
        .await;
        let back = the_order_becomes(
            &mobs.host,
            &mobs.desk,
            "liaison",
            &sent.id,
            meerkat::WorkOrderState::Withdrawn,
        )
        .await;
        assert_eq!(
            last_reason_of(&back),
            None,
            "{case}: the other side's withdrawal of the liaison's half states nothing: {back:?}"
        );
        let read = mobs
            .at_the_vault(
                &format!("teller-reads-{case}"),
                "workgraph_order_get",
                json!({ "order_id": received.id }),
            )
            .await;
        assert!(
            read.contains("withdrawn")
                && !read.contains("we count it ourselves after all")
                && !read.contains("ask the night shift instead"),
            "{case}: the teller's read of the half that was taken back: {read}"
        );
        told.push((last_reason_of(&taken), back));
    }

    assert_eq!(
        told[0].0, None,
        "a request with a note alone tells the other side no reason"
    );
    assert_eq!(
        told[0].0, told[1].0,
        "with a note alone and with no reason at all the other side reads the same"
    );
    assert_eq!(
        told[2].0,
        Some(meerkat::WorkOrderReason::new(
            meerkat::WorkOrderReasonCode::ProtocolUnsupported
        )),
        "a typed cause is told, without its note"
    );
    let own = told[0]
        .1
        .decision(meerkat::WorkOrderStep::TakeBack)
        .and_then(|asked| asked.reason.as_ref())
        .and_then(|reason| reason.note.as_deref());
    assert_eq!(
        own,
        Some("we count it ourselves after all"),
        "the liaison reads its own note on its own request"
    );
}

/// A request to take an offer back ends nothing, and the other side's
/// decision made first counts. The teller accepts its half while no pass
/// runs; the liaison, whose half still reads offered, asks for it back and is
/// answered with a request. The pass then mirrors the accept at the
/// version the liaison's half stands at now: it reads accepted at the third
/// version, with the request left on its record. A second withdraw of
/// that decided half is refused as a mismatch of its state, and nothing is
/// written.
#[tokio::test]
async fn an_accept_made_before_a_request_to_take_the_offer_back_is_mirrored_one_version_on() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    let (sent, received) = mobs
        .offered_and_carried("count the vault", "liaison-offers")
        .await;

    mobs.host.work_order_host().hold_the_carrier(true);
    let accepted = mobs
        .at_the_vault(
            "accept",
            "workgraph_order_accept",
            json!({
                "order_id": received.id,
                "expected_version": received.version,
                "input_key": "teller-accepts",
            }),
        )
        .await;
    assert!(accepted.contains("committed"), "the accept: {accepted}");
    let asked = mobs
        .the_liaison_asks_back(&sent, "liaison-asks-back", None)
        .await;
    assert_eq!(
        (asked.state, asked.version),
        (meerkat::WorkOrderState::Offered, 2),
        "{asked:?}"
    );

    mobs.host.work_order_host().hold_the_carrier(false);
    mobs.host.work_order_host().carry().await;
    let held = the_order_becomes(
        &mobs.host,
        &mobs.desk,
        "liaison",
        &sent.id,
        meerkat::WorkOrderState::Accepted,
    )
    .await;
    assert_eq!(held.version, 3, "{held:?}");
    assert!(
        held.take_back_requested(),
        "the request stays on the record: {held:?}"
    );
    assert_eq!(
        held.decisions.last().map(|decision| decision.input),
        Some(meerkat::WorkOrderInputKind::Accept),
        "{held:?}"
    );
    assert_eq!(
        the_order_of(&mobs.host, &mobs.vault, "teller", &received.id)
            .await
            .state,
        meerkat::WorkOrderState::Accepted,
        "the teller holds the work it accepted"
    );

    let late = mobs
        .at_the_desk(
            "liaison",
            "liaison-asks-back-late",
            "workgraph_order_withdraw",
            json!({
                "order_id": sent.id,
                "expected_version": held.version,
                "input_key": "liaison-asks-back-late",
            }),
        )
        .await;
    assert!(
        late.contains("order_state_mismatch") && late.contains("is_error: true"),
        "a withdraw of a half the other side decided: {late}"
    );
    assert_eq!(
        the_order_of(&mobs.host, &mobs.desk, "liaison", &sent.id)
            .await
            .version,
        held.version,
        "nothing was written"
    );
}

/// Both sides of an offer's stated time, under a pair that discloses the
/// terms (the teller's half states the liaison's time). Asked back and
/// carried before the time, the offer is withdrawn on both sides. Asked
/// back before the time and carried after it, the withdrawal of the
/// teller's half meets an offer that ran out: Core records the expiry
/// there, and the liaison's half reads declined with the code that says so,
/// with the request left on its record.
#[tokio::test]
async fn an_offer_asked_back_is_withdrawn_before_its_stated_time_and_expired_after_it() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;

    // Before the stated time.
    let (offer, _) = offer_across_until("count the vault", "liaison-offers-early", 600);
    let offered = mobs
        .at_the_desk(
            "liaison",
            "liaison-offers-early",
            "workgraph_order_offer",
            offer,
        )
        .await;
    assert!(offered.contains("committed"), "the offer across: {offered}");
    let received = the_order_in(
        &mobs.host,
        &mobs.vault,
        "teller",
        meerkat::WorkOrderState::Offered,
    )
    .await;
    assert!(received.terms.offer_expires_at.is_some(), "{received:?}");
    let sent = the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Offered,
    )
    .await;
    mobs.the_liaison_asks_back(&sent, "liaison-asks-back-early", None)
        .await;
    the_order_becomes(
        &mobs.host,
        &mobs.vault,
        "teller",
        &received.id,
        meerkat::WorkOrderState::Withdrawn,
    )
    .await;
    the_order_becomes(
        &mobs.host,
        &mobs.desk,
        "liaison",
        &sent.id,
        meerkat::WorkOrderState::Withdrawn,
    )
    .await;

    // At or after it.
    let (offer, until) = offer_across_until("count the till", "liaison-offers-late", 8);
    let offered = mobs
        .at_the_desk(
            "liaison",
            "liaison-offers-late",
            "workgraph_order_offer",
            offer,
        )
        .await;
    assert!(offered.contains("committed"), "the offer across: {offered}");
    let received = the_order_in(
        &mobs.host,
        &mobs.vault,
        "teller",
        meerkat::WorkOrderState::Offered,
    )
    .await;
    let sent = the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Offered,
    )
    .await;
    mobs.host.work_order_host().hold_the_carrier(true);
    mobs.the_liaison_asks_back(&sent, "liaison-asks-back-late", None)
        .await;
    past(until).await;
    mobs.host.work_order_host().hold_the_carrier(false);
    mobs.host.work_order_host().carry().await;

    the_order_becomes(
        &mobs.host,
        &mobs.vault,
        "teller",
        &received.id,
        meerkat::WorkOrderState::Expired,
    )
    .await;
    let back = the_order_becomes(
        &mobs.host,
        &mobs.desk,
        "liaison",
        &sent.id,
        meerkat::WorkOrderState::Declined,
    )
    .await;
    assert_eq!(
        last_reason_of(&back).map(|reason| reason.code),
        Some(meerkat::WorkOrderReasonCode::OfferExpired),
        "{back:?}"
    );
    assert_eq!(back.version, 3, "{back:?}");
    assert!(back.take_back_requested(), "{back:?}");
}

/// The sending half's own stated time ends nothing: a sending half is
/// decided on the other side, and under a pair that discloses no terms
/// the teller's half states no time. Asked back before the liaison's time
/// and carried after it, the teller's half is withdrawn as asked and the
/// liaison's half is ended by the other side's own withdraw of it: it reads
/// withdrawn, which is what happened, and not expired.
#[tokio::test]
async fn an_offer_asked_back_after_its_own_time_is_withdrawn_where_no_terms_cross() {
    let mut mobs = TwoMobs::seated().await;
    mobs.declared.push_str("disclose = [\"title\"]\n");
    let applied = mobs.apply().await;
    assert_eq!(applied["outcome"], "applied", "{applied}");
    let (offer, until) = offer_across_until("count the vault", "liaison-offers", 8);
    let offered = mobs
        .at_the_desk("liaison", "liaison-offers", "workgraph_order_offer", offer)
        .await;
    assert!(offered.contains("committed"), "the offer across: {offered}");
    let received = the_order_in(
        &mobs.host,
        &mobs.vault,
        "teller",
        meerkat::WorkOrderState::Offered,
    )
    .await;
    assert_eq!(received.terms.offer_expires_at, None, "{received:?}");
    let sent = the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Offered,
    )
    .await;

    mobs.host.work_order_host().hold_the_carrier(true);
    mobs.the_liaison_asks_back(&sent, "liaison-asks-back", None)
        .await;
    past(until).await;
    mobs.host.work_order_host().hold_the_carrier(false);
    mobs.host.work_order_host().carry().await;

    the_order_becomes(
        &mobs.host,
        &mobs.vault,
        "teller",
        &received.id,
        meerkat::WorkOrderState::Withdrawn,
    )
    .await;
    let back = the_order_becomes(
        &mobs.host,
        &mobs.desk,
        "liaison",
        &sent.id,
        meerkat::WorkOrderState::Withdrawn,
    )
    .await;
    assert_eq!(back.version, 3, "{back:?}");
    assert_eq!(
        back.decisions.last().map(|decision| decision.input),
        Some(meerkat::WorkOrderInputKind::Withdraw),
        "{back:?}"
    );
    assert_eq!(last_reason_of(&back), None, "{back:?}");
}

/// An offer asked back before any pass carried it is offered to nobody:
/// the next pass honours the request at once, the liaison's half reads
/// withdrawn at the third version, and no receiving half is written.
#[tokio::test]
async fn an_offer_asked_back_before_it_was_carried_is_withdrawn_and_offered_to_nobody() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    mobs.host.work_order_host().hold_the_carrier(true);
    let offered = mobs
        .at_the_desk(
            "liaison",
            "liaison-offers",
            "workgraph_order_offer",
            TwoMobs::offer_across("count the vault", "liaison-offers"),
        )
        .await;
    assert!(offered.contains("committed"), "the offer across: {offered}");
    let sent = the_order_in(
        &mobs.host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Offered,
    )
    .await;
    mobs.the_liaison_asks_back(&sent, "liaison-asks-back", None)
        .await;
    assert!(
        mobs.received().await.is_empty(),
        "no pass ran: nothing was carried"
    );

    mobs.host.work_order_host().hold_the_carrier(false);
    mobs.host.work_order_host().carry().await;
    let back = the_order_becomes(
        &mobs.host,
        &mobs.desk,
        "liaison",
        &sent.id,
        meerkat::WorkOrderState::Withdrawn,
    )
    .await;
    assert_eq!(back.version, 3, "{back:?}");
    for _ in 0..2 {
        mobs.host.work_order_host().carry().await;
    }
    assert!(
        mobs.received().await.is_empty(),
        "no receiving half was written"
    );
}

// The row of who the item ledger names as the writer of an order step's
// events: the caller of a door for its own step, a member for its own, and
// no writer for a step the host's carrier makes for the other side of a
// pair.

/// The events of the item ledger of the mob `mob_id`, as the host's door
/// reads them: each as its store recorded it, with its writer where the
/// store recorded one.
async fn item_events_of(host: &UnifiedRuntime, mob_id: &MobId) -> Vec<Value> {
    let read = stdio(
        host,
        "meta/workgraph/events",
        naming(json!({}), Some(mob_id)),
    )
    .await;
    let page = result(&read);
    assert_ne!(
        page["truncated"],
        json!(true),
        "the fixture: one read holds every event of the ledger: {read}"
    );
    page["events"].as_array().expect("the events").clone()
}

/// The events of the read `after` that the earlier read `before` of the
/// same ledger does not hold.
fn written_since(before: &[Value], after: &[Value]) -> Vec<Value> {
    after
        .iter()
        .filter(|event| !before.contains(event))
        .cloned()
        .collect()
}

/// The writer the item ledger names for `event`, where it names one.
fn writer_of(event: &Value) -> Option<&Value> {
    event.get("actor").filter(|actor| !actor.is_null())
}

/// What is wrong with the events `written` of an item ledger by a step the
/// host's carrier made for the other side of a pair (`what`): such a step
/// writes no event of the ledger, and an event one writes names no writer.
fn not_as_a_carried_step_writes(what: &str, written: &[Value]) -> Vec<String> {
    written
        .iter()
        .map(|event| match writer_of(event) {
            Some(writer) => format!(
                "{what} wrote an event of the item ledger that names a writer ({writer}): {event}"
            ),
            None => format!(
                "{what} wrote an event of the item ledger, which names no writer: the row reads \
                 that such a step writes none: {event}"
            ),
        })
        .collect()
}

/// A step the host's carrier makes for the other side of a pair names no
/// writer in the item ledger, and a door caller's own step names the
/// caller. The liaison offers work across, and the carrier offers the
/// receiving half to the teller: that step writes no event of the
/// accepting mob's item ledger. The teller accepts through its own tool,
/// which creates the item in its mob's graph: the ledger names the teller,
/// by its own owner key in its mob, as the writer of each event of that
/// step. The carrier brings the accept back to the
/// sending half: that step writes no event of the offering mob's item
/// ledger. So neither ledger holds an event of a carried step, and an event
/// such a step writes names no writer. Then the liaison offers the host an
/// item it holds, and the host door's caller accepts: the item's claim
/// moves, and each event that step writes names the door's caller as its
/// writer.
#[tokio::test]
async fn a_carried_step_names_no_writer_in_the_item_ledger_and_a_door_callers_own_step_does() {
    let mobs = TwoMobs::seated().await;
    mobs.apply().await;
    let host = &mobs.host;
    let mut wrong = Vec::new();
    let vault_before = item_events_of(host, &mobs.vault).await;

    // The carrier offers the receiving half.
    let (_sent, received) = mobs
        .offered_and_carried("count the vault", "liaison-offers")
        .await;
    let vault_offered = item_events_of(host, &mobs.vault).await;
    wrong.extend(not_as_a_carried_step_writes(
        "the carrier's offer of the receiving half",
        &written_since(&vault_before, &vault_offered),
    ));
    let desk_offered = item_events_of(host, &mobs.desk).await;

    // The teller's own accept, and the accept the carrier brings back.
    let accepted = mobs
        .at_the_vault(
            "accept",
            "workgraph_order_accept",
            json!({
                "order_id": received.id,
                "expected_version": received.version,
                "input_key": "teller-accepts",
            }),
        )
        .await;
    assert!(accepted.contains("committed"), "the accept: {accepted}");
    the_order_in(
        host,
        &mobs.desk,
        "liaison",
        meerkat::WorkOrderState::Accepted,
    )
    .await;
    let vault_accepted = item_events_of(host, &mobs.vault).await;
    let by_the_teller = written_since(&vault_offered, &vault_accepted);
    assert!(
        !by_the_teller.is_empty(),
        "the fixture: the teller's accept creates the item in its mob's graph, which the item \
         ledger records: {vault_accepted:?}"
    );
    let teller_key =
        serde_json::to_value(member_key(&mobs.vault, "teller")).expect("the teller's key in JSON");
    for event in &by_the_teller {
        if writer_of(event) != Some(&teller_key) {
            wrong.push(format!(
                "an event of the accepting mob's item ledger written between the receiving \
                 half's offer and the return of the teller's own accept does not name the \
                 teller, by its own owner key in its mob, as its writer: {event}"
            ));
        }
    }
    let desk_accepted = item_events_of(host, &mobs.desk).await;
    wrong.extend(not_as_a_carried_step_writes(
        "the accept the carrier brought back to the sending half",
        &written_since(&desk_offered, &desk_accepted),
    ));

    // A door caller's own step: the host door accepts an item the liaison
    // offers the host.
    let (_, service, facts) = graph_of(host, &mobs.desk).await;
    let liaison = member_key(&mobs.desk, "liaison");
    let liaison_seat = facts
        .member_seat(&liaison)
        .await
        .seat()
        .expect("the liaison's seat");
    let item = item_held_by(host, "an item the liaison hands the host", liaison.clone()).await;
    let host_key = WorkOwnerKey::principal("host").expect("the host's key");
    let offered = service
        .bound_to(WorkActor::mob_member(liaison, liaison_seat).expect("the member's actor"))
        .with_order_host_facts(facts)
        .offer_order(
            OfferWorkOrderRequest::transfer(
                WorkOrderDesignation::local(host_key.clone()),
                item.0.clone(),
                item.1,
            ),
            meerkat::WorkAdmissionKey::new("liaison-offers-the-host").expect("a key"),
        )
        .await
        .expect("the member's offer to the host is admitted");
    assert!(
        matches!(offered, meerkat::WorkOrderOutcome::Committed { .. }),
        "{offered:?}"
    );
    let pending = stdio(host, PENDING, json!({ "role": "acceptor" })).await;
    let orders = result(&pending)["orders"]
        .as_array()
        .expect("the orders")
        .clone();
    assert_eq!(
        orders.len(),
        1,
        "the fixture: the liaison's offer is pending for the host door's caller: {pending}"
    );
    let desk_handed = item_events_of(host, &mobs.desk).await;
    let accepted = stdio(
        host,
        ACCEPT,
        json!({
            "operation_key": "host-accepts",
            "order_id": orders[0]["id"],
            "expected_version": orders[0]["version"],
        }),
    )
    .await;
    assert_eq!(result(&accepted)["outcome"], "committed", "{accepted}");
    let desk_taken = item_events_of(host, &mobs.desk).await;
    let by_the_door = written_since(&desk_handed, &desk_taken);
    assert!(
        !by_the_door.is_empty(),
        "the fixture: the door's accept moves the item's claim, which the item ledger records: \
         {desk_taken:?}"
    );
    let host_key = serde_json::to_value(&host_key).expect("the host's key in JSON");
    for event in &by_the_door {
        if writer_of(event) != Some(&host_key) {
            wrong.push(format!(
                "an event the host door's own accept wrote does not name the door's caller as \
                 its writer: {event}"
            ));
        }
    }

    shut_down(&mobs.host, &[&mobs.vault]).await;
    assert!(
        wrong.is_empty(),
        "the item ledger does not name the writers of the order steps as it should:\n{}",
        wrong.join("\n")
    );
}

// ---------------------------------------------------------------------------
// An acceptor named by a member's name
// ---------------------------------------------------------------------------

/// A member's name that no member id can spell, as a host that names its
/// members `kind:name` gives one.
const NAMED: &str = "identity:lead-1";

/// The member id the name rule seats [`NAMED`] under
/// ([`meerkat_mob::ids::member_id_for_name`]).
const SEATED_AS: &str = "mk--identity_clead-1";

/// A host whose members' model is `model`, with the member a host names
/// [`NAMED`] seated under [`SEATED_AS`], and with its mob's id.
async fn host_with_a_member_named_by_no_member_id(
    temp: &tempfile::TempDir,
    model: &Arc<StepCaller>,
) -> (UnifiedRuntime, MobId) {
    let (host, mob_id) = host_whose_members_call(temp, model).await;
    assert_eq!(
        meerkat_mob::ids::member_id_for_name(NAMED),
        SEATED_AS,
        "the name rule seats the name under this member id"
    );
    seated(&host, &mob_id, SEATED_AS, BTreeMap::new()).await;
    (host, mob_id)
}

/// The member `member` of the mob `mob_id` has exactly one order still
/// offered to it, stored with the member's own key as its acceptor. The
/// member reads it pending through its own tool and accepts it through its
/// own tool, under steps named after `step`.
async fn the_member_takes_its_one_offer(
    host: &UnifiedRuntime,
    mob_id: &MobId,
    model: &StepCaller,
    member: &str,
    step: &str,
) {
    let offered: Vec<_> = orders_of(host, mob_id, member)
        .await
        .into_iter()
        .filter(|order| order.state == meerkat::WorkOrderState::Offered)
        .collect();
    assert_eq!(
        offered.len(),
        1,
        "one order is offered to {member}: {offered:?}"
    );
    let order = &offered[0];
    assert_eq!(
        order.acceptor.owner_key(),
        Some(&member_key(mob_id, member)),
        "the stored acceptor is the member's own key"
    );
    let order_id = serde_json::to_value(&order.id).expect("the order's id");
    let id_text = order.id.as_str().to_string();

    let pending = the_member_of_calls(
        host,
        mob_id,
        model,
        member,
        &format!("{step}-pending"),
        "workgraph_order_pending",
        json!({}),
    )
    .await;
    assert!(
        pending.contains(&id_text),
        "the member's pending: {pending}"
    );
    let accepted = the_member_of_calls(
        host,
        mob_id,
        model,
        member,
        &format!("{step}-accept"),
        "workgraph_order_accept",
        json!({
            "order_id": order_id,
            "expected_version": order.version,
            "input_key": format!("{step}-accepts"),
        }),
    )
    .await;
    assert!(accepted.contains("committed"), "the accept: {accepted}");
    let accepted_now = orders_of(host, mob_id, member)
        .await
        .into_iter()
        .any(|now| now.id.as_str() == id_text && now.state == meerkat::WorkOrderState::Accepted);
    assert!(accepted_now, "the order is accepted");
}

/// The host door offers work to a member by its name where the name is no
/// member id: the door reads the name by the name rule, so the offer is
/// admitted, the order is stored with the member's own key as its acceptor,
/// and the member finds it pending and accepts it through its own tools.
/// Two shapes of such a name: one with a colon, and one with a leading
/// digit and a dot.
#[tokio::test]
async fn the_host_door_offers_work_to_a_member_by_a_name_that_is_no_member_id() {
    const NAMED_TOO: &str = "2nd.shift";
    let temp = tempfile::tempdir().expect("a state directory");
    let model = Arc::new(StepCaller::default());
    let (host, mob_id) = host_with_a_member_named_by_no_member_id(&temp, &model).await;
    let seated_too = meerkat_mob::ids::member_id_for_name(NAMED_TOO).into_owned();
    assert_ne!(seated_too, NAMED_TOO, "the name is no member id");
    seated(&host, &mob_id, &seated_too, BTreeMap::new()).await;

    for (step, name, seated_as) in [
        ("colon", NAMED, SEATED_AS),
        ("digit-and-dot", NAMED_TOO, seated_too.as_str()),
    ] {
        let item = item_the_host_holds(&host, "an item the host hands on").await;
        let offered = stdio(
            &host,
            OFFER,
            offer_to(name, &item, &format!("host-offers-{step}")),
        )
        .await;
        assert_eq!(result(&offered)["outcome"], "committed", "{offered}");
        the_member_takes_its_one_offer(&host, &mob_id, &model, seated_as, step).await;
    }
}

/// A member offers work to a colleague through its own tool by a key that
/// carries the colleague's name where the name is no member id: the key is
/// made the colleague's own before the offer is pinned, so the offer is
/// admitted, the order is stored with the colleague's own key as its
/// acceptor, and the colleague finds it pending and accepts it. The
/// arguments are an agent's own: the name inside a local key of the mob's
/// agent form, and an assignment of proposed work.
#[tokio::test]
async fn a_member_offers_work_to_a_colleague_by_a_name_that_is_no_member_id() {
    let temp = tempfile::tempdir().expect("a state directory");
    let model = Arc::new(StepCaller::default());
    let (host, mob_id) = host_with_a_member_named_by_no_member_id(&temp, &model).await;
    seated(&host, &mob_id, "liaison", BTreeMap::new()).await;

    let offered = the_member_calls(
        &host,
        &model,
        "liaison",
        "offer-by-name",
        "workgraph_order_offer",
        json!({
            "acceptor": {
                "key": {
                    "id": format!("mob/{}/agent/{NAMED}", mob_id.as_str()),
                    "kind": "agent",
                },
                "kind": "local",
            },
            "input_key": "liaison-offers-by-name",
            "kind": "assign",
            "subject": {
                "proposed": {
                    "description": "count what the shelves hold",
                    "title": "a stock count",
                },
            },
        }),
    )
    .await;
    assert!(offered.contains("committed"), "the offer: {offered}");
    the_member_takes_its_one_offer(&host, &mob_id, &model, SEATED_AS, "tool").await;
}

/// The member id of such a name is admitted as it was before a name was
/// read: at the host door as the member form's name, and at a member's
/// tool inside the key.
#[tokio::test]
async fn an_offer_by_the_member_id_of_a_name_is_admitted_at_the_door_and_at_a_members_tool() {
    let temp = tempfile::tempdir().expect("a state directory");
    let model = Arc::new(StepCaller::default());
    let (host, mob_id) = host_with_a_member_named_by_no_member_id(&temp, &model).await;

    let from_the_host = item_the_host_holds(&host, "an item the host hands on").await;
    let offered = stdio(
        &host,
        OFFER,
        offer_to(SEATED_AS, &from_the_host, "host-offers-by-id"),
    )
    .await;
    assert_eq!(result(&offered)["outcome"], "committed", "{offered}");
    the_member_takes_its_one_offer(&host, &mob_id, &model, SEATED_AS, "door").await;

    seated(&host, &mob_id, "liaison", BTreeMap::new()).await;
    let from_the_liaison = item_held_by(
        &host,
        "an item the liaison hands on",
        member_key(&mob_id, "liaison"),
    )
    .await;
    let offered = the_member_calls(
        &host,
        &model,
        "liaison",
        "offer-by-id",
        "workgraph_order_offer",
        tool_offer(
            &mob_id,
            SEATED_AS,
            &from_the_liaison,
            "liaison-offers-by-id",
        ),
    )
    .await;
    assert!(offered.contains("committed"), "the offer: {offered}");
    the_member_takes_its_one_offer(&host, &mob_id, &model, SEATED_AS, "tool").await;
}

/// A name no member holds is refused as before, whatever it spells. At the
/// host door a name with a colon, and the member id such a name would be
/// seated under, get the answer a plain name gets, in every byte; at a
/// member's tool each gets the one refusal. Nothing is written.
#[tokio::test]
async fn an_offer_to_a_name_no_member_holds_is_refused_as_before_and_writes_nothing() {
    let temp = tempfile::tempdir().expect("a state directory");
    let model = Arc::new(StepCaller::default());
    let (host, mob_id) = host_with_a_member_named_by_no_member_id(&temp, &model).await;
    let nobodies = [
        ("a-name", "identity:nobody"),
        ("a-member-id", "mk--identity_cnobody"),
    ];

    let item = item_the_host_holds(&host, "an item for nobody").await;
    let plain = stdio(&host, OFFER, offer_to("ghost", &item, "offer-ghost")).await;
    let plain = error(&plain).clone();
    assert_eq!(plain["code"], -32061, "{plain}");
    assert_eq!(plain["data"]["kind"], "authority_not_live", "{plain}");
    for (step, nobody) in nobodies {
        let refused = stdio(&host, OFFER, offer_to(nobody, &item, step)).await;
        assert_eq!(
            error(&refused),
            &plain,
            "{nobody} is answered as a plain name no member holds is"
        );
    }
    assert!(
        offered_by_the_host(&host).await.is_empty(),
        "a refused offer writes nothing"
    );

    seated(&host, &mob_id, "liaison", BTreeMap::new()).await;
    let held = item_held_by(
        &host,
        "an item the liaison would hand on",
        member_key(&mob_id, "liaison"),
    )
    .await;
    for (step, nobody) in nobodies {
        let refused = the_member_calls(
            &host,
            &model,
            "liaison",
            step,
            "workgraph_order_offer",
            tool_offer(&mob_id, nobody, &held, step),
        )
        .await;
        assert!(
            refused.contains("authority_not_live") && refused.contains("is_error: true"),
            "the offer to {nobody}: {refused}"
        );
    }
    assert!(
        orders_of(&host, &mob_id, "liaison").await.is_empty(),
        "a refused offer writes nothing"
    );
    assert!(
        orders_of(&host, &mob_id, SEATED_AS).await.is_empty(),
        "nothing was offered to the seated member"
    );
}

/// A member id in the reserved form that the name rule does not write is
/// read as written, at the door and at a member's tool: `mk--desk-7` spells
/// the name `desk-7`, which is its own member id, so no name is seated
/// under it by the rule. It names the member seated under it, and is not
/// taken for the name it spells.
#[tokio::test]
async fn a_member_id_in_the_reserved_form_is_read_as_written_at_the_door_and_at_a_members_tool() {
    const LITERAL: &str = "mk--desk-7";
    let temp = tempfile::tempdir().expect("a state directory");
    let model = Arc::new(StepCaller::default());
    let (host, mob_id) = host_whose_members_call(&temp, &model).await;
    assert_ne!(
        meerkat_mob::ids::member_id_for_name(&meerkat_mob::ids::name_for_member_id(LITERAL)),
        LITERAL,
        "the name rule does not write this member id"
    );
    seated(&host, &mob_id, LITERAL, BTreeMap::new()).await;
    seated(&host, &mob_id, "liaison", BTreeMap::new()).await;

    let from_the_host = item_the_host_holds(&host, "an item the host hands on").await;
    let offered = stdio(
        &host,
        OFFER,
        offer_to(LITERAL, &from_the_host, "host-offers"),
    )
    .await;
    assert_eq!(result(&offered)["outcome"], "committed", "{offered}");

    let from_the_liaison = item_held_by(
        &host,
        "an item the liaison hands on",
        member_key(&mob_id, "liaison"),
    )
    .await;
    let offered = the_member_calls(
        &host,
        &model,
        "liaison",
        "offer",
        "workgraph_order_offer",
        tool_offer(&mob_id, LITERAL, &from_the_liaison, "liaison-offers"),
    )
    .await;
    assert!(offered.contains("committed"), "the offer: {offered}");

    let received = offered_to(&host, &mob_id, LITERAL).await;
    assert_eq!(
        received.len(),
        2,
        "both offers stand with the member seated under the id: {received:?}"
    );
}

/// A name that begins with the marker is read as a member id, at the door
/// and at a member's tool. A member a host named `mk--night` is seated
/// under the id the name rule gives that name, which is another string: so
/// its name does not reach it, and its member id does. That is how such a
/// member was reached before a name was read, and it stays.
#[tokio::test]
async fn a_name_that_begins_with_the_marker_is_read_as_a_member_id_at_the_door_and_at_a_members_tool()
 {
    const NAME: &str = "mk--night";
    let temp = tempfile::tempdir().expect("a state directory");
    let model = Arc::new(StepCaller::default());
    let (host, mob_id) = host_whose_members_call(&temp, &model).await;
    let seated_as = meerkat_mob::ids::member_id_for_name(NAME).into_owned();
    assert_ne!(
        seated_as, NAME,
        "the name rule seats a name in the reserved form under another id"
    );
    seated(&host, &mob_id, &seated_as, BTreeMap::new()).await;
    seated(&host, &mob_id, "liaison", BTreeMap::new()).await;
    let from_the_host = item_the_host_holds(&host, "an item the host hands on").await;
    let from_the_liaison = item_held_by(
        &host,
        "an item the liaison hands on",
        member_key(&mob_id, "liaison"),
    )
    .await;

    // By the name: it is read as a member id, which no member is seated
    // under.
    let refused = stdio(
        &host,
        OFFER,
        offer_to(NAME, &from_the_host, "host-offers-by-name"),
    )
    .await;
    assert_eq!(
        error(&refused)["data"]["kind"],
        "authority_not_live",
        "{refused}"
    );
    let refused = the_member_calls(
        &host,
        &model,
        "liaison",
        "offer-by-name",
        "workgraph_order_offer",
        tool_offer(&mob_id, NAME, &from_the_liaison, "liaison-offers-by-name"),
    )
    .await;
    assert!(
        refused.contains("authority_not_live") && refused.contains("is_error: true"),
        "the offer by the name: {refused}"
    );
    assert!(
        orders_of(&host, &mob_id, &seated_as).await.is_empty(),
        "nothing was offered to the member by its name"
    );

    // By the member id: admitted.
    let offered = stdio(
        &host,
        OFFER,
        offer_to(&seated_as, &from_the_host, "host-offers-by-id"),
    )
    .await;
    assert_eq!(result(&offered)["outcome"], "committed", "{offered}");
    let offered = the_member_calls(
        &host,
        &model,
        "liaison",
        "offer-by-id",
        "workgraph_order_offer",
        tool_offer(
            &mob_id,
            &seated_as,
            &from_the_liaison,
            "liaison-offers-by-id",
        ),
    )
    .await;
    assert!(offered.contains("committed"), "the offer: {offered}");
    let received = offered_to(&host, &mob_id, &seated_as).await;
    assert_eq!(
        received.len(),
        2,
        "both offers by the member id stand with the member: {received:?}"
    );
}

/// A member of a mob the host composes beside its launch mob offers work to
/// a colleague of its own mob by a key that carries the colleague's name:
/// its tools name the acceptor by member id as the tools of a member of the
/// launch mob do, so the offer is admitted, stored under the colleague's
/// own key, found pending and accepted.
#[tokio::test]
async fn a_member_of_a_mob_beside_the_launch_mob_offers_work_to_a_colleague_by_its_name() {
    let temp = tempfile::tempdir().expect("a state directory");
    let model = Arc::new(StepCaller::default());
    let (host, _launch_mob) = host_whose_members_call(&temp, &model).await;
    let vault = second_mob(&host, definition("orders-vault")).await;
    seated(&host, &vault, "teller", BTreeMap::new()).await;
    seated(&host, &vault, SEATED_AS, BTreeMap::new()).await;

    let offered = the_member_of_calls(
        &host,
        &vault,
        &model,
        "teller",
        "offer-by-name",
        "workgraph_order_offer",
        json!({
            "acceptor": {
                "key": {
                    "id": format!("mob/{}/agent/{NAMED}", vault.as_str()),
                    "kind": "agent",
                },
                "kind": "local",
            },
            "input_key": "teller-offers-by-name",
            "kind": "assign",
            "subject": {
                "proposed": {
                    "description": "count what the vault holds",
                    "title": "a vault count",
                },
            },
        }),
    )
    .await;
    assert!(offered.contains("committed"), "the offer: {offered}");
    the_member_takes_its_one_offer(&host, &vault, &model, SEATED_AS, "vault").await;
    shut_down(&host, &[&vault]).await;
}

/// A member private to a person is no party of an order when it is offered
/// by its name, as when it is offered by its member id. The acceptor is
/// named by member id BEFORE the door's check of a private acceptor and
/// before the host answers for the member's seat, so the name meets the
/// checks its member id meets. At the host door, whose caller is shown
/// every member, the name gets the refusal the member id gets, in every
/// byte; at a member's tool each is refused as a name no member holds is.
/// Nothing is written.
#[tokio::test]
async fn a_member_private_to_a_person_offered_by_its_name_is_refused_as_by_its_member_id() {
    let temp = tempfile::tempdir().expect("a state directory");
    let model = Arc::new(StepCaller::default());
    let (host, mob_id) = host_with_a_member_named_by_no_member_id(&temp, &model).await;
    seated(&host, &mob_id, "liaison", BTreeMap::new()).await;
    // The member is read as private to a person in the seat it holds.
    crate::workgraph_admission::read_a_member_as_private_in_tests(&mob_id, SEATED_AS, true);

    let item = item_the_host_holds(&host, "an item the host would hand on").await;
    let by_id = stdio(
        &host,
        OFFER,
        offer_to(SEATED_AS, &item, "host-offers-by-id"),
    )
    .await;
    let by_id = error(&by_id).clone();
    assert_eq!(by_id["code"], -32602, "{by_id}");
    assert!(
        by_id["message"]
            .as_str()
            .is_some_and(|message| message.contains("private to a person")),
        "the host's own door is told that the member is private: {by_id}"
    );
    let by_name = stdio(&host, OFFER, offer_to(NAMED, &item, "host-offers-by-name")).await;
    assert_eq!(
        error(&by_name),
        &by_id,
        "the name is refused as the member id is"
    );
    for (key, address) in [
        (
            "private-id",
            json!({"kind":"member_id", "member_id":SEATED_AS}),
        ),
        ("private-name", json!({"kind":"identity", "identity":NAMED})),
    ] {
        let mut params = offer_to(SEATED_AS, &item, key);
        params["acceptor"] = address.clone();
        let refused = stdio(&host, OFFER, params).await;
        assert_eq!(error(&refused), &by_id, "{refused}");
        let refused = the_member_calls(
            &host,
            &model,
            "liaison",
            key,
            "workgraph_order_offer",
            proposed_work_for(address, key),
        )
        .await;
        assert!(
            refused.contains("authority_not_live") && refused.contains("is_error: true"),
            "{refused}"
        );
    }
    assert!(
        offered_by_the_host(&host).await.is_empty(),
        "a refused offer writes nothing"
    );

    let held = item_held_by(
        &host,
        "an item the liaison would hand on",
        member_key(&mob_id, "liaison"),
    )
    .await;
    for (step, named) in [("by-id", SEATED_AS), ("by-name", NAMED)] {
        let refused = the_member_calls(
            &host,
            &model,
            "liaison",
            step,
            "workgraph_order_offer",
            tool_offer(&mob_id, named, &held, step),
        )
        .await;
        assert!(
            refused.contains("authority_not_live") && refused.contains("is_error: true"),
            "the offer to {named}: {refused}"
        );
    }
    assert!(
        orders_of(&host, &mob_id, "liaison").await.is_empty(),
        "a refused offer writes nothing"
    );
    crate::workgraph_admission::read_a_member_as_private_in_tests(&mob_id, SEATED_AS, false);
}

/// The host door reads a name in Core's own designation as it reads one in
/// the member form: a local key that carries the member's name is the
/// member's own key before the door's checks and before Core pins it.
#[tokio::test]
async fn the_host_door_reads_a_name_in_cores_own_designation_as_in_the_member_form() {
    let temp = tempfile::tempdir().expect("a state directory");
    let model = Arc::new(StepCaller::default());
    let (host, mob_id) = host_with_a_member_named_by_no_member_id(&temp, &model).await;
    let item = item_the_host_holds(&host, "an item the host hands on").await;

    let mut offer = offer_to(NAMED, &item, "host-offers-by-a-key-with-the-name");
    offer["acceptor"] =
        serde_json::to_value(WorkOrderDesignation::local(member_key(&mob_id, NAMED)))
            .expect("the designation in JSON");
    let offered = stdio(&host, OFFER, offer).await;
    assert_eq!(result(&offered)["outcome"], "committed", "{offered}");
    the_member_takes_its_one_offer(&host, &mob_id, &model, SEATED_AS, "door").await;
}

// The rows below read the cure's own functions.

/// The one reading of the member an acceptor names
/// ([`crate::member_comms_id::work_order_acceptor_member_id`]): a name is
/// read by the name rule, and a string in the reserved member id form is
/// read as written, whether the rule writes it or not.
#[test]
fn the_acceptors_member_id_is_a_name_by_the_name_rule_and_a_member_id_as_written() {
    use crate::member_comms_id::work_order_acceptor_member_id as read;
    use meerkat_mob::ids::member_id_for_name;

    // A name that is a member id names itself.
    assert_eq!(read("clerk"), "clerk");
    // A name that is no member id names the id the name rule seats it under.
    assert_eq!(read(NAMED), SEATED_AS);
    assert_eq!(read("team.alice"), member_id_for_name("team.alice"));
    assert_ne!(read("team.alice"), "team.alice");
    // A member id the rule writes is read as written: never encoded again.
    assert_eq!(read(SEATED_AS), SEATED_AS);
    // A member id in the reserved form that the rule does not write is read
    // as written too: neither taken for the name it spells nor encoded.
    assert_eq!(read("mk--desk-7"), "mk--desk-7");
    assert_eq!(read("mk--desk_7"), "mk--desk_7");
    // So is a name that begins with the marker: it is read as a member id,
    // not as the name of the member the rule seats under another id.
    assert_eq!(read("mk--night"), "mk--night");
    assert_ne!(read("mk--night"), member_id_for_name("mk--night"));
    // A generated runtime alias is a name, which no member is seated under:
    // it is not read as the identity it was generated for.
    assert_eq!(
        read("rt:review:singleton:3"),
        member_id_for_name("rt:review:singleton:3")
    );
    assert_ne!(
        read("rt:review:singleton:3"),
        member_id_for_name("review:singleton")
    );
}

/// What the door and a member's offer tool do to an acceptor before Core
/// reads it ([`crate::rpc::work_order_methods::acceptor_by_member_id`]):
/// a local agent key that names a member is written with the member id,
/// and nothing else is touched. Two spellings name a member: a key of the
/// mob's agent form whose member part is a name, in the mob the key names,
/// and an agent key that holds a name alone, in the mob of the surface.
#[test]
fn the_acceptors_member_id_is_written_into_an_agent_key_that_names_a_member_and_nowhere_else() {
    use crate::rpc::work_order_methods::acceptor_by_member_id;
    let mob = MobId::from("orders");
    let named = |acceptor: &Value| acceptor_by_member_id(Some(&mob), acceptor);
    let local = |key: WorkOwnerKey| {
        serde_json::to_value(WorkOrderDesignation::local(key)).expect("the designation in JSON")
    };
    let alone = |id: &str| local(WorkOwnerKey::agent(id).expect("an agent key"));

    assert_eq!(
        named(&local(member_key(&mob, NAMED))),
        Some(local(member_key(&mob, SEATED_AS))),
        "a key that carries the name is the member's own key"
    );
    // A member's key keeps its mob, whatever the surface's.
    let vault = MobId::from("orders-vault");
    assert_eq!(
        named(&local(member_key(&vault, NAMED))),
        Some(local(member_key(&vault, SEATED_AS))),
        "a member's key of another mob names a member of that mob"
    );
    // An agent key that holds a name alone is the key of the member of the
    // surface's mob that its id names: a name by the name rule, and a text
    // in the reserved member id form as a member id as written.
    for (held, seated_as) in [
        (NAMED, SEATED_AS),
        (SEATED_AS, SEATED_AS),
        ("clerk", "clerk"),
        ("mk--desk-7", "mk--desk-7"),
    ] {
        assert_eq!(
            named(&alone(held)),
            Some(local(member_key(&mob, seated_as))),
            "an agent key that holds {held} alone"
        );
    }
    // A surface that states no mob reads a member's key, which names its
    // own mob, and leaves an agent key that holds a name alone as written.
    assert_eq!(
        acceptor_by_member_id(None, &local(member_key(&mob, NAMED))),
        Some(local(member_key(&mob, SEATED_AS)))
    );
    assert_eq!(acceptor_by_member_id(None, &alone(NAMED)), None);
    // Nothing changes where the key holds a member id, a principal, a key
    // of another kind or an agent key whose id forms no member key, where
    // the acceptor is another kind of party, and where it is no designation.
    for unchanged in [
        local(member_key(&mob, SEATED_AS)),
        local(member_key(&mob, "clerk")),
        local(member_key(&mob, "mk--desk-7")),
        local(WorkOwnerKey::principal("host").expect("a principal's key")),
        local(WorkOwnerKey::principal(NAMED).expect("a principal's key")),
        local(WorkOwnerKey::label(NAMED).expect("a label's key")),
        alone("teams/night"),
        alone("mob/orders"),
        json!({ "kind": "counterpart", "exchange": "pair-1", "party_ref": NAMED }),
        json!({ "kind": "member", "member": NAMED }),
        json!(NAMED),
        Value::Null,
    ] {
        assert_eq!(named(&unchanged), None, "{unchanged}");
    }
}

// ---------------------------------------------------------------------------
// An acceptor named by an agent key that holds a name alone
// ---------------------------------------------------------------------------

/// Core's local designation of an owner by an agent key that holds `name`
/// alone: no mob and no `/agent/` before it. It is what a member writes as
/// the owner of an item it claims as itself, and it is no member's own key:
/// Core pins such an acceptor as it is named, with no seat, and no caller
/// can act as it.
fn by_an_agent_key_that_holds(name: &str) -> Value {
    json!({ "kind": "local", "key": { "kind": "agent", "id": name } })
}

/// The arguments of an agent's own offer of proposed work to `acceptor`,
/// under `key`.
fn proposed_work_for(acceptor: Value, key: &str) -> Value {
    json!({
        "acceptor": acceptor,
        "input_key": key,
        "kind": "assign",
        "subject": {
            "proposed": {
                "description": "count what the shelves hold",
                "title": "a stock count",
            },
        },
    })
}

#[tokio::test]
async fn member_address_is_one_object_and_never_a_profile_or_caller_supplied_mob() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, _) = host(&temp).await;
    let item = item_the_host_holds(&host, "a check").await;
    for bad in [
        json!(["member", NAMED]),
        json!({"kind":"member", "member":NAMED, "mob_id":"other"}),
        json!({"kind":"member", "member":NAMED, "profile":"tester"}),
        json!({"kind":"member", "member":"ops:\ntester"}),
        json!({"kind":"member", "member":"mob/other/agent/user"}),
        json!(["member_id", SEATED_AS]),
        json!(["identity", NAMED]),
        json!({"kind":"member_id", "member_id":NAMED}),
        json!({"kind":"member_id", "member_id":SEATED_AS, "identity":NAMED}),
        json!({"kind":"identity", "identity":NAMED, "mob_id":"other"}),
        json!({"kind":"identity", "identity":"ops:\ntester"}),
        json!({"kind":"identity", "identity":"mob/other/agent/user"}),
    ] {
        let mut offer = offer_to(NAMED, &item, "invalid");
        offer["acceptor"] = bad.clone();
        let refused = stdio(&host, OFFER, offer).await;
        assert_eq!(error(&refused)["code"], -32602, "{bad}: {refused}");
    }
    assert!(offered_by_the_host(&host).await.is_empty());
}

/// The roster id of one member is the durable name of another. Give both
/// the very same text through each entry point and check who can accept.
#[tokio::test]
async fn one_text_addresses_distinct_seats_by_member_id_and_identity_on_tool_and_rpc() {
    let temp = tempfile::tempdir().expect("a state directory");
    let model = Arc::new(StepCaller::default());
    let (host, mob) = host_whose_members_call(&temp, &model).await;
    let first = meerkat_mob::ids::member_id_for_name("team:alice");
    let second = meerkat_mob::ids::member_id_for_name(&first);
    assert_eq!(first, "mk--team_calice");
    assert_eq!(second, "mk--mk--team__calice");
    for name in ["liaison", first.as_ref(), second.as_ref()] {
        seated(&host, &mob, name, BTreeMap::new()).await;
    }
    let ambiguous = the_member_calls(
        &host,
        &model,
        "liaison",
        "rpc-only-form",
        "workgraph_order_offer",
        proposed_work_for(json!({"kind":"member", "member":first}), "ambiguous"),
    )
    .await;
    assert!(ambiguous.contains("is_error: true"), "{ambiguous}");
    assert!(orders_of(&host, &mob, "liaison").await.is_empty());

    for (step, address, target, other) in [
        (
            "roster",
            json!({"kind":"member_id", "member_id":first}),
            first.as_ref(),
            second.as_ref(),
        ),
        (
            "durable",
            json!({"kind":"identity", "identity":first}),
            second.as_ref(),
            first.as_ref(),
        ),
    ] {
        let other_count = orders_of(&host, &mob, other).await.len();
        let offered = the_member_calls(
            &host,
            &model,
            "liaison",
            &format!("{step}-offer"),
            "workgraph_order_offer",
            proposed_work_for(address.clone(), step),
        )
        .await;
        assert!(offered.contains("committed"), "{offered}");
        the_member_takes_its_one_offer(&host, &mob, &model, target, &format!("{step}-tool")).await;

        let item = item_the_host_holds(&host, step).await;
        let mut params = offer_to(&first, &item, &format!("{step}-rpc"));
        params["acceptor"] = address;
        let offered = stdio(&host, OFFER, params).await;
        assert_eq!(result(&offered)["outcome"], "committed", "{offered}");
        the_member_takes_its_one_offer(&host, &mob, &model, target, &format!("{step}-rpc")).await;
        assert_eq!(orders_of(&host, &mob, other).await.len(), other_count);
    }
}

/// A member can address a colleague by the same name as the RPC door.
/// In the hosted mob the launch mob already has a member by that name.
/// A refusal leaves the same input key available once the colleague is seated.
#[tokio::test]
async fn a_member_offers_work_by_member_name_in_its_own_mob_after_a_refusal() {
    let name = "team:alice";
    let member_id = meerkat_mob::ids::member_id_for_name(name);
    assert_eq!(member_id, "mk--team_calice");
    let temp = tempfile::tempdir().expect("a state directory");
    let model = Arc::new(StepCaller::default());
    let (host, launch) = host_whose_members_call(&temp, &model).await;
    let vault = second_mob(&host, definition("orders-vault")).await;
    for (mob, step) in [(&launch, "launch"), (&vault, "hosted")] {
        seated(&host, mob, "liaison", BTreeMap::new()).await;
        let offer = proposed_work_for(
            json!({ "kind": "identity", "identity": name }),
            "offer-by-member-name",
        );
        let refused = the_member_of_calls(
            &host,
            mob,
            &model,
            "liaison",
            &format!("{step}-absent"),
            "workgraph_order_offer",
            offer.clone(),
        )
        .await;
        assert!(
            refused.contains("authority_not_live") && refused.contains("is_error: true"),
            "{refused}"
        );
        assert!(orders_of(&host, mob, "liaison").await.is_empty());

        seated(&host, mob, member_id.as_ref(), BTreeMap::new()).await;
        let mut malformed = offer.clone();
        malformed["acceptor"]["mob_id"] = json!(launch.as_str());
        let rejected = the_member_of_calls(
            &host,
            mob,
            &model,
            "liaison",
            &format!("{step}-override"),
            "workgraph_order_offer",
            malformed,
        )
        .await;
        assert!(
            rejected.contains("is_error: true") && !rejected.contains("authority_not_live"),
            "{rejected}"
        );
        assert!(orders_of(&host, mob, "liaison").await.is_empty());

        let offered = the_member_of_calls(
            &host,
            mob,
            &model,
            "liaison",
            &format!("{step}-seated"),
            "workgraph_order_offer",
            offer,
        )
        .await;
        assert!(offered.contains("committed"), "{offered}");
        the_member_takes_its_one_offer(&host, mob, &model, member_id.as_ref(), step).await;
    }
    shut_down(&host, &[&vault]).await;
}

/// The host door reads an agent key that holds a name alone as the member
/// of its mob that the name names: the offer is admitted, the order is
/// stored with the member's own key as its acceptor, and the member finds
/// it pending and accepts it through its own tools. Three spellings of the
/// key's id: a name that is no member id, the member id such a name is
/// seated under, and a name that is its own member id.
#[tokio::test]
async fn the_host_door_reads_an_agent_key_that_holds_a_name_alone_as_the_member_it_names() {
    let temp = tempfile::tempdir().expect("a state directory");
    let model = Arc::new(StepCaller::default());
    let (host, mob_id) = host_with_a_member_named_by_no_member_id(&temp, &model).await;
    seated(&host, &mob_id, "clerk", BTreeMap::new()).await;

    for (step, written, seated_as) in [
        ("a-name", NAMED, SEATED_AS),
        ("its-member-id", SEATED_AS, SEATED_AS),
        ("a-plain-name", "clerk", "clerk"),
    ] {
        let item = item_the_host_holds(&host, "an item the host hands on").await;
        let mut offer = offer_to(written, &item, &format!("host-offers-by-a-key-{step}"));
        offer["acceptor"] = by_an_agent_key_that_holds(written);
        let offered = stdio(&host, OFFER, offer).await;
        assert_eq!(result(&offered)["outcome"], "committed", "{offered}");
        the_member_takes_its_one_offer(&host, &mob_id, &model, seated_as, step).await;
    }
}

/// A member offers work to a colleague through its own tool by an agent key
/// that holds the colleague's name alone: the key is made the colleague's
/// own before the offer is pinned, as a key of the mob's agent form that
/// carries the name is. The offer is admitted, the order is stored with the
/// colleague's own key as its acceptor, and the colleague finds it pending
/// and accepts it.
#[tokio::test]
async fn a_member_offers_work_to_a_colleague_by_an_agent_key_that_holds_its_name_alone() {
    let temp = tempfile::tempdir().expect("a state directory");
    let model = Arc::new(StepCaller::default());
    let (host, mob_id) = host_with_a_member_named_by_no_member_id(&temp, &model).await;
    seated(&host, &mob_id, "liaison", BTreeMap::new()).await;

    let offered = the_member_calls(
        &host,
        &model,
        "liaison",
        "offer-by-a-key",
        "workgraph_order_offer",
        proposed_work_for(by_an_agent_key_that_holds(NAMED), "liaison-offers-by-a-key"),
    )
    .await;
    assert!(offered.contains("committed"), "the offer: {offered}");
    the_member_takes_its_one_offer(&host, &mob_id, &model, SEATED_AS, "tool").await;
}

/// The same in a mob the host composes beside its launch mob. The key names
/// no mob, and a member's own tool reads it in the member's own mob: the
/// colleague of that mob takes the offer, and a member of the launch mob
/// that is seated under the same member id is offered nothing.
#[tokio::test]
async fn a_member_of_a_mob_beside_the_launch_mob_names_a_colleague_of_its_own_mob_by_such_a_key() {
    let temp = tempfile::tempdir().expect("a state directory");
    let model = Arc::new(StepCaller::default());
    let (host, launch_mob) = host_with_a_member_named_by_no_member_id(&temp, &model).await;
    let vault = second_mob(&host, definition("orders-vault")).await;
    seated(&host, &vault, "teller", BTreeMap::new()).await;
    seated(&host, &vault, SEATED_AS, BTreeMap::new()).await;

    let offered = the_member_of_calls(
        &host,
        &vault,
        &model,
        "teller",
        "offer-by-a-key",
        "workgraph_order_offer",
        proposed_work_for(by_an_agent_key_that_holds(NAMED), "teller-offers-by-a-key"),
    )
    .await;
    assert!(offered.contains("committed"), "the offer: {offered}");
    assert!(
        orders_of(&host, &launch_mob, SEATED_AS).await.is_empty(),
        "the member of the launch mob under the same member id is offered nothing"
    );
    the_member_takes_its_one_offer(&host, &vault, &model, SEATED_AS, "vault").await;
    shut_down(&host, &[&vault]).await;
}

/// An agent key that holds a name no member holds is answered as the member
/// form of that name is, in every byte, at the host door; at a member's
/// tool it gets the one refusal. Nothing is written. Three spellings: a
/// plain name, a name that is no member id, and the member id such a name
/// would be seated under.
#[tokio::test]
async fn an_agent_key_that_holds_a_name_no_member_holds_is_refused_as_the_member_form_is() {
    let temp = tempfile::tempdir().expect("a state directory");
    let model = Arc::new(StepCaller::default());
    let (host, mob_id) = host_with_a_member_named_by_no_member_id(&temp, &model).await;
    let nobodies = [
        ("a-plain-name", "ghost"),
        ("a-name", "identity:nobody"),
        ("a-member-id", "mk--identity_cnobody"),
    ];

    let item = item_the_host_holds(&host, "an item for nobody").await;
    for (step, nobody) in nobodies {
        let by_the_member_form = stdio(
            &host,
            OFFER,
            offer_to(nobody, &item, &format!("member-form-{step}")),
        )
        .await;
        let by_the_member_form = error(&by_the_member_form).clone();
        assert_eq!(
            by_the_member_form["data"]["kind"], "authority_not_live",
            "{by_the_member_form}"
        );
        let mut offer = offer_to(nobody, &item, &format!("a-key-{step}"));
        offer["acceptor"] = by_an_agent_key_that_holds(nobody);
        let by_the_key = stdio(&host, OFFER, offer).await;
        assert_eq!(
            error(&by_the_key),
            &by_the_member_form,
            "an agent key that holds {nobody} is answered as the member form of it is"
        );
    }
    assert!(
        offered_by_the_host(&host).await.is_empty(),
        "a refused offer writes nothing"
    );

    seated(&host, &mob_id, "liaison", BTreeMap::new()).await;
    for (step, nobody) in nobodies {
        let refused = the_member_calls(
            &host,
            &model,
            "liaison",
            step,
            "workgraph_order_offer",
            proposed_work_for(by_an_agent_key_that_holds(nobody), step),
        )
        .await;
        assert!(
            refused.contains("authority_not_live") && refused.contains("is_error: true"),
            "the offer to {nobody}: {refused}"
        );
    }
    assert!(
        orders_of(&host, &mob_id, "liaison").await.is_empty(),
        "a refused offer writes nothing"
    );
}

/// A member private to a person is no party of an order when it is named by
/// an agent key that holds its name alone, as when it is named by its own
/// key. At the host door, whose caller is shown every member, such a key
/// gets the refusal the member id gets, in every byte, whether it holds the
/// member's name or its member id; at a member's tool it is refused as a
/// name no member holds is. Nothing is written.
#[tokio::test]
async fn a_private_member_named_by_an_agent_key_that_holds_its_name_is_refused_as_by_its_own_key() {
    let temp = tempfile::tempdir().expect("a state directory");
    let model = Arc::new(StepCaller::default());
    let (host, mob_id) = host_with_a_member_named_by_no_member_id(&temp, &model).await;
    seated(&host, &mob_id, "liaison", BTreeMap::new()).await;
    // The member is read as private to a person in the seat it holds.
    crate::workgraph_admission::read_a_member_as_private_in_tests(&mob_id, SEATED_AS, true);

    let item = item_the_host_holds(&host, "an item the host would hand on").await;
    let by_id = stdio(
        &host,
        OFFER,
        offer_to(SEATED_AS, &item, "host-offers-by-id"),
    )
    .await;
    let by_id = error(&by_id).clone();
    assert_eq!(by_id["code"], -32602, "{by_id}");
    let spellings = [("the-name", NAMED), ("the-member-id", SEATED_AS)];
    for (step, written) in spellings {
        let mut offer = offer_to(written, &item, &format!("host-offers-by-a-key-{step}"));
        offer["acceptor"] = by_an_agent_key_that_holds(written);
        let refused = stdio(&host, OFFER, offer).await;
        assert_eq!(
            error(&refused),
            &by_id,
            "an agent key that holds {written} is refused as the member id is"
        );
    }
    assert!(
        offered_by_the_host(&host).await.is_empty(),
        "a refused offer writes nothing"
    );

    for (step, written) in spellings {
        let refused = the_member_calls(
            &host,
            &model,
            "liaison",
            step,
            "workgraph_order_offer",
            proposed_work_for(by_an_agent_key_that_holds(written), step),
        )
        .await;
        assert!(
            refused.contains("authority_not_live") && refused.contains("is_error: true"),
            "the offer to an agent key that holds {written}: {refused}"
        );
    }
    assert!(
        orders_of(&host, &mob_id, "liaison").await.is_empty(),
        "a refused offer writes nothing"
    );
    crate::workgraph_admission::read_a_member_as_private_in_tests(&mob_id, SEATED_AS, false);
}

/// Two keys the reading leaves as they are. A principal's key names an
/// owner outside the mob: the offer is admitted and the acceptor is pinned
/// as it is named, with no seat. An agent key whose id holds a slash and
/// has not the mob's agent form names no member by any rule: it goes to
/// Core as written.
#[tokio::test]
async fn a_principals_key_and_an_agent_key_with_a_slash_are_left_as_they_are() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, _mob_id) = host(&temp).await;
    let keys = [
        (
            "a-principal",
            WorkOwnerKey::principal("auditor").expect("a principal's key"),
        ),
        (
            "an-agent-key-with-a-slash",
            WorkOwnerKey::agent("teams/night").expect("an agent key"),
        ),
    ];

    for (step, key) in &keys {
        let item = item_the_host_holds(&host, &format!("an item for {step}")).await;
        let mut offer = offer_to("ghost", &item, step);
        offer["acceptor"] = serde_json::to_value(WorkOrderDesignation::local(key.clone()))
            .expect("the designation in JSON");
        let offered = stdio(&host, OFFER, offer).await;
        assert_eq!(result(&offered)["outcome"], "committed", "{offered}");
    }
    let orders = offered_by_the_host(&host).await;
    assert_eq!(orders.len(), keys.len(), "{orders:?}");
    for (step, key) in &keys {
        let stored = serde_json::to_value(key).expect("the key in JSON");
        let order = orders
            .iter()
            .find(|order| order["acceptor"]["key"] == stored)
            .unwrap_or_else(|| panic!("no order for {step} in {orders:?}"));
        assert!(
            order["acceptor"].get("seat").is_none_or(Value::is_null),
            "the acceptor is pinned as it is named, with no seat: {order}"
        );
    }
}

// ---------------------------------------------------------------------------
// A declaration that names its acceptor by a member's name
// ---------------------------------------------------------------------------

/// What a row reads, beside what it must read: the readings that differ, in
/// words. A row that walks several steps states all of them at its end, so
/// one run shows every reading that is wrong and not only the first.
#[derive(Default)]
struct Readings {
    wrong: Vec<String>,
}

impl Readings {
    /// Note `got` for `what`, where it is not `want`.
    fn is(&mut self, what: &str, got: &str, want: &str) {
        if got != want {
            self.wrong
                .push(format!("{what}: `{got}`, where it must be `{want}`"));
        }
    }

    /// Fail with every reading that differs.
    fn none_differ(self, row: &str) {
        assert!(self.wrong.is_empty(), "{row}:\n{}", self.wrong.join("\n"));
    }
}

/// How the member a declaration names by the text `declared` stands in a
/// result of the exchange doors: `pinned`, or `not_pinned` with its reason.
fn standing_of(result: &Value, declared: &str) -> String {
    let row = member_row(result, declared);
    let standing = row["standing"].as_str().unwrap_or("no standing");
    match row["reason"].as_str() {
        Some(reason) => format!("{standing} ({reason})"),
        None => standing.to_string(),
    }
}

/// What the host door answers an offer of an item of its own to `to`, under
/// the key `step`: `committed`, or the kind of the refusal.
async fn the_door_answers_an_offer_to(host: &UnifiedRuntime, to: &str, step: &str) -> String {
    let item = item_the_host_holds(host, &format!("an item for the step {step}")).await;
    let answer = stdio(host, OFFER, offer_to(to, &item, step)).await;
    match answer.get("error") {
        Some(error) => error["data"]["kind"]
            .as_str()
            .unwrap_or("an error of no kind")
            .to_string(),
        None => answer["result"]["outcome"]
            .as_str()
            .unwrap_or("a result of no outcome")
            .to_string(),
    }
}

/// One host declares the member the name rule seats [`NAMED`] under as the
/// acceptor of a pair, by the text `declared`, and walks the steps of a
/// declared member: an apply before the member is seated, the seat, the
/// read, an offer by the member id and one by the name, the same apply
/// again, the two offers again, and the next load of the mob. The readings
/// that differ from a declared member's.
///
/// A member a row names takes no local offer until an apply reaches its
/// seat in this load of its mob. That holds whichever text the host wrote
/// for the member, and whichever of the two the offer names it by.
async fn a_declared_member_takes_no_offer_until_an_apply_reaches_its_seat(
    declared: &str,
) -> Readings {
    const HELD: &str = "authority_not_live";
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    let mob = mob_id.as_str();
    let mut readings = Readings::default();
    let text = declaration(1, mob, &[("desk-to-lead", declared)]);

    // The apply before the member is seated reaches no seat.
    let first = stdio(&host, APPLY, json!({ "declaration": text })).await;
    let first = result(&first);
    readings.is(
        "the first apply",
        first["outcome"].as_str().unwrap_or_default(),
        "applied",
    );
    readings.is(
        "the member's row at the first apply",
        &standing_of(first, declared),
        "not_pinned (no_live_seat)",
    );

    // The host seats the member: under its member id, as every member is.
    seated(&host, &mob_id, SEATED_AS, BTreeMap::new()).await;
    let read = stdio(&host, GET, json!({})).await;
    let read = result(&read);
    readings.is(
        "the member's row once it is seated",
        &standing_of(read, declared),
        "not_pinned (no_apply_in_this_load)",
    );
    readings.is(
        "the pair's member, in the text its host wrote",
        read["pairs"][0]["acceptor_member"]
            .as_str()
            .unwrap_or_default(),
        declared,
    );

    // No apply reached the seat: the member takes no offer, by its member
    // id or by its name, and nothing is written.
    for (step, to) in [
        ("by-the-member-id-before-the-apply", SEATED_AS),
        ("by-the-name-before-the-apply", NAMED),
    ] {
        readings.is(
            &format!("an offer {step}"),
            &the_door_answers_an_offer_to(&host, to, step).await,
            HELD,
        );
    }
    readings.is(
        "the orders written before the apply",
        &offered_by_the_host(&host).await.len().to_string(),
        "0",
    );

    // The same text again is an apply to the seat the member has now.
    let second = stdio(&host, APPLY, json!({ "declaration": text })).await;
    let second = result(&second);
    readings.is(
        "the second apply",
        second["outcome"].as_str().unwrap_or_default(),
        "unchanged",
    );
    readings.is(
        "the member's row at the second apply",
        &standing_of(second, declared),
        "pinned",
    );
    for (step, to) in [
        ("by-the-member-id-after-the-apply", SEATED_AS),
        ("by-the-name-after-the-apply", NAMED),
    ] {
        readings.is(
            &format!("an offer {step}"),
            &the_door_answers_an_offer_to(&host, to, step).await,
            "committed",
        );
    }
    let orders = offered_by_the_host(&host).await;
    readings.is(
        "the orders written after the apply",
        &orders.len().to_string(),
        "2",
    );
    let own_key =
        serde_json::to_value(member_key(&mob_id, SEATED_AS)).expect("the member's key in JSON");
    for order in &orders {
        readings.is(
            "the acceptor an order is stored under",
            &order["acceptor"]["key"].to_string(),
            &own_key.to_string(),
        );
    }

    // The next load of the member's mob closes the member again.
    host.work_order_host()
        .exchange()
        .await
        .expect("the exchange")
        .mob_loaded(mob);
    for (step, to) in [
        ("by-the-member-id-after-the-load", SEATED_AS),
        ("by-the-name-after-the-load", NAMED),
    ] {
        readings.is(
            &format!("an offer {step}"),
            &the_door_answers_an_offer_to(&host, to, step).await,
            HELD,
        );
    }
    let read = stdio(&host, GET, json!({})).await;
    readings.is(
        "the member's row after the load",
        &standing_of(result(&read), declared),
        "not_pinned (no_apply_in_this_load)",
    );
    readings
}

/// A declaration that names its acceptor by the member's NAME, where the
/// name is no member id, holds the member as a declaration by the member id
/// does: the apply reaches the seat of the member the name rule seats the
/// name under, the member's row says how it stands, and the member takes no
/// local offer, by its member id or by its name, until an apply has reached
/// its seat in this load of its mob. The row keeps the text the host wrote.
#[tokio::test]
async fn a_declaration_by_a_members_name_holds_the_member_until_an_apply_reaches_its_seat() {
    a_declared_member_takes_no_offer_until_an_apply_reaches_its_seat(NAMED)
        .await
        .none_differ("a member declared by its name does not stand as a declared member does");
}

/// The control of the row above: the same member declared by its member id
/// stands as it did before a name was read, at every step.
#[tokio::test]
async fn a_declaration_by_the_member_id_of_a_name_holds_the_member_as_it_did() {
    a_declared_member_takes_no_offer_until_an_apply_reaches_its_seat(SEATED_AS)
        .await
        .none_differ("a member declared by its member id does not stand as a declared member does");
}

/// A member's own offer tool is held by a declaration that names the
/// colleague by its name, as the host door is: before an apply has reached
/// the colleague's seat the offer is refused with the one refusal, by the
/// member id and by the name, and nothing is written; once the apply is
/// made the same offer is admitted, stored under the colleague's own key,
/// found pending and accepted.
#[tokio::test]
async fn a_members_own_offer_to_a_colleague_declared_by_its_name_waits_for_the_apply() {
    let temp = tempfile::tempdir().expect("a state directory");
    let model = Arc::new(StepCaller::default());
    let (host, mob_id) = host_whose_members_call(&temp, &model).await;
    let mob = mob_id.as_str();
    let declared = declaration(1, mob, &[("desk-to-lead", NAMED)]);
    let applied = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    assert_eq!(
        standing_of(result(&applied), NAMED),
        "not_pinned (no_live_seat)",
        "the member is not seated yet: {applied}"
    );
    seated(&host, &mob_id, SEATED_AS, BTreeMap::new()).await;
    seated(&host, &mob_id, "liaison", BTreeMap::new()).await;

    let held = item_held_by(
        &host,
        "an item the liaison would hand on",
        member_key(&mob_id, "liaison"),
    )
    .await;
    for (step, named) in [("by-id-before", SEATED_AS), ("by-name-before", NAMED)] {
        let refused = the_member_calls(
            &host,
            &model,
            "liaison",
            step,
            "workgraph_order_offer",
            tool_offer(&mob_id, named, &held, step),
        )
        .await;
        assert!(
            refused.contains("authority_not_live") && refused.contains("is_error: true"),
            "no apply reached the seat, so the offer to {named} is refused: {refused}"
        );
    }
    assert!(
        orders_of(&host, &mob_id, "liaison").await.is_empty(),
        "a refused offer writes nothing"
    );

    let again = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    assert_eq!(
        standing_of(result(&again), NAMED),
        "pinned",
        "the apply reaches the seat the member has now: {again}"
    );
    let offered = the_member_calls(
        &host,
        &model,
        "liaison",
        "by-name-after",
        "workgraph_order_offer",
        tool_offer(&mob_id, NAMED, &held, "by-name-after"),
    )
    .await;
    assert!(offered.contains("committed"), "the offer: {offered}");
    the_member_takes_its_one_offer(&host, &mob_id, &model, SEATED_AS, "after-the-apply").await;
}

/// The same in a mob the host composes beside its launch mob: a member of
/// that mob is declared by its name, and a colleague's own offer to it is
/// refused until an apply has reached its seat in that mob.
#[tokio::test]
async fn a_member_of_a_mob_beside_the_launch_mob_declared_by_its_name_waits_for_the_apply() {
    let temp = tempfile::tempdir().expect("a state directory");
    let model = Arc::new(StepCaller::default());
    let (host, launch_mob) = host_whose_members_call(&temp, &model).await;
    let vault = second_mob(&host, definition("orders-vault")).await;
    let in_the_vault = format!("{}/{NAMED}", vault.as_str());
    let declared = declaration(
        1,
        launch_mob.as_str(),
        &[("desk-to-lead", in_the_vault.as_str())],
    );
    let applied = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    assert_eq!(
        standing_of(result(&applied), NAMED),
        "not_pinned (no_live_seat)",
        "the member is not seated yet: {applied}"
    );
    seated(&host, &vault, "teller", BTreeMap::new()).await;
    seated(&host, &vault, SEATED_AS, BTreeMap::new()).await;

    let offer = |key: &str| {
        json!({
            "acceptor": {
                "key": {
                    "id": format!("mob/{}/agent/{NAMED}", vault.as_str()),
                    "kind": "agent",
                },
                "kind": "local",
            },
            "input_key": key,
            "kind": "assign",
            "subject": {
                "proposed": {
                    "description": "count what the vault holds",
                    "title": "a vault count",
                },
            },
        })
    };
    let refused = the_member_of_calls(
        &host,
        &vault,
        &model,
        "teller",
        "before-the-apply",
        "workgraph_order_offer",
        offer("teller-offers-before-the-apply"),
    )
    .await;
    assert!(
        refused.contains("authority_not_live") && refused.contains("is_error: true"),
        "no apply reached the seat: {refused}"
    );

    let again = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    assert_eq!(
        standing_of(result(&again), NAMED),
        "pinned",
        "the apply reaches the seat the member has now: {again}"
    );
    let offered = the_member_of_calls(
        &host,
        &vault,
        &model,
        "teller",
        "after-the-apply",
        "workgraph_order_offer",
        offer("teller-offers-after-the-apply"),
    )
    .await;
    assert!(offered.contains("committed"), "the offer: {offered}");
    the_member_takes_its_one_offer(&host, &vault, &model, SEATED_AS, "vault").await;
    shut_down(&host, &[&vault]).await;
}

/// The host's answers, with the exchange told that the member's mob was
/// loaded again once Core has been given both answers about the member and
/// before its commit asks for the hold: the seat an apply pinned is
/// forgotten between the two.
struct ThePinForgottenBetweenTheAnswersAndTheCommit {
    inner: Arc<dyn WorkOrderHostFacts>,
    exchange: Arc<WorkOrderExchange>,
    mob: String,
    asked: std::sync::Mutex<(bool, bool)>,
}

impl ThePinForgottenBetweenTheAnswersAndTheCommit {
    fn new(
        inner: &Arc<dyn WorkOrderHostFacts>,
        exchange: Arc<WorkOrderExchange>,
        mob: &str,
    ) -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::clone(inner),
            exchange,
            mob: mob.to_string(),
            asked: std::sync::Mutex::new((false, false)),
        })
    }

    /// Note one answer as given; once both are, forget the pin, once.
    fn answered(&self, seat: bool) {
        let both = {
            let mut asked = self
                .asked
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let before = asked.0 && asked.1;
            if seat {
                asked.0 = true;
            } else {
                asked.1 = true;
            }
            !before && asked.0 && asked.1
        };
        if both {
            self.exchange.mob_loaded(&self.mob);
        }
    }
}

#[async_trait::async_trait]
impl WorkOrderHostFacts for ThePinForgottenBetweenTheAnswersAndTheCommit {
    async fn seat_end(&self, key: &WorkOwnerKey, seat: WorkMemberSeat) -> meerkat::WorkSeatEndFact {
        self.inner.seat_end(key, seat).await
    }

    fn exchange_order_moved(&self, exchange: &WorkExchangeId) {
        self.inner.exchange_order_moved(exchange);
    }

    async fn sending_half_carried(
        &self,
        exchange: &WorkExchangeId,
        generation: u64,
        order: &meerkat::WorkOrderId,
    ) -> meerkat::WorkOrderCarried {
        self.inner
            .sending_half_carried(exchange, generation, order)
            .await
    }

    async fn member_seat(&self, key: &WorkOwnerKey) -> WorkMemberSeatFact {
        let answer = self.inner.member_seat(key).await;
        self.answered(true);
        answer
    }

    async fn offer_apply(&self, key: &WorkOwnerKey) -> WorkOfferApplyFact {
        let answer = self.inner.offer_apply(key).await;
        self.answered(false);
        answer
    }

    async fn exchange_generation(
        &self,
        exchange: &WorkExchangeId,
        usage: meerkat::WorkExchangeUse<'_>,
    ) -> meerkat::WorkExchangeAnswer {
        self.inner.exchange_generation(exchange, usage).await
    }

    fn commit_while_current(
        &self,
        answers: &[WorkOrderHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> meerkat::WorkOrderHoldAnswer {
        self.inner.commit_while_current(answers, commit)
    }
}

/// The hold of an offer's commit reads the apply again for a member a row
/// names by its name: where the seat an apply pinned is forgotten between
/// the host's answers and Core's commit (the member's mob was loaded
/// again), the commit does not run. The offerer gets the one refusal and
/// nothing is written; the same key is a new attempt once an apply has
/// reached the seat again.
#[tokio::test]
async fn a_pin_forgotten_between_the_answers_and_the_commit_holds_a_member_declared_by_its_name() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    let mob = mob_id.as_str();
    seated(&host, &mob_id, SEATED_AS, BTreeMap::new()).await;
    let declared = declaration(1, mob, &[("desk-to-lead", NAMED)]);
    stdio(&host, APPLY, json!({ "declaration": declared })).await;

    let key = member_key(&mob_id, SEATED_AS);
    let real = host.work_order_host_facts(host.mob_handle());
    let exchange = host
        .work_order_host()
        .exchange()
        .await
        .expect("the exchange");
    let item = item_the_host_holds(&host, "an item for the lead").await;
    let request =
        OfferWorkOrderRequest::transfer(WorkOrderDesignation::local(key), item.0.clone(), item.1);
    let admission = |text: &str| meerkat::WorkAdmissionKey::new(text).expect("a key");

    let racing = as_the_host(
        &host,
        ThePinForgottenBetweenTheAnswersAndTheCommit::new(&real, exchange, mob),
    );
    let refused = racing
        .offer_order(request.clone(), admission("offer-race"))
        .await;
    assert_eq!(
        refusal_code(refused),
        "authority_not_live",
        "the pin was forgotten before the commit"
    );
    assert!(
        offered_by_the_host(&host).await.is_empty(),
        "nothing was written"
    );

    // The same key, once an apply has reached the member's seat again.
    let again = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    assert_eq!(standing_of(result(&again), NAMED), "pinned", "{again}");
    let admitted = as_the_host(&host, real)
        .offer_order(request, admission("offer-race"))
        .await
        .expect("the offer is admitted");
    assert!(
        matches!(admitted, meerkat::WorkOrderOutcome::Committed { .. }),
        "{admitted:?}"
    );
}

/// One member declared under both texts, its name in one row and its member
/// id in another, is held by each row: both rows are pinned by one apply,
/// and while either row names the member and no apply of this load has
/// reached its seat, the member takes no offer. A row the host withdraws
/// names nobody for a new offer, and the row that stays holds the member
/// alone: here the row by the member id is withdrawn and the row by the
/// name stays.
#[tokio::test]
async fn a_member_declared_by_its_name_and_by_its_member_id_is_held_by_each_row() {
    const HELD: &str = "authority_not_live";
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    let mob = mob_id.as_str();
    let mut readings = Readings::default();
    seated(&host, &mob_id, SEATED_AS, BTreeMap::new()).await;
    let forget_the_pins = || async {
        host.work_order_host()
            .exchange()
            .await
            .expect("the exchange")
            .mob_loaded(mob);
    };

    // Both rows, applied while the member is seated: one apply pins both.
    let both = declaration(
        1,
        mob,
        &[("desk-to-the-name", NAMED), ("desk-to-the-id", SEATED_AS)],
    );
    let applied = stdio(&host, APPLY, json!({ "declaration": both })).await;
    let applied = result(&applied);
    readings.is(
        "the row by the name, at the apply of both rows",
        &standing_of(applied, NAMED),
        "pinned",
    );
    readings.is(
        "the row by the member id, at the apply of both rows",
        &standing_of(applied, SEATED_AS),
        "pinned",
    );
    readings.is(
        "an offer while both rows are pinned",
        &the_door_answers_an_offer_to(&host, SEATED_AS, "both-pinned").await,
        "committed",
    );
    forget_the_pins().await;
    readings.is(
        "an offer after a load, both rows in force",
        &the_door_answers_an_offer_to(&host, NAMED, "both-after-a-load").await,
        HELD,
    );

    // The host withdraws the row by the member id: the row by the name is
    // the one in force.
    let by_the_name = declaration(2, mob, &[("desk-to-the-name", NAMED)]);
    let narrowed = stdio(&host, APPLY, json!({ "declaration": by_the_name })).await;
    let narrowed = result(&narrowed);
    readings.is(
        "the apply that withdraws the row by the member id",
        narrowed["outcome"].as_str().unwrap_or_default(),
        "applied",
    );
    readings.is(
        "the row by the name, at that apply",
        &standing_of(narrowed, NAMED),
        "pinned",
    );
    readings.is(
        "an offer by the member id while the row by the name is pinned",
        &the_door_answers_an_offer_to(&host, SEATED_AS, "the-name-pinned").await,
        "committed",
    );
    forget_the_pins().await;
    for (step, to) in [
        ("by-the-member-id-after-a-load", SEATED_AS),
        ("by-the-name-after-a-load", NAMED),
    ] {
        readings.is(
            &format!("an offer {step}, the row by the name in force"),
            &the_door_answers_an_offer_to(&host, to, step).await,
            HELD,
        );
    }
    readings.none_differ("a member declared under both texts is not held by each row");
}

/// A member private to a person that a row names by its name reads as a
/// private member in the row, as one a row names by its member id does: the
/// apply reads the member the name rule seats the name under, and pins no
/// seat of it.
#[tokio::test]
async fn a_member_private_to_a_person_declared_by_its_name_reads_as_private_and_is_not_pinned() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    let mob = mob_id.as_str();
    let mut readings = Readings::default();
    seated(&host, &mob_id, SEATED_AS, BTreeMap::new()).await;
    crate::workgraph_admission::read_a_member_as_private_in_tests(&mob_id, SEATED_AS, true);

    let both = declaration(
        1,
        mob,
        &[("desk-to-the-name", NAMED), ("desk-to-the-id", SEATED_AS)],
    );
    let applied = stdio(&host, APPLY, json!({ "declaration": both })).await;
    let applied = result(&applied);
    for (how, declared) in [("its name", NAMED), ("its member id", SEATED_AS)] {
        readings.is(
            &format!("the row of the private member declared by {how}"),
            &standing_of(applied, declared),
            "not_pinned (private_member)",
        );
    }
    crate::workgraph_admission::read_a_member_as_private_in_tests(&mob_id, SEATED_AS, false);
    readings.none_differ("a private member declared by its name does not read as one");
}

/// A row is asked about a member under the member id and under the NAME
/// that names that member, and under no other text. `mk--desk-7` is a
/// member id in the reserved form that the name rule does not write: it
/// spells `desk-7`, which is its own member id, so another member's. A row
/// that names `desk-7` holds the member seated as `desk-7`, and does not
/// hold the member seated as `mk--desk-7`, which no row names.
#[tokio::test]
async fn a_row_that_names_a_member_does_not_hold_the_member_whose_id_spells_its_name() {
    const NAMED_BY_THE_ROW: &str = "desk-7";
    const SPELLS_IT: &str = "mk--desk-7";
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    let mob = mob_id.as_str();
    assert_eq!(
        meerkat_mob::ids::name_for_member_id(SPELLS_IT),
        NAMED_BY_THE_ROW,
        "the reserved form spells the other member's id"
    );
    let mut readings = Readings::default();
    let declared = declaration(1, mob, &[("desk-to-desk-7", NAMED_BY_THE_ROW)]);
    stdio(&host, APPLY, json!({ "declaration": declared })).await;
    seated(&host, &mob_id, NAMED_BY_THE_ROW, BTreeMap::new()).await;
    seated(&host, &mob_id, SPELLS_IT, BTreeMap::new()).await;

    readings.is(
        "an offer to the member the row names, which no apply reached",
        &the_door_answers_an_offer_to(&host, NAMED_BY_THE_ROW, "the-named-member").await,
        "authority_not_live",
    );
    readings.is(
        "an offer to the member no row names",
        &the_door_answers_an_offer_to(&host, SPELLS_IT, "the-other-member").await,
        "committed",
    );
    readings.none_differ("a row holds another member than the one it names");
}

/// A member of a mob that is not loaded reads as that in the row whichever
/// text names it: the mob is asked for no member.
#[tokio::test]
async fn a_member_of_a_mob_that_is_not_loaded_reads_as_that_by_its_name_and_by_its_member_id() {
    let temp = tempfile::tempdir().expect("a state directory");
    let (host, mob_id) = host(&temp).await;
    let mob = mob_id.as_str();
    let by_the_name = format!("mob-that-is-not-loaded/{NAMED}");
    let by_the_id = format!("mob-that-is-not-loaded/{SEATED_AS}");
    let declared = declaration(
        1,
        mob,
        &[
            ("desk-to-the-name", by_the_name.as_str()),
            ("desk-to-the-id", by_the_id.as_str()),
        ],
    );
    let applied = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    let applied = result(&applied);
    for declared in [NAMED, SEATED_AS] {
        assert_eq!(
            standing_of(applied, declared),
            "not_pinned (mob_not_loaded)",
            "{applied}"
        );
    }
}

/// The members a row lets OFFER are read as written, as they were: only a
/// row's acceptor is read through the name rule. A row that lets a member
/// offer by a name that is no member id names no member its mob seats. The
/// apply reads no seat for that text and marks none, the member's row reads
/// that it has no live seat, at the apply and at the read, and the offer
/// across that the member seated under the name's member id makes is
/// refused, with nothing written. The acceptor of the same row is pinned.
#[tokio::test]
async fn a_member_a_row_lets_offer_by_a_name_that_is_no_member_id_is_read_as_written() {
    use crate::work_order_exchange::{MemberStanding, SeatNow};

    let state = tempfile::tempdir().expect("a state directory");
    let model = Arc::new(StepCaller::default());
    let (host, desk) = host_whose_members_call(&state, &model).await;
    let vault = second_mob(&host, definition("orders-vault")).await;
    seated(&host, &desk, SEATED_AS, BTreeMap::new()).await;
    seated(&host, &vault, "teller", BTreeMap::new()).await;
    let declared = pair_between(1, ACROSS, &desk, &[NAMED], &vault, "teller");

    // The exchange's own apply: what it read of the seat of the member the
    // row lets offer, and how that member stands after it.
    let exchange = host
        .work_order_host()
        .exchange()
        .await
        .expect("the exchange");
    let answer = exchange
        .apply_to_current_seats(
            &ExchangeDeclaration::from_toml(&declared).expect("a declaration"),
            host.work_order_host().seats(),
        )
        .await
        .expect("the apply");
    assert_eq!(
        answer.offerers,
        vec![(
            desk.as_str().to_string(),
            NAMED.to_string(),
            SeatNow::NoLiveSeat
        )],
        "the apply reads no seat for a name among the members a row lets offer"
    );
    let stands: Vec<_> = exchange
        .declared_offerers()
        .into_iter()
        .map(|member| (member.member, member.standing))
        .collect();
    assert_eq!(
        stands,
        vec![(NAMED.to_string(), MemberStanding::NotPinned)],
        "the apply marks no seat for it"
    );

    // The door, at the same apply again and at the read.
    let applied = stdio(&host, APPLY, json!({ "declaration": declared })).await;
    let read = stdio(&host, GET, json!({})).await;
    for shown in [result(&applied), result(&read)] {
        assert_eq!(member_row(shown, "teller")["standing"], "pinned", "{shown}");
        let offerer = offerer_row(shown, NAMED);
        assert_eq!(offerer["standing"], "not_pinned", "{offerer}");
        assert_eq!(offerer["reason"], "no_live_seat", "{offerer}");
    }

    // The member seated under the name's member id offers nothing across.
    let refused = the_member_of_calls(
        &host,
        &desk,
        &model,
        SEATED_AS,
        "offer-across",
        "workgraph_order_offer",
        TwoMobs::offer_across("count the vault", "the-named-member-offers-across"),
    )
    .await;
    assert!(
        refused.contains("authority_not_live") && refused.contains("is_error: true"),
        "an offer across by a member its row names by a name alone: {refused}"
    );
    assert!(
        orders_of(&host, &desk, SEATED_AS).await.is_empty(),
        "nothing was written"
    );
    shut_down(&host, &[&vault]).await;
}

// The rows below read the functions a declared member is read by.

/// The name that names the member seated under a member id, beside the
/// member id itself
/// ([`crate::member_comms_id::work_order_member_name_of`]): the name the
/// member id spells, and only where the reading of an acceptor
/// ([`crate::member_comms_id::work_order_acceptor_member_id`]) reads that
/// name as this member id. So a row is asked about a member under at most
/// two texts, and each of them is read as that member.
#[test]
fn a_member_id_is_named_by_itself_and_by_the_name_the_name_rule_seats_under_it() {
    use crate::member_comms_id::{
        work_order_acceptor_member_id as read, work_order_member_name_of as name_of,
    };

    // The member id the name rule writes for a name: that name names it,
    // and both texts are read as the member id.
    assert_eq!(name_of(SEATED_AS).as_deref(), Some(NAMED));
    for text in [NAMED, SEATED_AS] {
        assert_eq!(read(text), SEATED_AS, "{text}");
    }
    let dotted = meerkat_mob::ids::member_id_for_name("2nd.shift");
    assert_eq!(name_of(&dotted).as_deref(), Some("2nd.shift"));
    // A member id that is its own name has no other text.
    assert_eq!(name_of("clerk"), None);
    assert_eq!(name_of("desk-7"), None);
    // A member id in the reserved form that the rule does not write: the
    // name it spells is its own member id, another member's, and is no
    // text for this one.
    assert_eq!(meerkat_mob::ids::name_for_member_id("mk--desk-7"), "desk-7");
    assert_eq!(read("desk-7"), "desk-7");
    assert_eq!(name_of("mk--desk-7"), None);
    // One that spells no name at all has none either.
    assert_eq!(name_of("mk--desk_7"), None);
    // The member id the rule writes for a name that begins with the marker:
    // that name is read as a member id as written, so it is no text for the
    // member the rule seats it under.
    let seated_as = meerkat_mob::ids::member_id_for_name("mk--night");
    assert_ne!(seated_as, "mk--night");
    assert_eq!(read("mk--night"), "mk--night");
    assert_eq!(name_of(&seated_as), None);
    // A name is not a member id: asked for the name of a name, there is
    // none beside it.
    assert_eq!(name_of(NAMED), None);
}

/// The one answer for a member under two texts
/// ([`crate::work_order_exchange::OfferFacts::for_party`]), for every
/// pair of answers, in both orders: not known where either is; else not
/// applied where either is; else applied with the one seat, and not applied
/// where the two texts name different seats; not declared only where
/// neither text is declared.
#[test]
fn the_answer_for_a_member_under_two_texts_is_the_stricter_of_the_two() {
    use crate::work_order_exchange::{MemberSeat, OfferAnswer, OfferFacts};
    let incarnation = meerkat_core::service::MobIncarnationId::mint();
    let seat = |member_generation| MemberSeat {
        mob_incarnation: incarnation,
        member_generation,
    };
    let applied = OfferAnswer::AppliedInThisLoad(seat(1));
    let applied_elsewhere = OfferAnswer::AppliedInThisLoad(seat(2));
    let not_declared = OfferAnswer::NotDeclared;
    let not_applied = OfferAnswer::NotApplied;
    let not_known = OfferAnswer::NotKnown;

    let rows = [
        (not_declared, not_declared, not_declared),
        (not_declared, applied, applied),
        (not_declared, not_applied, not_applied),
        (not_declared, not_known, not_known),
        (applied, applied, applied),
        (applied, applied_elsewhere, not_applied),
        (applied, not_applied, not_applied),
        (applied, not_known, not_known),
        (not_applied, not_applied, not_applied),
        (not_applied, not_known, not_known),
        (not_known, not_known, not_known),
    ];
    for (one, other, both) in rows {
        for (by_id, by_name) in [(one, other), (other, one)] {
            let facts = OfferFacts {
                by_id,
                by_name,
                apply_owed: false,
            };
            assert_eq!(facts.for_party(Some(true)), both, "{facts:?}");
            assert_eq!(facts.for_party(None), not_known, "{facts:?}");
        }
    }

    // An id alone would admit the first seat. Disagreeing references
    // must refuse even where both generations have the same number.
    let another_mob = OfferAnswer::AppliedInThisLoad(MemberSeat {
        mob_incarnation: meerkat_core::service::MobIncarnationId::mint(),
        member_generation: 1,
    });
    for by_name in [applied_elsewhere, another_mob] {
        for apply_owed in [false, true] {
            let facts = OfferFacts {
                by_id: applied,
                by_name,
                apply_owed,
            };
            assert_eq!(facts.for_party(Some(true)), not_applied, "{facts:?}");
        }
    }

    for (by_id, by_name) in [
        (applied, not_declared),
        (not_declared, applied),
        (applied, applied),
    ] {
        let facts = OfferFacts {
            by_id,
            by_name,
            apply_owed: true,
        };
        assert_eq!(facts.for_party(Some(true)), applied, "{facts:?}");
        assert_eq!(facts.for_party(Some(false)), not_applied, "{facts:?}");
    }
    for (by_id, by_name) in [(applied, not_applied), (not_applied, applied)] {
        let facts = OfferFacts {
            by_id,
            by_name,
            apply_owed: true,
        };
        assert_eq!(facts.for_party(Some(true)), not_known, "{facts:?}");
        assert_eq!(facts.for_party(Some(false)), not_known, "{facts:?}");
    }
}

// ---------------------------------------------------------------------------
// A declared member named by an agent key that holds its name alone
// ---------------------------------------------------------------------------

/// The four offers to the member seated as [`SEATED_AS`] by an agent key
/// that holds a name alone, under keys named after `phase`: from the host
/// door and from the liaison's own tool, by a key that holds the member's
/// name and by one that holds its member id. For each, the step and its
/// answer: `committed`, or `authority_not_live` for Core's one refusal (the
/// kind of the door's error, and at the tool the refused result the model
/// was shown); any other answer whole.
async fn the_four_offers_by_an_agent_key(
    host: &UnifiedRuntime,
    model: &StepCaller,
    phase: &str,
) -> Vec<(String, String)> {
    let mut answers = Vec::new();
    for (holds, written) in [("the-name", NAMED), ("the-member-id", SEATED_AS)] {
        let step = format!("door-by-a-key-that-holds-{holds}-{phase}");
        let item = item_the_host_holds(host, &format!("an item for the step {step}")).await;
        let mut offer = offer_to(written, &item, &step);
        offer["acceptor"] = by_an_agent_key_that_holds(written);
        let answer = stdio(host, OFFER, offer).await;
        let answer = match answer.get("error") {
            Some(error) => match error["data"]["kind"].as_str() {
                Some(kind) => kind.to_string(),
                None => error.to_string(),
            },
            None => match answer["result"]["outcome"].as_str() {
                Some(outcome) => outcome.to_string(),
                None => answer.to_string(),
            },
        };
        answers.push((step, answer));

        let step = format!("tool-by-a-key-that-holds-{holds}-{phase}");
        let shown = the_member_calls(
            host,
            model,
            "liaison",
            &step,
            "workgraph_order_offer",
            proposed_work_for(by_an_agent_key_that_holds(written), &step),
        )
        .await;
        let refused = shown.contains("is_error: true");
        let answer = if refused && shown.contains("authority_not_live") {
            "authority_not_live".to_string()
        } else if !refused && shown.contains("committed") {
            "committed".to_string()
        } else {
            shown
        };
        answers.push((step, answer));
    }
    answers
}

/// One host declares the member the name rule seats [`NAMED`] under as the
/// acceptor of a pair, by the text `declared`, and walks the offers an
/// agent key that holds a name alone can make to it: before an apply has
/// reached the member's seat, after one has, and after the next load of
/// the mob. The readings that differ from a declared member's.
///
/// Such a key is read as the member it names before the offer is decided,
/// so it is no way around the declaration: the member takes no offer by it
/// until an apply reaches its seat in this load of its mob, from the host
/// door or from a colleague's own tool, whether the key holds the member's
/// name or its member id, and whichever text the host wrote for the
/// member. A refused offer writes nothing; an admitted one is stored under
/// the member's own key, with its seat.
async fn a_declared_member_takes_no_offer_by_an_agent_key_until_an_apply_reaches_its_seat(
    declared: &str,
) -> Readings {
    const HELD: &str = "authority_not_live";
    let temp = tempfile::tempdir().expect("a state directory");
    let model = Arc::new(StepCaller::default());
    let (host, mob_id) = host_whose_members_call(&temp, &model).await;
    let mob = mob_id.as_str();
    let mut readings = Readings::default();
    let text = declaration(1, mob, &[("desk-to-lead", declared)]);

    let first = stdio(&host, APPLY, json!({ "declaration": text })).await;
    readings.is(
        "the member's row at the first apply",
        &standing_of(result(&first), declared),
        "not_pinned (no_live_seat)",
    );
    seated(&host, &mob_id, SEATED_AS, BTreeMap::new()).await;
    seated(&host, &mob_id, "liaison", BTreeMap::new()).await;

    // No apply reached the seat: the four offers are refused, and nothing
    // is written.
    for (step, answer) in the_four_offers_by_an_agent_key(&host, &model, "before-the-apply").await {
        readings.is(&format!("the offer {step}"), &answer, HELD);
    }
    readings.is(
        "the host's orders written before the apply",
        &offered_by_the_host(&host).await.len().to_string(),
        "0",
    );
    readings.is(
        "the colleague's orders written before the apply",
        &orders_of(&host, &mob_id, "liaison").await.len().to_string(),
        "0",
    );

    // The same text again is an apply to the seat the member has now: the
    // four offers are admitted, each under the member's own key.
    let second = stdio(&host, APPLY, json!({ "declaration": text })).await;
    readings.is(
        "the member's row at the second apply",
        &standing_of(result(&second), declared),
        "pinned",
    );
    for (step, answer) in the_four_offers_by_an_agent_key(&host, &model, "after-the-apply").await {
        readings.is(&format!("the offer {step}"), &answer, "committed");
    }
    let orders = orders_of(&host, &mob_id, SEATED_AS).await;
    readings.is(
        "the orders the member is a party of after the apply",
        &orders.len().to_string(),
        "4",
    );
    let own_key = member_key(&mob_id, SEATED_AS);
    for order in &orders {
        readings.is(
            "the acceptor an order is stored under",
            &format!("{:?}", order.acceptor.owner_key()),
            &format!("{:?}", Some(&own_key)),
        );
    }
    // The host's two orders, as the door lists them: each is stored with
    // the member's seat, so the member can act as its acceptor.
    let listed = offered_by_the_host(&host).await;
    readings.is(
        "the host's orders after the apply",
        &listed.len().to_string(),
        "2",
    );
    readings.is(
        "the host's orders whose acceptor is stored with a seat",
        &listed
            .iter()
            .filter(|order| order["acceptor"]["seat"].is_object())
            .count()
            .to_string(),
        "2",
    );

    // The next load of the member's mob closes the member again.
    host.work_order_host()
        .exchange()
        .await
        .expect("the exchange")
        .mob_loaded(mob);
    for (step, answer) in the_four_offers_by_an_agent_key(&host, &model, "after-the-load").await {
        readings.is(&format!("the offer {step}"), &answer, HELD);
    }
    readings
}

/// A member a declaration names by its NAME is held against an offer by an
/// agent key that holds its name alone, or its member id alone, as it is
/// against an offer by its name or by its member id: the key is read as
/// the member before the offer is decided, at the host door and at a
/// colleague's own tool.
#[tokio::test]
async fn a_member_declared_by_its_name_takes_no_offer_by_an_agent_key_until_the_apply() {
    a_declared_member_takes_no_offer_by_an_agent_key_until_an_apply_reaches_its_seat(NAMED)
        .await
        .none_differ("an agent key that holds a name alone passes a declaration by the name");
}

/// The control of the row above: the same member declared by its member
/// id is held against such a key at every step.
#[tokio::test]
async fn a_member_declared_by_its_member_id_takes_no_offer_by_an_agent_key_until_the_apply() {
    a_declared_member_takes_no_offer_by_an_agent_key_until_an_apply_reaches_its_seat(SEATED_AS)
        .await
        .none_differ("an agent key that holds a name alone passes a declaration by the member id");
}
