//! Rows of the work order doors through the console's request door
//! (`POST /console/rpc`), asked by signed-in people under access rules.
//!
//! What the console's dispatch adds to the doors, each a row here:
//!
//! - the exchange's read needs `runtime.admin`, and its apply is no method
//!   of the console;
//! - the order reads need `workgraph.view` and the order writes
//!   `workgraph.manage`, and a caller the rules refuse reads the console's
//!   own refusal, the same for an order that exists and for one that does
//!   not;
//! - a read-only console and a candidate launch refuse the order writes
//!   and serve the reads;
//! - a person decides and closes the orders offered to them, and a person
//!   who is no party of an order is answered as for an order that does not
//!   exist;
//! - a sever is the order's offerer's and an operator's (a caller with
//!   `runtime.admin`), where the holder's seat ended; an operator reads one
//!   order by its id, party or not; any other person is answered as for an
//!   order that does not exist;
//! - an offer to the counterpart of an exchange is invalid params;
//! - the order doors serve the mob a request names, to an administrator
//!   and to a person a rule lets address that mob, each as itself;
//! - an offer to a member hidden from its caller is answered in the same
//!   bytes as every other failure about an acceptor;
//! - the caller is the signed-in principal, whatever the request names;
//! - `meta/capabilities` lists the doors a caller may call and names the
//!   work order features;
//! - a list that says `all` is an operator's: it holds every order the
//!   operator reads by its id, and any other caller is refused it.
//!
//! The fixture is the launch of the WorkGraph rows over a WorkGraph store in
//! memory, as the reference application serves it to people who sign in.
//! Every request of a row carries the same request id, so two answers are
//! compared whole.

#![allow(clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use axum::http::{Request, StatusCode, header};
use meerkat::{
    ClaimWorkItemRequest, MemoryWorkGraphStore, OfferWorkOrderRequest, WorkActor, WorkAdmissionKey,
    WorkGraphService, WorkOrderDesignation, WorkOrderInput, WorkOrderInputRequest, WorkOwner,
    WorkOwnerKey,
};
use meerkat_mob::MobId;
use serde_json::{Value, json};
use tower::ServiceExt;

use super::UnifiedRuntime;
use super::mob_entries_tests::{second_mob, shut_down};
use super::mob_workgraph_tests::{ItemWriter, definition, launch_over, naming, seated, stdio};
use crate::access::{AccessControlConfig, AccessController};

const EXCHANGES_APPLY: &str = "meta/workgraph/exchanges/apply";
const EXCHANGES_GET: &str = "meta/workgraph/exchanges/get";
const OFFER: &str = "meta/workgraph/orders/offer";
const WITHDRAW: &str = "meta/workgraph/orders/withdraw";
const ACCEPT: &str = "meta/workgraph/orders/accept";
const DECLINE: &str = "meta/workgraph/orders/decline";
const CLOSE: &str = "meta/workgraph/orders/close";
const SEVER: &str = "meta/workgraph/orders/sever";
const GET: &str = "meta/workgraph/orders/get";
const LIST: &str = "meta/workgraph/orders/list";
const PENDING: &str = "meta/workgraph/orders/pending";

/// The three order reads and the six order writes.
const ORDER_READS: [&str; 3] = [GET, LIST, PENDING];
const ORDER_WRITES: [&str; 6] = [OFFER, WITHDRAW, ACCEPT, DECLINE, CLOSE, SEVER];

const SIGNING_SECRET: &str = "console-order-rows-signing";
/// An administrator of the access configuration.
const ROOT: &str = "root@example.test";
/// Holds `runtime.admin` by a rule, and nothing else.
const OPERATOR: &str = "operator@example.test";
/// Holds `workgraph.view` alone.
const VIEWER: &str = "viewer@example.test";
/// Holds `workgraph.manage` alone.
const WRITER: &str = "writer@example.test";
/// Holds `workgraph.view` and `workgraph.manage`.
const MANAGER: &str = "manager@example.test";
/// Holds what [`MANAGER`] holds: a second principal.
const COLLEAGUE: &str = "colleague@example.test";
/// Holds what [`MANAGER`] holds and `runtime.admin`: an operator of the
/// host who also manages the WorkGraph.
const STEWARD: &str = "steward@example.test";
/// Holds what [`MANAGER`] holds, by the same rules, which name no mob, and
/// one rule gives it the address of every mob of the host: no
/// administrator, and it may address a mob beside the launch mob.
const ROAMER: &str = "roamer@example.test";
/// Signs in, and no rule names them.
const NOBODY: &str = "nobody@example.test";
const PEOPLE: [&str; 9] = [
    ROOT, OPERATOR, VIEWER, WRITER, MANAGER, COLLEAGUE, STEWARD, ROAMER, NOBODY,
];

/// The access rules of the rows.
fn access_rules() -> AccessControlConfig {
    serde_json::from_value(json!({
        "enabled": true,
        "admins": [ROOT],
        "rules": [
            {
                "id": "operators",
                "subjects": [OPERATOR, STEWARD],
                "actions": ["runtime.admin"],
            },
            {
                "id": "order-readers",
                "subjects": [VIEWER, MANAGER, COLLEAGUE, STEWARD, ROAMER],
                "actions": ["workgraph.view"],
            },
            {
                "id": "order-writers",
                "subjects": [WRITER, MANAGER, COLLEAGUE, STEWARD, ROAMER],
                "actions": ["workgraph.manage"],
            },
            {
                "id": "roamers",
                "subjects": [ROAMER],
                "actions": ["agent.view"],
                "mobs": ["*"],
            },
        ],
    }))
    .expect("the access rules")
}

/// The sign-in configuration of a console of the rows, read-only or not.
fn sign_in(read_only: bool) -> crate::runtime::RuntimeDecisionState {
    let mut decisions = crate::console_auth_config::parse_console_auth_config(&json!({
        "shared_secret": SIGNING_SECRET,
        "email_allowlist": PEOPLE,
    }))
    .expect("console sign-in configuration");
    decisions.console.read_only = read_only;
    decisions
}

/// A sign-in token of `email`.
fn token(email: &str) -> String {
    jsonwebtoken::encode(
        &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256),
        &json!({
            "iss": "http://127.0.0.1/meta-gateway",
            "aud": "persistent-gateway",
            "sub": email,
            "email": email,
            "exp": chrono::Utc::now().timestamp() + 300,
        }),
        &jsonwebtoken::EncodingKey::from_secret(SIGNING_SECRET.as_bytes()),
    )
    .expect("token")
}

/// A host of one mob with a WorkGraph, and two consoles of it that require
/// a sign-in and enforce [`access_rules`]: one that takes changes and one
/// that is read-only. Both serve the same runtime.
struct Desk {
    host: UnifiedRuntime,
    mob_id: MobId,
    console: axum::Router,
    read_only_console: axum::Router,
    _state: tempfile::TempDir,
}

async fn desk() -> Desk {
    desk_of_a_launch_declaring(None).await
}

/// [`desk`], of a launch that carries a work order exchange declaration
/// naming `member` of its mob (for a member named), declared as a launch
/// declares it: before anything is served.
async fn desk_of_a_launch_declaring(member: Option<&str>) -> Desk {
    let state = tempfile::tempdir().expect("a state directory");
    let definition = definition("console-orders");
    let workgraph = crate::workgraph_wiring::scoped_workgraph_service(
        Arc::new(MemoryWorkGraphStore::new()),
        definition.id.as_str(),
    );
    let mut host = launch_over(&state, definition, Arc::new(ItemWriter), workgraph).await;
    let mob_id = host.mob_handle().mob_id().clone();
    if let Some(member) = member {
        let taken = host
            .declare_work_order_exchange(
                crate::work_order_exchange::ExchangeDeclaration::from_toml(&declaration(
                    1,
                    mob_id.as_str(),
                    member,
                ))
                .expect("the declaration"),
            )
            .await
            .expect("the launch's declaration is applied");
        assert!(taken, "the launch declares before its exchange is opened");
    }
    host.set_access_controller(AccessController::new(access_rules()).expect("the controller"));
    let console = host.build_reference_app_router(sign_in(false));
    let read_only_console = host.build_reference_app_router(sign_in(true));
    Desk {
        host,
        mob_id,
        console,
        read_only_console,
        _state: state,
    }
}

impl Desk {
    /// Seat `member` in the host's mob with no label.
    async fn seat(&self, member: &str) {
        seated(&self.host, &self.mob_id, member, BTreeMap::new()).await;
    }

    /// Seat `member` in the host's mob, private to a person who is none of
    /// the people of the rows.
    async fn seat_private(&self, member: &str) {
        let labels = BTreeMap::from([(
            crate::access::PRIVATE_TO_LABEL.to_string(),
            "console-caller:v1:someone-else".to_string(),
        )]);
        seated(&self.host, &self.mob_id, member, labels).await;
    }

    /// One request of `person` on the console that takes changes.
    async fn ask(&self, person: &str, method: &str, params: Value) -> Value {
        ask(&self.console, person, method, params).await
    }

    /// An item `person` created and holds the claim of, through the
    /// console, as (id, revision).
    async fn item_held_by(&self, person: &str, title: &str) -> (Value, u64) {
        self.item_held_in(person, None, title).await
    }

    /// An item `person` created and holds the claim of in the graph of the
    /// mob `mob` (the launch mob for none), by console requests that name
    /// that mob, as (id, revision).
    async fn item_held_in(&self, person: &str, mob: Option<&MobId>, title: &str) -> (Value, u64) {
        let created = self
            .ask(
                person,
                "meta/workgraph/create",
                naming(json!({ "title": title }), mob),
            )
            .await;
        let created = result(&created);
        let item = created.get("item").unwrap_or(created);
        let claimed = self
            .ask(
                person,
                "meta/workgraph/claim",
                naming(
                    json!({ "id": item["id"], "expected_revision": item["revision"] }),
                    mob,
                ),
            )
            .await;
        let claimed = &result(&claimed)["item"];
        (
            claimed["id"].clone(),
            claimed["revision"].as_u64().expect("the item's revision"),
        )
    }

    /// The order `person` offers `member` through the console, committed:
    /// an item of its own, offered whole. The order as the offerer reads it.
    async fn order_offered_by(&self, person: &str, member: &str, key: &str) -> Value {
        let item = self
            .item_held_by(person, &format!("an item for {key}"))
            .await;
        let offered = self.ask(person, OFFER, offer_to(member, &item, key)).await;
        assert_eq!(result(&offered)["outcome"], "committed", "{offered}");
        let order_id = result(&offered)["receipt"]["order_id"].clone();
        let read = self.ask(person, GET, json!({ "order_id": order_id })).await;
        result(&read).clone()
    }

    /// The orders `person` offered that are still offered, through the
    /// console that takes changes.
    async fn offered_by(&self, person: &str) -> Vec<Value> {
        let pending = self
            .ask(person, PENDING, json!({ "role": "offerer" }))
            .await;
        orders(&pending)
    }

    /// The orders offered to `person` that are still offered, through the
    /// console that takes changes.
    async fn offered_to(&self, person: &str) -> Vec<Value> {
        let pending = self
            .ask(person, PENDING, json!({ "role": "acceptor" }))
            .await;
        orders(&pending)
    }

    /// The order `id` as `person` reads it.
    async fn order_read_by(&self, person: &str, id: &Value) -> Value {
        let read = self.ask(person, GET, json!({ "order_id": id })).await;
        result(&read).clone()
    }

    /// The mob's WorkGraph service as the member `member` acts through it:
    /// bound to the member in the seat it holds now, with the host's
    /// answers.
    async fn as_member(&self, member: &str) -> WorkGraphService {
        let facts = self.host.work_order_host_facts(self.host.mob_handle());
        let key = member_key(&self.mob_id, member);
        let seat = facts
            .member_seat(&key)
            .await
            .seat()
            .expect("the member's seat");
        self.host
            .workgraph_service()
            .expect("the WorkGraph service")
            .bound_to(WorkActor::mob_member(key, seat).expect("the member's actor"))
            .with_order_host_facts(facts)
    }

    /// The member `member` offers the person `person` an item of its own,
    /// under `key`: the offer commits. The order's id.
    async fn offered_by_member(&self, member: &str, person: &str, key: &str) -> Value {
        let created = stdio(
            &self.host,
            "meta/workgraph/create",
            json!({ "title": format!("an item for {key}") }),
        )
        .await;
        let created = result(&created);
        let item = created.get("item").unwrap_or(created);
        let id: meerkat::WorkItemId =
            serde_json::from_value(item["id"].clone()).expect("the item's id");
        let service = self
            .host
            .workgraph_service()
            .expect("the WorkGraph service");
        let claimed = service
            .claim(ClaimWorkItemRequest {
                id: id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: item["revision"].as_u64().expect("the item's revision"),
                owner: WorkOwner::new(member_key(&self.mob_id, member)),
                lease_seconds: None,
                lease_expires_at: None,
            })
            .await
            .expect("the member claims the item");
        let the_person =
            WorkOrderDesignation::local(WorkOwnerKey::principal(person).expect("the person's key"));
        let offered = self
            .as_member(member)
            .await
            .offer_order(
                OfferWorkOrderRequest::transfer(the_person, id, claimed.revision),
                WorkAdmissionKey::new(key).expect("a key"),
            )
            .await
            .expect("the member's offer to the person is admitted");
        let receipt = offered.receipt().expect("the offer commits");
        json!(receipt.order_id)
    }

    /// The member `member` accepts `order`, read at its version, in the
    /// seat it holds now.
    async fn accepted_by_member(&self, member: &str, order: &Value, key: &str) {
        let order_id: meerkat::WorkOrderId =
            serde_json::from_value(order["id"].clone()).expect("the order's id");
        let accepted = self
            .as_member(member)
            .await
            .order_input(
                WorkOrderInputRequest::new(
                    order_id,
                    order["version"].as_u64().expect("the order's version"),
                    WorkOrderInput::accept(),
                ),
                WorkAdmissionKey::new(key).expect("a key"),
            )
            .await
            .expect("the member accepts");
        assert!(
            matches!(accepted, meerkat::WorkOrderOutcome::Committed { .. }),
            "{accepted:?}"
        );
    }

    /// An order `person` offered the member `member` through the console
    /// and the member accepted in the seat it holds: the order as the
    /// offerer reads it after the accept.
    async fn order_accepted_by_member(&self, person: &str, member: &str, key: &str) -> Value {
        let offered = self.order_offered_by(person, member, key).await;
        self.accepted_by_member(member, &offered, &format!("{key}-accepted"))
            .await;
        let order = self.order_read_by(person, &offered["id"]).await;
        assert_eq!(order["state"], "accepted", "{order}");
        order
    }

    /// The order `id` as the member `member` reads it through its own
    /// service, in JSON.
    async fn order_read_by_member(&self, member: &str, id: &Value) -> Value {
        let order_id: meerkat::WorkOrderId =
            serde_json::from_value(id.clone()).expect("the order's id");
        let order = self
            .as_member(member)
            .await
            .get_order(&order_id)
            .await
            .expect("the member reads its order");
        serde_json::to_value(&order).expect("the order in JSON")
    }

    /// An order the member `offerer` offered the member `acceptor` and the
    /// acceptor accepted, both in the seats they hold: no person is a party
    /// of it. The order as its offerer reads it after the accept.
    async fn order_between_members(&self, offerer: &str, acceptor: &str, key: &str) -> Value {
        let created = stdio(
            &self.host,
            "meta/workgraph/create",
            json!({ "title": format!("an item for {key}") }),
        )
        .await;
        let created = result(&created);
        let item = created.get("item").unwrap_or(created);
        let id: meerkat::WorkItemId =
            serde_json::from_value(item["id"].clone()).expect("the item's id");
        let service = self
            .host
            .workgraph_service()
            .expect("the WorkGraph service");
        let claimed = service
            .claim(ClaimWorkItemRequest {
                id: id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: item["revision"].as_u64().expect("the item's revision"),
                owner: WorkOwner::new(member_key(&self.mob_id, offerer)),
                lease_seconds: None,
                lease_expires_at: None,
            })
            .await
            .expect("the member claims the item");
        let offered = self
            .as_member(offerer)
            .await
            .offer_order(
                OfferWorkOrderRequest::transfer(
                    WorkOrderDesignation::local(member_key(&self.mob_id, acceptor)),
                    id,
                    claimed.revision,
                ),
                WorkAdmissionKey::new(key).expect("a key"),
            )
            .await
            .expect("the member's offer to its colleague is admitted");
        let order_id = json!(offered.receipt().expect("the offer commits").order_id);
        let offered = self.order_read_by_member(offerer, &order_id).await;
        self.accepted_by_member(acceptor, &offered, &format!("{key}-accepted"))
            .await;
        let order = self.order_read_by_member(offerer, &order_id).await;
        assert_eq!(order["state"], "accepted", "{order}");
        order
    }

    /// Place the member `member` again: it holds another seat afterwards.
    async fn placed_again(&self, member: &str) {
        Box::pin(
            self.host
                .mob_handle()
                .respawn(meerkat_mob::AgentIdentity::from(member), None),
        )
        .await
        .expect("the member is respawned");
    }

    /// Retire the member `member`: the roster holds no such member
    /// afterwards.
    async fn retired(&self, member: &str) {
        Box::pin(
            self.host
                .mob_handle()
                .retire(meerkat_mob::AgentIdentity::from(member)),
        )
        .await
        .expect("the member is retired");
        let facts = self.host.work_order_host_facts(self.host.mob_handle());
        let key = member_key(&self.mob_id, member);
        for _ in 0..400 {
            if facts.member_seat(&key).await == meerkat::WorkMemberSeatFact::NoSeat {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("the roster still holds {member}");
    }
}

/// `order` without the key and request digest of each input its decisions
/// record (`decisions[].identity`).
fn without_input_identities(order: &Value) -> Value {
    let mut order = order.clone();
    if let Some(decisions) = order.get_mut("decisions").and_then(Value::as_array_mut) {
        for decision in decisions {
            if let Some(decision) = decision.as_object_mut() {
                decision.remove("identity");
            }
        }
    }
    order
}

/// The key of the member `member` of the mob `mob`.
fn member_key(mob: &MobId, member: &str) -> WorkOwnerKey {
    meerkat_mob::lower_agent_identity_owner_key(mob, &meerkat_mob::AgentIdentity::from(member))
        .expect("the member's key")
}

/// One request of `person` on `console`'s request door, under the request
/// id every row uses: the answer's document.
async fn ask(console: &axum::Router, person: &str, method: &str, params: Value) -> Value {
    let body = json!({"jsonrpc": "2.0", "id": "row", "method": method, "params": params});
    let request = Request::builder()
        .method("POST")
        .uri("/console/rpc")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {}", token(person)))
        .body(axum::body::Body::from(body.to_string()))
        .expect("a request");
    let response = tokio::time::timeout(Duration::from_secs(40), console.clone().oneshot(request))
        .await
        .expect("the console answers in time")
        .expect("the console answers");
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 1 << 22)
        .await
        .expect("the answer's body");
    let text = String::from_utf8_lossy(&body);
    assert_eq!(status, StatusCode::OK, "{method} as {person}: {text}");
    serde_json::from_slice(&body)
        .unwrap_or_else(|error| panic!("{method} as {person} answers JSON ({error}): {text}"))
}

fn result(answer: &Value) -> &Value {
    assert!(
        answer.get("error").is_none_or(Value::is_null),
        "the method answers a result: {answer}"
    );
    &answer["result"]
}

fn error(answer: &Value) -> &Value {
    assert!(
        answer.get("result").is_none_or(Value::is_null),
        "the method answers an error: {answer}"
    );
    &answer["error"]
}

/// The orders of a list or a pending read.
fn orders(answer: &Value) -> Vec<Value> {
    result(answer)["orders"]
        .as_array()
        .unwrap_or_else(|| panic!("the read answers its orders: {answer}"))
        .clone()
}

/// Whether `answer` is the console's own access refusal of `action`: the
/// refusal of a console method the rules deny its caller, with the action
/// and no resource, and no word of an order.
fn refuses_the_access(answer: &Value, action: &str) -> bool {
    let error = &answer["error"];
    error["code"] == json!(crate::http_console::ACCESS_DENIED_RPC_CODE)
        && error["data"] == json!({"kind": "access_denied", "action": action, "resource": null})
}

/// Whether `answer` is the console's own read-only refusal.
fn refuses_as_read_only(answer: &Value) -> bool {
    let error = &answer["error"];
    error["code"] == json!(-32010) && error["data"] == json!({"kind": "read_only"})
}

/// Whether `answer` is Core's refusal `kind`, relayed by an order door.
fn refuses_the_order(answer: &Value, kind: &str) -> bool {
    let error = &answer["error"];
    error["code"] == json!(crate::rpc::work_order_methods::WORK_ORDER_REFUSED_CODE)
        && error["data"]["kind"] == json!(kind)
}

/// The params of an offer of the item `item` to the member `member`, under
/// `key`: Core's request for a transfer, with the acceptor by name.
fn offer_to(member: &str, item: &(Value, u64), key: &str) -> Value {
    let any = WorkOrderDesignation::local(WorkOwnerKey::principal("anyone").expect("a key"));
    let item_id = serde_json::from_value(item.0.clone()).expect("the item's id");
    let request = OfferWorkOrderRequest::transfer(any, item_id, item.1);
    let mut params = serde_json::to_value(&request).expect("the request in JSON");
    let object = params.as_object_mut().expect("an object");
    object.insert(
        "acceptor".to_string(),
        json!({ "kind": "member", "member": member }),
    );
    object.insert("operation_key".to_string(), json!(key));
    params
}

/// The params of an input on `order` at the version it was read at, under
/// `key`: a withdrawal, an accept or a sever as they are, and the base of a
/// decline and a close.
fn input_on(order: &Value, key: &str) -> Value {
    json!({
        "operation_key": key,
        "order_id": order["id"],
        "expected_version": order["version"],
    })
}

/// The params of a withdrawal of `order` at the version it was read at.
fn withdrawal_of(order: &Value, key: &str) -> Value {
    input_on(order, key)
}

/// The params of a decline of `order`, with a reason.
fn decline_of(order: &Value, key: &str) -> Value {
    let mut params = input_on(order, key);
    params["reason"] = json!({ "note": "not this person's to do" });
    params
}

/// The params of a close of `order` as called off, with a reason.
fn close_of(order: &Value, key: &str) -> Value {
    let mut params = input_on(order, key);
    params["outcome"] = json!("cancelled");
    params["reason"] = json!({ "note": "called off" });
    params
}

/// The three inputs of an acceptor on `order`, each under a key of its own
/// that starts with `key`.
fn acceptor_inputs(order: &Value, key: &str) -> Vec<(&'static str, Value)> {
    vec![
        (ACCEPT, input_on(order, &format!("{key}-accept"))),
        (DECLINE, decline_of(order, &format!("{key}-decline"))),
        (CLOSE, close_of(order, &format!("{key}-close"))),
    ]
}

/// `answer` with the order id `id` its request named taken out: Core's
/// refusal of an order names the id it was asked about, and two answers
/// about two ids are the same answer when they differ in that id alone.
fn apart_from_the_order_named(answer: &Value, id: &Value) -> String {
    let id = id.as_str().expect("an order id");
    answer.to_string().replace(id, "<the order named>")
}

/// Whether `answer` is what an order door answers for an id no order has,
/// and nothing more: Core's `order_not_found`, naming the id that was asked
/// and no other member.
fn no_such_order(answer: &Value, id: &Value) -> bool {
    let error = &answer["error"];
    error["code"] == json!(crate::rpc::work_order_methods::WORK_ORDER_REFUSED_CODE)
        && error["data"] == json!({"kind": "order_not_found", "order_id": id})
}

/// An order id no order has.
fn absent_order() -> Value {
    json!(meerkat::WorkOrderId::generated())
}

/// A declaration at `revision` whose one row names `member` of `mob` as the
/// acceptor of a pair of its own.
fn declaration(revision: u64, mob: &str, member: &str) -> String {
    format!(
        "[work_order_exchange]\nrevision = {revision}\n\n[[work_order_exchange.pair]]\n\
         id = \"desk-to-{member}\"\nofferer_mob = \"front-desk\"\nofferer_members = [\"liaison\"]\n\
         acceptor_mob = \"{mob}\"\nacceptor_member = \"{member}\"\n"
    )
}

/// The exchange's read says whether this run declared the table, on the
/// console's door as on the host's, and the answer of the host's apply
/// says it too: false in a run that was given no declaration, true in the
/// apply's answer and in every read after it, on a read-only console too.
#[tokio::test]
async fn the_consoles_exchange_read_and_the_applys_answer_say_whether_this_run_declared_the_table()
{
    let desk = desk().await;
    let mob = desk.mob_id.as_str();
    let before = ask(&desk.console, OPERATOR, EXCHANGES_GET, json!({})).await;
    assert_eq!(
        result(&before)["declared_in_this_run"],
        json!(false),
        "{before}"
    );

    desk.seat("intake").await;
    let applied = stdio(
        &desk.host,
        EXCHANGES_APPLY,
        json!({ "declaration": declaration(1, mob, "intake") }),
    )
    .await;
    assert_eq!(result(&applied)["outcome"], "applied", "{applied}");
    assert_eq!(
        result(&applied)["declared_in_this_run"],
        json!(true),
        "the apply's answer: {applied}"
    );

    for (console, named) in [
        (&desk.console, "the console"),
        (&desk.read_only_console, "the read-only console"),
    ] {
        let read = ask(console, OPERATOR, EXCHANGES_GET, json!({})).await;
        assert_eq!(
            result(&read)["declared_in_this_run"],
            json!(true),
            "on {named}: {read}"
        );
    }
    desk.host.shutdown().await;
}

/// The exchange's read on the console needs `runtime.admin`: a person
/// without it, with or without the WorkGraph grants, reads the console's
/// access refusal, the same before and after the host applied a
/// declaration; a person with it, by a rule or as an administrator, reads
/// what the host's own door reads, on a read-only console too.
#[tokio::test]
async fn the_exchange_read_is_refused_without_runtime_admin_and_served_with_it() {
    let desk = desk().await;
    let mob = desk.mob_id.as_str();
    let before = desk.ask(VIEWER, EXCHANGES_GET, json!({})).await;
    assert!(refuses_the_access(&before, "runtime.admin"), "{before}");

    desk.seat("intake").await;
    let applied = stdio(
        &desk.host,
        EXCHANGES_APPLY,
        json!({ "declaration": declaration(1, mob, "intake") }),
    )
    .await;
    assert_eq!(result(&applied)["outcome"], "applied", "{applied}");

    for person in [NOBODY, VIEWER, WRITER, MANAGER] {
        let refused = desk.ask(person, EXCHANGES_GET, json!({})).await;
        assert_eq!(
            refused, before,
            "{person} holds no runtime.admin and reads the refusal, which says nothing of what \
             is applied"
        );
    }

    let by_the_host = stdio(&desk.host, EXCHANGES_GET, json!({})).await;
    let by_the_host = result(&by_the_host);
    assert_eq!(by_the_host["revision"], 1, "{by_the_host}");
    assert_eq!(
        by_the_host["pairs"][0]["id"], "desk-to-intake",
        "{by_the_host}"
    );
    assert_eq!(
        by_the_host["members"][0]["standing"], "pinned",
        "{by_the_host}"
    );
    for person in [OPERATOR, ROOT] {
        for (console, named) in [
            (&desk.console, "the console"),
            (&desk.read_only_console, "the read-only console"),
        ] {
            let read = ask(console, person, EXCHANGES_GET, json!({})).await;
            assert_eq!(
                result(&read),
                by_the_host,
                "{person} holds runtime.admin and reads on {named} what the host's door reads"
            );
        }
    }
    desk.host.shutdown().await;
}

/// The exchange's apply is no method of the console. A caller with
/// `runtime.admin` is answered as for a name the console does not have:
/// the whole answer is the one for an unknown door of the exchange, and its
/// error has the code and the members of the answer for an unknown console
/// method. A caller without `runtime.admin` reads the access refusal, as
/// for every name of the exchange's doors. Nothing is applied either way,
/// on a read-only console too.
#[tokio::test]
async fn the_exchange_apply_is_no_method_of_the_console() {
    let desk = desk().await;
    let mob = desk.mob_id.as_str();
    desk.seat("intake").await;
    let apply = json!({ "declaration": declaration(1, mob, "intake") });

    for person in [OPERATOR, ROOT] {
        let refused = desk.ask(person, EXCHANGES_APPLY, apply.clone()).await;
        let unknown_door = desk
            .ask(
                person,
                "meta/workgraph/exchanges/no_such_door",
                apply.clone(),
            )
            .await;
        let unknown_method = desk.ask(person, "meta/no_such_method", apply.clone()).await;
        assert_eq!(error(&refused)["code"], -32601, "{refused}");
        assert_eq!(
            refused, unknown_door,
            "{person}: the apply is answered as a door the exchange does not have"
        );
        let members = |answer: &Value| -> Vec<String> {
            let mut members: Vec<String> = error(answer)
                .as_object()
                .expect("an error object")
                .keys()
                .cloned()
                .collect();
            members.sort();
            members
        };
        assert_eq!(
            (error(&refused)["code"].clone(), members(&refused)),
            (
                error(&unknown_method)["code"].clone(),
                members(&unknown_method)
            ),
            "{person}: the apply is answered with the code and the members of an unknown \
             method's answer: {refused} / {unknown_method}"
        );
        assert_eq!(
            error(&refused).get("data"),
            error(&unknown_method).get("data"),
            "{person}: and with no more data: {refused}"
        );
    }

    // A caller without runtime.admin: the access refusal, for the apply as
    // for any other name of the exchange's doors.
    let without = desk.ask(MANAGER, EXCHANGES_APPLY, apply.clone()).await;
    assert!(refuses_the_access(&without, "runtime.admin"), "{without}");
    assert_eq!(
        without,
        desk.ask(
            MANAGER,
            "meta/workgraph/exchanges/no_such_door",
            apply.clone()
        )
        .await,
        "a caller without runtime.admin cannot tell the apply from a door the exchange does \
         not have"
    );

    // A read-only console serves no apply either.
    let read_only = ask(&desk.read_only_console, OPERATOR, EXCHANGES_APPLY, apply).await;
    assert!(
        !error(&read_only).is_null(),
        "a read-only console applies nothing: {read_only}"
    );

    let read = stdio(&desk.host, EXCHANGES_GET, json!({})).await;
    assert_eq!(
        result(&read)["revision"],
        Value::Null,
        "no console request applied a declaration"
    );
    assert_eq!(result(&read)["pairs"], json!([]), "{read}");
    desk.host.shutdown().await;
}

/// The order doors under the two WorkGraph grants. A person with
/// `workgraph.view` alone is served the three reads and refused the six
/// writes; with `workgraph.manage` alone the writes are served and the
/// reads refused; with both, all of them; with neither, none. A refusal is
/// the console's own access refusal, with the action and nothing of an
/// order: it is the same answer for an order that exists and for an id no
/// order has, and a refused write writes nothing.
#[tokio::test]
async fn the_order_doors_read_under_view_and_write_under_manage() {
    let desk = desk().await;
    desk.seat("clerk").await;
    let order = desk
        .order_offered_by(MANAGER, "clerk", "manager-offers")
        .await;
    let absent = absent_order();
    let spare = desk.item_held_by(MANAGER, "an item nobody offers").await;

    // The requests of every order door, about the order that exists and
    // about an id no order has. A refusal by the rules is the same for
    // both.
    let requests = |about: &Value, key: &str| -> Vec<(&'static str, Value)> {
        let mut requests = vec![
            (GET, json!({ "order_id": about["id"] })),
            (LIST, json!({})),
            (PENDING, json!({})),
            (OFFER, offer_to("clerk", &spare, key)),
            (WITHDRAW, withdrawal_of(about, key)),
        ];
        requests.extend(acceptor_inputs(about, key));
        requests.push((SEVER, input_on(about, &format!("{key}-sever"))));
        requests
    };
    let no_such = json!({ "id": absent, "version": 1 });
    assert_eq!(
        requests(&order, "every-door")
            .iter()
            .map(|(method, _)| *method)
            .collect::<Vec<_>>(),
        ORDER_READS
            .into_iter()
            .chain(ORDER_WRITES)
            .collect::<Vec<_>>(),
        "the row asks every order door"
    );

    for (person, reads, writes) in [
        (NOBODY, false, false),
        (VIEWER, true, false),
        (WRITER, false, true),
    ] {
        let key = format!("{}-tries", person.split('@').next().unwrap_or(person));
        let about_the_order = requests(&order, &key);
        let about_no_order = requests(&no_such, &key);
        for ((method, params), (_, of_no_order)) in about_the_order.into_iter().zip(about_no_order)
        {
            let (allowed, action) = if ORDER_READS.contains(&method) {
                (reads, "workgraph.view")
            } else {
                (writes, "workgraph.manage")
            };
            let answer = desk.ask(person, method, params).await;
            if allowed {
                assert!(
                    !refuses_the_access(&answer, action),
                    "{person} holds {action}: {method} is not refused by the rules: {answer}"
                );
                continue;
            }
            assert!(
                refuses_the_access(&answer, action),
                "{person} holds no {action}: {method} is refused by the rules: {answer}"
            );
            assert_eq!(
                answer,
                desk.ask(person, method, of_no_order).await,
                "{person}, {method}: the refusal is the same for an order that exists and for \
                 an id no order has"
            );
        }
    }
    assert_eq!(
        desk.offered_by(MANAGER).await,
        vec![order.clone()],
        "no refused write changed the order"
    );

    // What a served read answers a person who is no party of the order:
    // lists without it, and for the order the answer for an id no order
    // has.
    for method in [LIST, PENDING] {
        let listed = desk.ask(VIEWER, method, json!({})).await;
        assert_eq!(
            result(&listed),
            &json!({"orders": [], "next_cursor": null}),
            "{method}: {listed}"
        );
    }
    let not_a_party = desk
        .ask(VIEWER, GET, json!({ "order_id": order["id"] }))
        .await;
    assert!(no_such_order(&not_a_party, &order["id"]), "{not_a_party}");
    assert_eq!(
        apart_from_the_order_named(&not_a_party, &order["id"]),
        apart_from_the_order_named(
            &desk.ask(VIEWER, GET, json!({ "order_id": absent })).await,
            &absent
        ),
        "a reader who is no party of an order reads what an id no order has reads"
    );

    // A person with workgraph.manage alone writes: an offer of its own
    // item, and the withdrawal of it by the receipt's order and version.
    let item = desk
        .item_held_by(WRITER, "an item the writer hands on")
        .await;
    let offered = desk
        .ask(WRITER, OFFER, offer_to("clerk", &item, "writer-offers"))
        .await;
    assert_eq!(result(&offered)["outcome"], "committed", "{offered}");
    let receipt = &result(&offered)["receipt"];
    let withdrawn = desk
        .ask(
            WRITER,
            WITHDRAW,
            json!({
                "operation_key": "writer-withdraws",
                "order_id": receipt["order_id"],
                "expected_version": receipt["order_version"],
            }),
        )
        .await;
    assert_eq!(result(&withdrawn)["outcome"], "committed", "{withdrawn}");

    // A person with both grants: the reads, an offer and a withdrawal. (The
    // three inputs of an acceptor are asked in the row of an order offered
    // to a person.)
    let read = desk
        .ask(MANAGER, GET, json!({ "order_id": order["id"] }))
        .await;
    assert_eq!(result(&read), &order);
    for method in [LIST, PENDING] {
        assert_eq!(
            orders(&desk.ask(MANAGER, method, json!({})).await),
            vec![order.clone()],
            "{method}"
        );
    }
    let second = desk
        .ask(
            MANAGER,
            OFFER,
            offer_to("clerk", &spare, "manager-offers-again"),
        )
        .await;
    assert_eq!(result(&second)["outcome"], "committed", "{second}");
    let withdrawn = desk
        .ask(
            MANAGER,
            WITHDRAW,
            withdrawal_of(&order, "manager-withdraws"),
        )
        .await;
    assert_eq!(result(&withdrawn)["outcome"], "committed", "{withdrawn}");
    let left = desk.offered_by(MANAGER).await;
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(left[0]["id"], result(&second)["receipt"]["order_id"]);
    desk.host.shutdown().await;
}

/// A person decides and closes the orders offered to them, under
/// `workgraph.manage`: an accept commits once under its key and replays, a
/// decline commits with its reason, and the holder closes the order it
/// accepted. A signed-in person who is not the order's acceptor, with the
/// same grants, is answered each of the three as for an order that does not
/// exist: the same document but for the id the request named, whatever
/// version the request states and whatever state the order is in, so
/// nothing of its version, its state or its parties is told; and nothing is
/// written. With `workgraph.view` alone the three are refused by the rules,
/// and on a read-only console they are refused as every write is.
#[tokio::test]
async fn a_person_decides_and_closes_the_orders_offered_to_them_and_no_other_persons() {
    let desk = desk().await;
    desk.seat("liaison").await;
    for key in ["liaison-offers-1", "liaison-offers-2", "liaison-offers-3"] {
        desk.offered_by_member("liaison", MANAGER, key).await;
    }
    let offered = desk.offered_to(MANAGER).await;
    assert_eq!(offered.len(), 3, "{offered:?}");
    let (to_accept, to_decline, untouched) = (&offered[0], &offered[1], &offered[2]);
    let absent = absent_order();

    // With workgraph.view alone, and with no grant: the rules refuse.
    for person in [VIEWER, NOBODY] {
        for (method, params) in acceptor_inputs(to_accept, "no-manage") {
            let refused = desk.ask(person, method, params).await;
            assert!(
                refuses_the_access(&refused, "workgraph.manage"),
                "{method} as {person}: {refused}"
            );
        }
    }
    // On a read-only console: refused as every write is, for the acceptor
    // too.
    let item_write = ask(
        &desk.read_only_console,
        MANAGER,
        "meta/workgraph/create",
        json!({ "title": "an item of a read-only console" }),
    )
    .await;
    assert!(refuses_as_read_only(&item_write), "{item_write}");
    for (method, params) in acceptor_inputs(to_accept, "read-only") {
        assert_eq!(
            ask(&desk.read_only_console, MANAGER, method, params).await,
            item_write,
            "{method} on a read-only console"
        );
    }

    // A person with the same grants who is not the acceptor: each input is
    // answered as for an id no order has, at the order's version and at
    // another.
    let not_the_acceptors = |order: &Value, key: &str| {
        let mut at_another_version = order.clone();
        at_another_version["version"] = json!(order["version"].as_u64().unwrap_or(0) + 5);
        let mut inputs = acceptor_inputs(order, key);
        inputs.extend(acceptor_inputs(
            &at_another_version,
            &format!("{key}-other-version"),
        ));
        inputs
    };
    let of_no_order = |key: &str| acceptor_inputs(&json!({ "id": absent, "version": 1 }), key);
    for (method, params) in not_the_acceptors(to_accept, "colleague") {
        let answer = desk.ask(COLLEAGUE, method, params).await;
        assert!(
            no_such_order(&answer, &to_accept["id"]),
            "{method} by a person who is not the acceptor: {answer}"
        );
        let (_, absent_params) = of_no_order("colleague")
            .into_iter()
            .find(|(asked, _)| *asked == method)
            .expect("the same input on no order");
        assert_eq!(
            apart_from_the_order_named(&answer, &to_accept["id"]),
            apart_from_the_order_named(&desk.ask(COLLEAGUE, method, absent_params).await, &absent),
            "{method}: a person who is not the acceptor is answered as for an order that does \
             not exist"
        );
    }
    assert_eq!(
        desk.offered_to(MANAGER).await,
        offered,
        "no input of another person changed an order"
    );

    // The acceptor decides.
    let accepted = desk
        .ask(MANAGER, ACCEPT, input_on(to_accept, "manager-accepts"))
        .await;
    assert_eq!(result(&accepted)["outcome"], "committed", "{accepted}");
    let again = desk
        .ask(MANAGER, ACCEPT, input_on(to_accept, "manager-accepts"))
        .await;
    assert_eq!(result(&again)["outcome"], "replayed", "{again}");
    let held = desk.order_read_by(MANAGER, &to_accept["id"]).await;
    assert_eq!(held["state"], "accepted", "{held}");
    let declined = desk
        .ask(MANAGER, DECLINE, decline_of(to_decline, "manager-declines"))
        .await;
    assert_eq!(result(&declined)["outcome"], "committed", "{declined}");
    assert_eq!(
        desk.order_read_by(MANAGER, &to_decline["id"]).await["state"],
        "declined"
    );

    // The accepted order is still no order for the other person: its state
    // changed, and the answer did not.
    for (method, params) in not_the_acceptors(&held, "colleague-after") {
        let answer = desk.ask(COLLEAGUE, method, params).await;
        assert!(
            no_such_order(&answer, &held["id"]),
            "{method} on an accepted order by a person who is no party: {answer}"
        );
    }
    assert_eq!(
        desk.order_read_by(MANAGER, &held["id"]).await,
        held,
        "the accepted order stands as it was"
    );

    // The holder closes the order it accepted.
    let closed = desk
        .ask(MANAGER, CLOSE, close_of(&held, "manager-closes"))
        .await;
    assert_eq!(result(&closed)["outcome"], "committed", "{closed}");
    assert_eq!(
        desk.order_read_by(MANAGER, &held["id"]).await["state"],
        "closed"
    );
    assert_eq!(
        desk.offered_to(MANAGER).await,
        vec![untouched.clone()],
        "the third offer is still pending for the person"
    );
    desk.host.shutdown().await;
}

/// The console's read-only switch: every order write is refused with the
/// console's read-only refusal, the one a WorkGraph item write gets there,
/// whoever asks, and writes nothing; the three reads are served with what
/// the console that takes changes reads.
#[tokio::test]
async fn a_read_only_console_refuses_the_order_writes_and_serves_the_reads() {
    let desk = desk().await;
    desk.seat("clerk").await;
    let order = desk
        .order_offered_by(MANAGER, "clerk", "manager-offers")
        .await;
    let spare = desk.item_held_by(MANAGER, "an item nobody offers").await;
    let read_only = &desk.read_only_console;

    let item_write = ask(
        read_only,
        MANAGER,
        "meta/workgraph/create",
        json!({ "title": "an item of a read-only console" }),
    )
    .await;
    assert!(refuses_as_read_only(&item_write), "{item_write}");
    let mut writes = vec![
        (OFFER, offer_to("clerk", &spare, "read-only-offer")),
        (WITHDRAW, withdrawal_of(&order, "read-only-withdrawal")),
        (SEVER, input_on(&order, "read-only-sever")),
    ];
    writes.extend(acceptor_inputs(&order, "read-only"));
    let mut asked: Vec<&str> = writes.iter().map(|(method, _)| *method).collect();
    asked.sort_unstable();
    let mut every_write = ORDER_WRITES.to_vec();
    every_write.sort_unstable();
    assert_eq!(asked, every_write, "the row asks every order write");
    for person in [MANAGER, NOBODY, STEWARD] {
        for (method, params) in &writes {
            let refused = ask(read_only, person, method, params.clone()).await;
            assert_eq!(
                refused, item_write,
                "{method} as {person} on a read-only console is refused as every write is"
            );
        }
    }

    let read = ask(read_only, MANAGER, GET, json!({ "order_id": order["id"] })).await;
    assert_eq!(
        result(&read),
        &order,
        "the read-only console reads the order"
    );
    for method in [LIST, PENDING] {
        let listed = ask(read_only, MANAGER, method, json!({})).await;
        assert_eq!(orders(&listed), vec![order.clone()], "{method}");
    }
    assert_eq!(
        desk.offered_by(MANAGER).await,
        vec![order],
        "the refused writes wrote nothing: the order stands at its version and the spare item \
         was not offered"
    );
    desk.host.shutdown().await;
}

/// A host of one mob with a WorkGraph whose launch is a candidate, as a
/// console that requires a sign-in and enforces [`access_rules`].
async fn candidate_console(state: &tempfile::TempDir) -> (UnifiedRuntime, axum::Router) {
    let definition = definition("console-orders-candidate");
    let workgraph = crate::workgraph_wiring::scoped_workgraph_service(
        Arc::new(MemoryWorkGraphStore::new()),
        definition.id.as_str(),
    );
    candidate_console_over(state, definition, workgraph).await
}

/// [`candidate_console`], of the mob `definition` over the WorkGraph
/// `workgraph`: a candidate launch beside a graph that can already hold
/// what an earlier launch of the mob wrote.
async fn candidate_console_over(
    state: &tempfile::TempDir,
    definition: meerkat_mob::MobDefinition,
    workgraph: WorkGraphService,
) -> (UnifiedRuntime, axum::Router) {
    let namespace = definition.id.to_string();
    let spec = crate::MobBootstrapSpec::ephemeral(
        definition,
        meerkat_mob::MobStorage::in_memory(),
        state.path().to_path_buf(),
        4,
        None,
    )
    .expect("ephemeral spec")
    .with_workgraph_service(Some(workgraph))
    .with_options(crate::MobBootstrapOptions {
        allow_ephemeral_sessions: true,
        notify_orchestrator_on_resume: true,
        default_llm_client: Some(Arc::new(meerkat_client::TestClient::default())),
    })
    .with_composition_authority(
        crate::mob_composition_manifest::CompositionAuthority::NonAuthoritative,
    );
    let mut host = Box::pin(UnifiedRuntime::bootstrap_with_options(
        spec,
        crate::MetaConfig {
            modules: Vec::new(),
            discovery: crate::DiscoverySpec {
                namespace,
                modules: Vec::new(),
            },
            pre_spawn: Vec::new(),
        },
        Vec::new(),
        Duration::from_secs(2),
        crate::runtime::RuntimeOptions::default(),
        Arc::new(crate::InMemoryMetadataStore::new()),
    ))
    .await
    .expect("a candidate launch");
    assert!(!host.mob_runtime().speaks_for_composition());
    host.set_access_controller(AccessController::new(access_rules()).expect("the controller"));
    let console = host.build_reference_app_router(sign_in(false));
    (host, console)
}

/// A candidate launch: every order write is refused with the candidate's
/// typed refusal, before the access rules and before anything is read, and
/// so is the exchange's apply; the three order reads and the exchange's
/// read are served. The predicate a candidate refuses by says the same of
/// each door.
#[tokio::test]
async fn a_candidate_launch_refuses_the_order_writes_and_serves_the_reads() {
    for method in ORDER_WRITES.into_iter().chain([EXCHANGES_APPLY]) {
        assert!(
            crate::rpc::candidate_launch_refuses(method, &json!({}), None),
            "a candidate refuses {method}"
        );
    }
    for method in ORDER_READS.into_iter().chain([EXCHANGES_GET]) {
        assert!(
            !crate::rpc::candidate_launch_refuses(method, &json!({}), None),
            "a candidate serves {method}"
        );
    }

    let state = tempfile::tempdir().expect("a state directory");
    let (host, console) = candidate_console(&state).await;
    let candidate = |answer: &Value| {
        let error = error(answer);
        error["code"] == json!(crate::mob_announcements::rpc::ANNOUNCEMENTS_REFUSED_CODE)
            && error["data"] == json!({"kind": "candidate_launch"})
    };
    let no_item = (json!(meerkat::WorkItemId::generated()), 1);
    let no_order = json!({ "id": absent_order(), "version": 1 });
    let mut writes = vec![
        (OFFER, offer_to("clerk", &no_item, "candidate-offer")),
        (WITHDRAW, withdrawal_of(&no_order, "candidate-withdrawal")),
        (SEVER, input_on(&no_order, "candidate-sever")),
    ];
    writes.extend(acceptor_inputs(&no_order, "candidate"));
    assert_eq!(writes.len(), ORDER_WRITES.len(), "every order write");
    for person in [MANAGER, NOBODY] {
        for (method, params) in &writes {
            let refused = ask(&console, person, method, params.clone()).await;
            assert!(
                candidate(&refused),
                "{method} as {person} on a candidate launch: {refused}"
            );
        }
    }
    for method in [LIST, PENDING] {
        let listed = ask(&console, MANAGER, method, json!({})).await;
        assert_eq!(
            result(&listed),
            &json!({"orders": [], "next_cursor": null}),
            "{method} on a candidate launch"
        );
    }
    let read = ask(
        &console,
        MANAGER,
        GET,
        json!({ "order_id": no_order["id"] }),
    )
    .await;
    assert!(
        no_such_order(&read, &no_order["id"]),
        "the read reaches Core on a candidate launch: {read}"
    );
    let exchange = ask(&console, OPERATOR, EXCHANGES_GET, json!({})).await;
    assert_eq!(result(&exchange)["pairs"], json!([]), "{exchange}");
    host.shutdown().await;
}

/// An offer to a member hidden from its caller. A member private to
/// another person is seated, and is no party of an order: an administrator,
/// who sees it, is refused an offer to it by what the member is, on the
/// console and on the host's own door alike, and nothing is written. A
/// caller the member is hidden from is answered what an offer to a name no
/// member holds is answered,
/// whether it names the member by its name or by its owner key, and what an
/// offer to a declared member no apply reached is answered: the answers are
/// one document, and nothing is written. For an offer that could commit
/// that document is Core's one refusal about an acceptor. For an offer that
/// could not commit whoever the acceptor is (an item the caller does not
/// hold, an item no graph has, an item at another revision, a key the
/// caller already used) it is what Core answers such an offer.
#[tokio::test]
async fn an_offer_to_a_member_hidden_from_the_caller_is_answered_as_every_acceptor_refusal_is() {
    let desk = desk().await;
    let mob = desk.mob_id.as_str();
    desk.seat("clerk").await;
    desk.seat_private("confidant").await;
    // A declared member that is seated after the apply: no apply reached
    // its seat.
    let applied = stdio(
        &desk.host,
        EXCHANGES_APPLY,
        json!({ "declaration": declaration(1, mob, "intake") }),
    )
    .await;
    assert_eq!(result(&applied)["outcome"], "applied", "{applied}");
    desk.seat("intake").await;

    let held = desk
        .item_held_by(MANAGER, "an item the manager holds")
        .await;
    let of_a_colleague = desk
        .item_held_by(COLLEAGUE, "an item a colleague holds")
        .await;
    let used = desk.order_offered_by(MANAGER, "clerk", "a-used-key").await;
    assert_eq!(used["state"], "offered", "{used}");
    let offers: Vec<(&str, (Value, u64), &str)> = vec![
        ("an item the caller holds", held.clone(), "to-a-member"),
        (
            "an item a colleague holds",
            of_a_colleague.clone(),
            "to-a-member-of-a-colleague",
        ),
        (
            "an item no graph has",
            (json!(meerkat::WorkItemId::generated()), 1),
            "to-a-member-of-no-graph",
        ),
        (
            "an item at another revision",
            (held.0.clone(), held.1 + 7),
            "to-a-member-at-another-revision",
        ),
        ("a key the caller used", held.clone(), "a-used-key"),
    ];
    // The hidden member in Core's own form of an acceptor: a local owner,
    // by the member's owner key.
    let hidden_by_its_key = json!({
        "kind": "local",
        "key": member_key(&desk.mob_id, "confidant"),
    });
    let mut told_apart = Vec::new();
    for (what, item, key) in &offers {
        let to_nobody = desk.ask(MANAGER, OFFER, offer_to("ghost", item, key)).await;
        for (acceptor, to) in [
            (
                "a member hidden from the caller, by its name",
                json!({ "kind": "member", "member": "confidant" }),
            ),
            (
                "a member hidden from the caller, by its owner key",
                hidden_by_its_key.clone(),
            ),
            (
                "a declared member no apply reached",
                json!({ "kind": "member", "member": "intake" }),
            ),
        ] {
            let mut params = offer_to("ghost", item, key);
            params["acceptor"] = to;
            let answer = desk.ask(MANAGER, OFFER, params).await;
            if answer != to_nobody {
                told_apart.push(format!(
                    "{what}, to {acceptor}: {}\n  to a name no member holds: {}",
                    answer["error"], to_nobody["error"]
                ));
            }
        }
    }
    assert!(
        told_apart.is_empty(),
        "an offer is answered otherwise than an offer to a name no member holds:\n{}",
        told_apart.join("\n")
    );
    // What the one answer is, for the offer that could commit, in both
    // spellings of the hidden member.
    let mut by_its_key = offer_to("ghost", &held, "to-a-member");
    by_its_key["acceptor"] = hidden_by_its_key;
    for params in [offer_to("confidant", &held, "to-a-member"), by_its_key] {
        let refused = desk.ask(MANAGER, OFFER, params).await;
        assert_eq!(
            error(&refused)["code"],
            crate::rpc::work_order_methods::WORK_ORDER_REFUSED_CODE,
            "{refused}"
        );
        assert_eq!(
            error(&refused)["data"],
            json!({"kind": "authority_not_live"}),
            "{refused}"
        );
    }
    assert_eq!(
        desk.offered_by(MANAGER).await,
        vec![used],
        "no refused offer wrote an order"
    );

    // The refused key commits to a member the caller sees: the refusals
    // were about the acceptor.
    let to_the_clerk = desk
        .ask(MANAGER, OFFER, offer_to("clerk", &held, "to-a-member"))
        .await;
    assert_eq!(
        result(&to_the_clerk)["outcome"],
        "committed",
        "{to_the_clerk}"
    );

    // The hidden member is seated: a caller who sees it is answered what
    // it is. A member private to a person is no party of an order, so the
    // administrator's offer to it, and the host's own, are refused with
    // the WorkGraph's refusal of such a member, in both spellings of the
    // member, and write nothing.
    let of_the_root = desk
        .item_held_by(ROOT, "an item the administrator holds")
        .await;
    let by_its_name = offer_to("confidant", &of_the_root, "root-offers");
    let mut by_its_key = offer_to("ghost", &of_the_root, "root-offers-by-key");
    by_its_key["acceptor"] = json!({
        "kind": "local",
        "key": member_key(&desk.mob_id, "confidant"),
    });
    let mut seen = Vec::new();
    for params in [by_its_name, by_its_key] {
        seen.push((
            "the administrator",
            desk.ask(ROOT, OFFER, params.clone()).await,
        ));
        seen.push((
            "the host's own door",
            stdio(&desk.host, OFFER, params).await,
        ));
    }
    for (who, refused) in &seen {
        assert_eq!(
            (
                &error(refused)["code"],
                &error(refused)["data"]["kind"],
                &error(refused)["data"]["member"],
            ),
            (
                &json!(-32602),
                &json!("private_member_workgraph_target"),
                &json!("confidant"),
            ),
            "{who} sees the private member and is refused an offer to it by what it is: {refused}"
        );
    }
    assert!(
        desk.offered_by(ROOT).await.is_empty(),
        "no offer to the private member wrote an order"
    );
    desk.host.shutdown().await;
}

/// An agent key that holds a name alone (Core's local designation, with no
/// mob before the name) names the member of the door's mob that the name
/// names, so an offer that spells its acceptor so meets the checks the
/// member's own key meets. A member hidden from the caller is answered as a
/// name no member holds is, in every byte, and nothing is written. A member
/// the caller sees takes the offer under its own key, with its seat. A
/// caller who sees a member private to a person is refused by what it is.
#[tokio::test]
async fn an_agent_key_that_holds_a_name_alone_meets_the_checks_the_members_own_key_meets() {
    let desk = desk().await;
    desk.seat("clerk").await;
    desk.seat_private("confidant").await;
    let by_a_bare_key =
        |name: &str| json!({ "kind": "local", "key": { "kind": "agent", "id": name } });

    // A member hidden from the caller.
    let held = desk
        .item_held_by(MANAGER, "an item the manager holds")
        .await;
    let to_nobody = desk
        .ask(MANAGER, OFFER, offer_to("ghost", &held, "to-a-member"))
        .await;
    assert_eq!(
        error(&to_nobody)["data"],
        json!({"kind": "authority_not_live"}),
        "{to_nobody}"
    );
    let mut hidden = offer_to("ghost", &held, "to-a-member");
    hidden["acceptor"] = by_a_bare_key("confidant");
    let answer = desk.ask(MANAGER, OFFER, hidden).await;
    assert_eq!(
        answer, to_nobody,
        "a hidden member named by a bare agent key is answered as a name no member holds"
    );
    assert!(
        desk.offered_by(MANAGER).await.is_empty(),
        "no refused offer wrote an order"
    );

    // A member the caller sees: the same key commits, and the order is the
    // member's.
    let mut seen = offer_to("ghost", &held, "to-a-member");
    seen["acceptor"] = by_a_bare_key("clerk");
    let to_the_clerk = desk.ask(MANAGER, OFFER, seen).await;
    assert_eq!(
        result(&to_the_clerk)["outcome"],
        "committed",
        "{to_the_clerk}"
    );
    let offered = desk.offered_by(MANAGER).await;
    assert_eq!(offered.len(), 1, "{offered:?}");
    assert_eq!(
        offered[0]["acceptor"]["key"],
        serde_json::to_value(member_key(&desk.mob_id, "clerk")).expect("the member's key"),
        "the order is stored under the member's own key: {offered:?}"
    );
    assert!(
        offered[0]["acceptor"]["seat"].is_object(),
        "the acceptor is pinned to the member's seat: {offered:?}"
    );

    // A member private to a person, to callers who see it.
    let of_the_root = desk
        .item_held_by(ROOT, "an item the administrator holds")
        .await;
    let mut private = offer_to("ghost", &of_the_root, "root-offers-by-a-bare-key");
    private["acceptor"] = by_a_bare_key("confidant");
    let seen = [
        (
            "the administrator",
            desk.ask(ROOT, OFFER, private.clone()).await,
        ),
        (
            "the host's own door",
            stdio(&desk.host, OFFER, private).await,
        ),
    ];
    for (who, refused) in &seen {
        assert_eq!(
            (
                &error(refused)["code"],
                &error(refused)["data"]["kind"],
                &error(refused)["data"]["member"],
            ),
            (
                &json!(-32602),
                &json!("private_member_workgraph_target"),
                &json!("confidant"),
            ),
            "{who} sees the private member and is refused an offer to it by what it is: {refused}"
        );
    }
    assert!(
        desk.offered_by(ROOT).await.is_empty(),
        "no offer to the private member wrote an order"
    );
    desk.host.shutdown().await;
}

/// The owner key of the person `email` as a console caller.
fn principal_of(email: &str) -> Value {
    json!({"kind": "principal", "id": email})
}

/// The caller of an order door on the console is the signed-in principal,
/// whatever the request names. An order a person offers names that person
/// as its offerer. Another person with the same grants does not list it,
/// cannot read it and cannot withdraw it, by its id or by naming its
/// offerer; the host's own door, which acts as the host principal, does not
/// list it either, and the console does not list the host's. No member of a
/// request moves the caller: a request that carries an actor, a principal,
/// an offerer or a realm is refused as invalid params and writes nothing.
#[tokio::test]
async fn a_console_caller_acts_as_its_own_principal_whatever_its_request_names() {
    let desk = desk().await;
    desk.seat("clerk").await;
    let order = desk
        .order_offered_by(MANAGER, "clerk", "manager-offers")
        .await;
    assert_eq!(order["offerer"]["key"], principal_of(MANAGER), "{order}");
    assert!(order["subject"]["item"]["item_id"].is_string(), "{order}");

    // The host's own door acts as the host principal.
    let created = stdio(
        &desk.host,
        "meta/workgraph/create",
        json!({ "title": "an item of the host" }),
    )
    .await;
    let created = result(&created);
    let item = created.get("item").unwrap_or(created);
    let claimed = stdio(
        &desk.host,
        "meta/workgraph/claim",
        json!({
            "id": item["id"],
            "expected_revision": item["revision"],
            "owner": {"kind": "principal", "id": "host"},
        }),
    )
    .await;
    let claimed = &result(&claimed)["item"];
    let of_the_host = (
        claimed["id"].clone(),
        claimed["revision"].as_u64().expect("the item's revision"),
    );
    let by_the_host = stdio(
        &desk.host,
        OFFER,
        offer_to("clerk", &of_the_host, "host-offers"),
    )
    .await;
    assert_eq!(
        result(&by_the_host)["outcome"],
        "committed",
        "{by_the_host}"
    );
    let hosts = orders(&stdio(&desk.host, PENDING, json!({})).await);
    assert_eq!(
        hosts.len(),
        1,
        "the host lists its own order alone: {hosts:?}"
    );
    assert_eq!(
        hosts[0]["offerer"]["key"],
        principal_of("host"),
        "{hosts:?}"
    );
    let host_order = hosts[0].clone();

    // The offerer reads its own order and no other.
    assert_eq!(
        orders(&desk.ask(MANAGER, LIST, json!({})).await),
        vec![order.clone()],
        "the manager lists its own order alone"
    );

    // A colleague with the same grants, and the manager about the host's
    // order: no list holds the other's order, whatever the filter names,
    // and the order is read and withdrawn as an id no order has is.
    let designation = |key: Value| json!({"kind": "local", "key": key});
    let absent = absent_order();
    for (person, others, other_offerer) in [
        (COLLEAGUE, &order, principal_of(MANAGER)),
        (MANAGER, &host_order, principal_of("host")),
    ] {
        let own: Vec<Value> = if person == MANAGER {
            vec![order.clone()]
        } else {
            Vec::new()
        };
        for (method, params) in [
            (LIST, json!({})),
            (PENDING, json!({})),
            (PENDING, json!({ "role": "acceptor" })),
            (
                LIST,
                json!({ "offerer": designation(other_offerer.clone()) }),
            ),
            (
                LIST,
                json!({ "item_id": others["subject"]["item"]["item_id"] }),
            ),
        ] {
            let listed = orders(&desk.ask(person, method, params.clone()).await);
            assert!(
                !listed.contains(others),
                "{person}, {method} {params}: another principal's order is not listed: {listed:?}"
            );
            assert!(
                listed.iter().all(|listed| own.contains(listed)),
                "{person}, {method} {params}: only the caller's own orders are listed: {listed:?}"
            );
        }
        let read = desk
            .ask(person, GET, json!({ "order_id": others["id"] }))
            .await;
        assert!(no_such_order(&read, &others["id"]), "{read}");
        assert_eq!(
            apart_from_the_order_named(&read, &others["id"]),
            apart_from_the_order_named(
                &desk.ask(person, GET, json!({ "order_id": absent })).await,
                &absent
            ),
            "{person} reads another principal's order as an id no order has"
        );
        let withdrawn = desk
            .ask(person, WITHDRAW, withdrawal_of(others, "withdraw-anothers"))
            .await;
        assert!(
            no_such_order(&withdrawn, &others["id"]),
            "{person} withdraws no order of another principal: {withdrawn}"
        );
    }
    assert_eq!(
        orders(&stdio(&desk.host, PENDING, json!({})).await),
        vec![host_order],
        "the host's order stands, and the host lists no order of a console caller"
    );

    // No member of a request moves the caller.
    let spare = desk
        .item_held_by(COLLEAGUE, "an item of the colleague")
        .await;
    let moved = [
        ("actor", principal_of(MANAGER)),
        ("actor", principal_of("host")),
        ("principal", json!(MANAGER)),
        ("principal", json!("host")),
        ("authenticated_principal", json!(MANAGER)),
        ("offerer", designation(principal_of(MANAGER))),
        ("as", json!("host")),
        ("realm_id", json!("another-realm")),
    ];
    for (member, value) in &moved {
        let mut requests = vec![
            (OFFER, offer_to("clerk", &spare, "moved-offer")),
            (WITHDRAW, withdrawal_of(&order, "moved-withdrawal")),
            (GET, json!({ "order_id": order["id"] })),
        ];
        requests.extend(acceptor_inputs(&order, "moved"));
        requests.push((SEVER, input_on(&order, "moved-sever")));
        for (method, base) in requests {
            let mut params = base;
            params[*member] = value.clone();
            let refused = desk.ask(COLLEAGUE, method, params).await;
            assert_eq!(
                error(&refused)["code"],
                -32602,
                "{method} with {member} = {value} is invalid params: {refused}"
            );
        }
    }
    // The reads take Core's filter, which has an offerer: a list names one
    // and is still the caller's own (above). Every other such member is
    // refused there too.
    for (member, value) in moved.iter().filter(|(member, _)| *member != "offerer") {
        for method in [LIST, PENDING] {
            let mut params = json!({});
            params[*member] = value.clone();
            let refused = desk.ask(COLLEAGUE, method, params).await;
            assert_eq!(
                error(&refused)["code"],
                -32602,
                "{method} with {member} = {value} is invalid params: {refused}"
            );
        }
    }
    assert!(
        desk.offered_by(COLLEAGUE).await.is_empty(),
        "no refused request offered the colleague's item"
    );
    assert_eq!(
        desk.offered_by(MANAGER).await,
        vec![order],
        "and none withdrew the manager's order"
    );
    desk.host.shutdown().await;
}

/// A sever by a console person with `workgraph.manage` who is neither the
/// order's offerer nor an operator of the host (no `runtime.admin`) severs
/// nothing: the answer is the one for an order that does not exist, the
/// same document but for the id the request named, at the order's version
/// and at another, while the holder sits in its seat and once its seat
/// ended; and nothing is written. A person without `workgraph.manage` reads
/// the access refusal, with `runtime.admin` or without.
#[tokio::test]
async fn a_sever_by_a_person_who_is_neither_the_offerer_nor_an_operator_finds_no_order() {
    let desk = desk().await;
    desk.seat("clerk").await;
    let order = desk
        .order_accepted_by_member(MANAGER, "clerk", "manager-offers")
        .await;
    let absent = absent_order();
    let of_no_order = desk
        .ask(
            COLLEAGUE,
            SEVER,
            input_on(&json!({ "id": absent, "version": 1 }), "colleague-severs"),
        )
        .await;
    assert!(no_such_order(&of_no_order, &absent), "{of_no_order}");
    let mut at_another_version = order.clone();
    at_another_version["version"] = json!(order["version"].as_u64().unwrap_or(0) + 5);

    for (when, key) in [
        ("while the holder sits in its seat", "severs-early"),
        ("once the holder's seat ended", "severs"),
    ] {
        for (person, of) in [
            (COLLEAGUE, &order),
            (COLLEAGUE, &at_another_version),
            (WRITER, &order),
        ] {
            let key = format!("{key}-{}-{}", &person[..3], of["version"]);
            let answer = desk.ask(person, SEVER, input_on(of, &key)).await;
            assert!(
                no_such_order(&answer, &order["id"]),
                "{person}, {when}: {answer}"
            );
            assert_eq!(
                apart_from_the_order_named(&answer, &order["id"]),
                apart_from_the_order_named(
                    &desk
                        .ask(
                            person,
                            SEVER,
                            input_on(&json!({ "id": absent, "version": 1 }), &key)
                        )
                        .await,
                    &absent
                ),
                "{person}, {when}: a person who is neither the offerer nor an operator is \
                 answered as for an order that does not exist"
            );
        }
        for person in [VIEWER, OPERATOR, NOBODY] {
            let refused = desk
                .ask(person, SEVER, input_on(&order, &format!("{key}-no-manage")))
                .await;
            assert!(
                refuses_the_access(&refused, "workgraph.manage"),
                "{person}, {when}: {refused}"
            );
        }
        assert_eq!(
            desk.order_read_by(MANAGER, &order["id"]).await,
            order,
            "{when}: nothing was written"
        );
        desk.placed_again("clerk").await;
    }
    desk.host.shutdown().await;
}

/// How the holder's seat ends in a sever row.
#[derive(Clone, Copy)]
enum SeatEnds {
    /// The member is respawned: a successor holds another seat.
    PlacedAgain,
    /// The member is retired: the roster holds no such member.
    Retired,
}

/// The sever by `person` of an order `offerer` offered the clerk and the
/// clerk accepted: refused, with Core's `order_state_mismatch` and nothing
/// written, while the clerk sits in the seat the order pinned; committed
/// once that seat ended as `ends` says, after which the order is ended.
async fn severs_once_the_holders_seat_ended(
    desk: &Desk,
    offerer: &str,
    person: &str,
    ends: SeatEnds,
) {
    let order = desk
        .order_accepted_by_member(offerer, "clerk", &format!("offer-for-{}", &person[..3]))
        .await;
    let early = desk
        .ask(person, SEVER, input_on(&order, "severs-early"))
        .await;
    assert!(
        refuses_the_order(&early, "order_state_mismatch"),
        "{person} severs nothing a holder in its seat holds: {early}"
    );
    assert_eq!(
        desk.order_read_by(offerer, &order["id"]).await,
        order,
        "the refused sever wrote nothing"
    );

    match ends {
        SeatEnds::PlacedAgain => desk.placed_again("clerk").await,
        SeatEnds::Retired => desk.retired("clerk").await,
    }
    let severed = desk.ask(person, SEVER, input_on(&order, "severs")).await;
    assert_eq!(
        result(&severed)["outcome"],
        "committed",
        "{person} severs the order once its holder's seat ended: {severed}"
    );
    let state = desk.order_read_by(offerer, &order["id"]).await["state"].clone();
    match ends {
        SeatEnds::PlacedAgain => assert_eq!(state, "severed"),
        // Whether a retirement's end is a sever or a lapse is Core's to
        // say (it may have released the item's claim first).
        SeatEnds::Retired => assert!(state == "severed" || state == "lapsed", "{state}"),
    }
}

/// The order's offerer, with `workgraph.manage` and no `runtime.admin`,
/// severs its accepted order where the holder's seat ended, and is refused
/// while the holder sits in its seat.
#[tokio::test]
async fn the_offerer_severs_its_accepted_order_once_the_holders_seat_ended() {
    let desk = desk().await;
    desk.seat("clerk").await;
    severs_once_the_holders_seat_ended(&desk, MANAGER, MANAGER, SeatEnds::PlacedAgain).await;
    desk.host.shutdown().await;
}

/// A console caller with `runtime.admin` (and the `workgraph.manage` the
/// door needs) is an operator of the host: it severs another person's
/// accepted order as the offerer does, by a rule where the holder was
/// placed again and as an administrator where the holder was retired. The
/// mark counts for the read of one order and for its sever: every other
/// input of the operator on an order it is no party of is refused and
/// writes nothing.
#[tokio::test]
async fn a_caller_with_runtime_admin_severs_as_the_offerer_does() {
    let desk = desk().await;
    desk.seat("clerk").await;
    let anothers = desk
        .order_accepted_by_member(MANAGER, "clerk", "manager-offers")
        .await;
    let mut inputs = acceptor_inputs(&anothers, "steward");
    inputs.push((WITHDRAW, withdrawal_of(&anothers, "steward-withdraws")));
    for (method, params) in inputs {
        let answer = desk.ask(STEWARD, method, params).await;
        assert_eq!(
            error(&answer)["code"],
            crate::rpc::work_order_methods::WORK_ORDER_REFUSED_CODE,
            "{method} by an operator who is no party of the order: {answer}"
        );
    }
    assert_eq!(desk.order_read_by(MANAGER, &anothers["id"]).await, anothers);

    severs_once_the_holders_seat_ended(&desk, MANAGER, STEWARD, SeatEnds::PlacedAgain).await;
    severs_once_the_holders_seat_ended(&desk, MANAGER, ROOT, SeatEnds::Retired).await;
    desk.host.shutdown().await;
}

/// An operator of the host reads one order by its id, party or not, and
/// ends it where its holder's seat ended. The order is between two members:
/// no person is a party of it. A caller with `runtime.admin` (by a rule, or
/// as an administrator) reads it by its id as its offerer reads it, on a
/// read-only console too, while its lists stay its own; a person with
/// `workgraph.view` and `workgraph.manage` and no `runtime.admin` reads and
/// severs what an id no order has reads. The operator's sever at the
/// version it read is refused while the holder sits in its seat, with
/// nothing written; at another version it is stale; and it commits once the
/// holder was placed again or retired.
#[tokio::test]
async fn an_operator_reads_one_order_by_its_id_and_ends_it_where_the_holders_seat_ended() {
    let desk = desk().await;
    desk.seat("liaison").await;
    desk.seat("clerk").await;
    let absent = absent_order();

    for (operator, ends) in [(STEWARD, SeatEnds::PlacedAgain), (ROOT, SeatEnds::Retired)] {
        let tag = &operator[..3];
        let order = desk
            .order_between_members("liaison", "clerk", &format!("liaison-offers-{tag}"))
            .await;
        let id = &order["id"];

        // The operator reads it by its id, and lists none of it. What it
        // reads is the order as its offerer reads it, but for the offerer's
        // own key and request digest: an operator that is no party is shown
        // no party's key.
        let seen = desk.order_read_by(operator, id).await;
        assert_eq!(
            without_input_identities(&seen),
            without_input_identities(&order),
            "{operator} reads the order as its offerer reads it"
        );
        assert_eq!(
            seen,
            without_input_identities(&seen),
            "{operator} is shown no key of a party's input"
        );
        assert_ne!(
            order,
            without_input_identities(&order),
            "the offerer is shown the key of its own input"
        );
        let on_the_read_only_console = ask(
            &desk.read_only_console,
            operator,
            GET,
            json!({ "order_id": id }),
        )
        .await;
        assert_eq!(result(&on_the_read_only_console), &seen);
        for (method, params) in [
            (LIST, json!({})),
            (PENDING, json!({})),
            (PENDING, json!({ "role": "acceptor" })),
        ] {
            let listed = orders(&desk.ask(operator, method, params.clone()).await);
            assert!(
                listed.is_empty(),
                "{operator}, {method} {params}: an operator's lists are its own: {listed:?}"
            );
        }
        let unknown = desk.ask(operator, GET, json!({ "order_id": absent })).await;
        assert!(no_such_order(&unknown, &absent), "{unknown}");

        // A person who is no operator and no party: no such order, to read
        // and to sever.
        for (method, of_the_order, of_no_order) in [
            (
                GET,
                json!({ "order_id": id }),
                json!({ "order_id": absent }),
            ),
            (
                SEVER,
                input_on(&order, &format!("manager-severs-{tag}")),
                input_on(
                    &json!({ "id": absent, "version": 1 }),
                    &format!("manager-severs-{tag}"),
                ),
            ),
        ] {
            let answer = desk.ask(MANAGER, method, of_the_order).await;
            assert!(no_such_order(&answer, id), "{method}: {answer}");
            assert_eq!(
                apart_from_the_order_named(&answer, id),
                apart_from_the_order_named(&desk.ask(MANAGER, method, of_no_order).await, &absent),
                "{method}: a person who is no operator and no party is answered as for an \
                 order that does not exist"
            );
        }

        // The operator's sever at the version it read.
        let early = desk
            .ask(operator, SEVER, input_on(&order, "operator-severs-early"))
            .await;
        assert!(
            refuses_the_order(&early, "order_state_mismatch"),
            "{operator} severs nothing a holder in its seat holds: {early}"
        );
        assert_eq!(
            desk.order_read_by(operator, id).await,
            seen,
            "the refused sever wrote nothing"
        );
        match ends {
            SeatEnds::PlacedAgain => desk.placed_again("clerk").await,
            SeatEnds::Retired => desk.retired("clerk").await,
        }
        let mut at_another_version = order.clone();
        at_another_version["version"] = json!(order["version"].as_u64().unwrap_or(0) + 5);
        let stale = desk
            .ask(
                operator,
                SEVER,
                input_on(&at_another_version, "operator-severs-stale"),
            )
            .await;
        assert!(
            refuses_the_order(&stale, "stale_order_version"),
            "{operator} severs at the version it read: {stale}"
        );
        let severed = desk
            .ask(operator, SEVER, input_on(&order, "operator-severs"))
            .await;
        assert_eq!(
            result(&severed)["outcome"],
            "committed",
            "{operator} ends the order once its holder's seat ended: {severed}"
        );
        let state = desk.order_read_by(operator, id).await["state"].clone();
        match ends {
            SeatEnds::PlacedAgain => assert_eq!(state, "severed"),
            SeatEnds::Retired => assert!(state == "severed" || state == "lapsed", "{state}"),
        }
    }
    desk.host.shutdown().await;
}

/// An offer whose acceptor is the counterpart of an exchange is invalid
/// params on the console, as on the host's door: no order crosses mobs
/// through an order door. Nothing is written, and the same item and key are
/// offered to a member afterwards.
#[tokio::test]
async fn a_console_offer_to_the_counterpart_of_an_exchange_is_invalid_params() {
    let desk = desk().await;
    desk.seat("clerk").await;
    let item = desk.item_held_by(MANAGER, "an item for another mob").await;
    let mut across = offer_to("clerk", &item, "across-mobs");
    across["acceptor"] = json!({
        "kind": "counterpart",
        "exchange": "desk-to-elsewhere",
        "party_ref": "elsewhere/desk",
    });
    for person in [MANAGER, STEWARD, ROOT] {
        let refused = desk.ask(person, OFFER, across.clone()).await;
        assert_eq!(error(&refused)["code"], -32602, "{person}: {refused}");
        assert_eq!(
            error(&refused).get("data").filter(|data| !data.is_null()),
            None,
            "{person}: {refused}"
        );
    }
    assert!(
        desk.offered_by(MANAGER).await.is_empty(),
        "nothing is written"
    );
    let local = desk
        .ask(MANAGER, OFFER, offer_to("clerk", &item, "across-mobs"))
        .await;
    assert_eq!(result(&local)["outcome"], "committed", "{local}");
    desk.host.shutdown().await;
}

/// An id no mob of the host has.
const ABSENT_MOB: &str = "console-order-rows-absent-mob";

/// Whether `answer` is the request door's refusal of the mob id
/// `requested`: the one answer for an id the door does not serve to its
/// caller, naming the id the request named and no other mob.
fn refuses_the_mob(answer: &Value, requested: &str) -> bool {
    let error = &answer["error"];
    error["code"] == json!(-32602)
        && error["data"]["kind"] == json!("foreign_mob_target")
        && error["data"]["requested_mob_id"] == json!(requested)
}

/// The order doors serve the mob a request names. An administrator offers
/// a member of a second mob of the host an item of that mob's graph, by
/// requests that name that mob: the order lands in that mob's realm, with
/// that mob's member as its acceptor. Then each of the nine doors is asked
/// about it: a request that names the second mob is answered from that
/// mob's orders, and the same request that names no mob, or the launch mob
/// by its id, is answered as a graph without the order answers, the two
/// alike. A person who may not address the second mob is refused each of
/// the nine there as for an id no mob has, and writes nothing. The read of
/// the host's exchange is not served per mob: it is refused for the second
/// mob whoever asks.
#[tokio::test]
async fn the_order_doors_serve_the_mob_a_request_names() {
    let desk = desk().await;
    let second = second_mob(&desk.host, definition("console-orders-second")).await;
    seated(&desk.host, &second, "teller", BTreeMap::new()).await;
    let in_the_second = |params: Value| naming(params, Some(&second));
    let in_the_launch_by_id = |params: Value| naming(params, Some(&desk.mob_id));

    // Two items of the second mob's graph that the administrator holds.
    let item = desk
        .item_held_in(ROOT, Some(&second), "an item of the second mob")
        .await;
    let spare = desk
        .item_held_in(ROOT, Some(&second), "another item of the second mob")
        .await;

    let offered = desk
        .ask(
            ROOT,
            OFFER,
            in_the_second(offer_to("teller", &item, "root-offers")),
        )
        .await;
    assert_eq!(result(&offered)["outcome"], "committed", "{offered}");
    let order_id = result(&offered)["receipt"]["order_id"].clone();
    let read = desk
        .ask(ROOT, GET, in_the_second(json!({ "order_id": order_id })))
        .await;
    let order = result(&read).clone();
    assert_eq!(
        order["realm_id"],
        meerkat_core::mob_realm_id(second.as_str())
            .expect("the second mob's realm")
            .as_str(),
        "the order is in the second mob's realm: {order}"
    );
    assert_eq!(
        order["acceptor"]["key"],
        json!(member_key(&second, "teller")),
        "its acceptor is the second mob's member: {order}"
    );

    // Each door, about the order of the second mob. An input is asked at
    // another version than the order's, so it changes nothing: what tells
    // the mobs apart is whether the graph that was asked holds the order.
    // The offer, which writes where it is served, is asked last.
    let mut at_another_version = order.clone();
    at_another_version["version"] = json!(order["version"].as_u64().unwrap_or(0) + 5);
    let mut doors = vec![
        (GET, json!({ "order_id": order["id"] })),
        (LIST, json!({})),
        (PENDING, json!({})),
        (
            WITHDRAW,
            withdrawal_of(&at_another_version, "told-apart-withdraw"),
        ),
        (SEVER, input_on(&at_another_version, "told-apart-sever")),
    ];
    doors.extend(acceptor_inputs(&at_another_version, "told-apart"));
    doors.push((OFFER, offer_to("teller", &spare, "root-offers-again")));
    let mut asked: Vec<&str> = doors.iter().map(|(method, _)| *method).collect();
    asked.sort_unstable();
    let mut every_door: Vec<&str> = ORDER_READS.into_iter().chain(ORDER_WRITES).collect();
    every_door.sort_unstable();
    assert_eq!(asked, every_door, "the row asks every order door");

    let mut wrong = Vec::new();
    for (method, params) in &doors {
        // A person who may not address the second mob.
        let for_the_second = desk
            .ask(MANAGER, method, in_the_second(params.clone()))
            .await;
        let for_no_mob_of_the_host = desk
            .ask(
                MANAGER,
                method,
                naming(params.clone(), Some(&MobId::from(ABSENT_MOB))),
            )
            .await;
        if !refuses_the_mob(&for_the_second, second.as_str())
            || for_the_second.to_string().replace(second.as_str(), "<mob>")
                != for_no_mob_of_the_host
                    .to_string()
                    .replace(ABSENT_MOB, "<mob>")
        {
            wrong.push(format!(
                "{method}: a person who may not address the second mob is not refused as for an \
                 id no mob has: {for_the_second}\n  an id no mob has: {for_no_mob_of_the_host}"
            ));
        }

        // An administrator, for the launch mob and for the second mob.
        let unnamed = desk.ask(ROOT, method, params.clone()).await;
        let by_id = desk
            .ask(ROOT, method, in_the_launch_by_id(params.clone()))
            .await;
        if unnamed != by_id {
            wrong.push(format!(
                "{method}: the launch mob's id is answered unlike no mob: {by_id}\n  no mob: \
                 {unnamed}"
            ));
        }
        let named = desk.ask(ROOT, method, in_the_second(params.clone())).await;
        let (of_the_launch, of_the_second) = match *method {
            GET => (
                no_such_order(&unnamed, &order["id"]),
                named["result"] == order,
            ),
            LIST | PENDING => (
                unnamed["result"]["orders"] == json!([]),
                named["result"]["orders"] == json!([order]),
            ),
            OFFER => (
                !unnamed["error"].is_null(),
                named["result"]["outcome"] == json!("committed"),
            ),
            _ => (
                no_such_order(&unnamed, &order["id"]),
                named["error"]["code"]
                    == json!(crate::rpc::work_order_methods::WORK_ORDER_REFUSED_CODE)
                    && named["error"]["data"]["kind"] != json!("order_not_found"),
            ),
        };
        if !of_the_launch {
            wrong.push(format!(
                "{method} that names no mob is not answered from the launch mob's graph, which \
                 has no such order: {unnamed}"
            ));
        }
        if !of_the_second {
            wrong.push(format!(
                "{method} that names the second mob is not answered from that mob's orders: \
                 {named}"
            ));
        }
    }
    let after = desk
        .ask(ROOT, GET, in_the_second(json!({ "order_id": order["id"] })))
        .await;
    if after["result"] != order {
        wrong.push(format!("the order was changed: {after}"));
    }

    // The read of the host's exchange is the launch mob's door alone.
    for person in [ROOT, OPERATOR] {
        let read = desk
            .ask(person, EXCHANGES_GET, in_the_second(json!({})))
            .await;
        if !refuses_the_mob(&read, second.as_str()) {
            wrong.push(format!(
                "{person}: the exchange's read is served for the second mob: {read}"
            ));
        }
    }
    shut_down(&desk.host, &[&second]).await;
    assert!(
        wrong.is_empty(),
        "an order door does not serve the mob its request names:\n{}",
        wrong.join("\n")
    );
}

/// A person who is no administrator and whom a rule lets address a second
/// mob of the host is served the nine order doors there as itself. With
/// `workgraph.view` and `workgraph.manage` by rules that name no mob, and
/// one rule that gives it the second mob's address,
/// it offers a member of that mob an item it holds there (the order lands
/// in that mob's realm, with the person as its offerer), reads and lists
/// its own orders, accepts, closes and declines orders offered to it there,
/// and withdraws its own; an order of that mob it is no party of answers it
/// as an id no order has, and its sever of its own withdrawn order is
/// Core's refusal about the order's state, not about the order. None of it
/// is in the launch mob's graph: the same requests that name no mob find
/// nothing. A person with the same grants and no rule that selects the
/// second mob stays refused it as for an id no mob has.
#[tokio::test]
async fn a_person_a_rule_lets_address_a_second_mob_is_served_its_order_doors_there_as_itself() {
    let desk = desk().await;
    let second = second_mob(&desk.host, definition("console-orders-roamed")).await;
    seated(&desk.host, &second, "teller", BTreeMap::new()).await;
    let there = |params: Value| naming(params, Some(&second));
    let realm = meerkat_core::mob_realm_id(second.as_str()).expect("the second mob's realm");

    // The administrator's order in the second mob: the roamer is no party.
    let of_the_root = desk
        .item_held_in(ROOT, Some(&second), "an item the administrator hands on")
        .await;
    let anothers = desk
        .ask(
            ROOT,
            OFFER,
            there(offer_to("teller", &of_the_root, "root-offers")),
        )
        .await;
    assert_eq!(result(&anothers)["outcome"], "committed", "{anothers}");
    let anothers_id = result(&anothers)["receipt"]["order_id"].clone();

    // The roamer offers the teller an item it holds there.
    let held = desk
        .item_held_in(ROAMER, Some(&second), "an item the roamer hands on")
        .await;
    let offered = desk
        .ask(
            ROAMER,
            OFFER,
            there(offer_to("teller", &held, "roamer-offers")),
        )
        .await;
    assert_eq!(result(&offered)["outcome"], "committed", "{offered}");
    let own_id = result(&offered)["receipt"]["order_id"].clone();
    let own = desk
        .ask(ROAMER, GET, there(json!({ "order_id": own_id })))
        .await;
    let own = result(&own).clone();
    assert_eq!(own["realm_id"], realm.as_str(), "{own}");
    assert_eq!(own["offerer"]["key"], principal_of(ROAMER), "{own}");
    assert_eq!(
        own["acceptor"]["key"],
        json!(member_key(&second, "teller")),
        "{own}"
    );
    for method in [LIST, PENDING] {
        let listed = desk.ask(ROAMER, method, there(json!({}))).await;
        assert_eq!(
            orders(&listed),
            vec![own.clone()],
            "{method}: the roamer's own orders of the second mob, and no other"
        );
    }

    // An order of that mob it is no party of.
    let absent = absent_order();
    for (method, of_the_order, of_no_order) in [
        (
            GET,
            json!({ "order_id": anothers_id }),
            json!({ "order_id": absent }),
        ),
        (
            WITHDRAW,
            input_on(
                &json!({ "id": anothers_id, "version": 1 }),
                "roamer-withdraws-anothers",
            ),
            input_on(
                &json!({ "id": absent, "version": 1 }),
                "roamer-withdraws-anothers",
            ),
        ),
    ] {
        let answer = desk.ask(ROAMER, method, there(of_the_order)).await;
        assert!(no_such_order(&answer, &anothers_id), "{method}: {answer}");
        assert_eq!(
            apart_from_the_order_named(&answer, &anothers_id),
            apart_from_the_order_named(
                &desk.ask(ROAMER, method, there(of_no_order)).await,
                &absent
            ),
            "{method}: an order of the second mob the roamer is no party of answers it as an \
             id no order has"
        );
    }

    // Orders offered to the roamer there: the administrator offers it two
    // items of that mob's graph, and it accepts and closes one and declines
    // the other.
    for key in ["root-offers-the-roamer-1", "root-offers-the-roamer-2"] {
        let item = desk
            .item_held_in(ROOT, Some(&second), &format!("an item for {key}"))
            .await;
        let mut params = offer_to("teller", &item, key);
        params["acceptor"] = json!({ "kind": "local", "key": principal_of(ROAMER) });
        let offered = desk.ask(ROOT, OFFER, there(params)).await;
        assert_eq!(result(&offered)["outcome"], "committed", "{offered}");
    }
    let pending = desk
        .ask(ROAMER, PENDING, there(json!({ "role": "acceptor" })))
        .await;
    let pending = orders(&pending);
    assert_eq!(pending.len(), 2, "{pending:?}");
    let accepted = desk
        .ask(
            ROAMER,
            ACCEPT,
            there(input_on(&pending[0], "roamer-accepts")),
        )
        .await;
    assert_eq!(result(&accepted)["outcome"], "committed", "{accepted}");
    let held_order = desk
        .ask(ROAMER, GET, there(json!({ "order_id": pending[0]["id"] })))
        .await;
    let held_order = result(&held_order).clone();
    assert_eq!(held_order["state"], "accepted", "{held_order}");
    let closed = desk
        .ask(ROAMER, CLOSE, there(close_of(&held_order, "roamer-closes")))
        .await;
    assert_eq!(result(&closed)["outcome"], "committed", "{closed}");
    let declined = desk
        .ask(
            ROAMER,
            DECLINE,
            there(decline_of(&pending[1], "roamer-declines")),
        )
        .await;
    assert_eq!(result(&declined)["outcome"], "committed", "{declined}");

    // Its own offer: a withdrawal commits, and a sever of the withdrawn
    // order finds the order and refuses its state.
    let withdrawn = desk
        .ask(
            ROAMER,
            WITHDRAW,
            there(withdrawal_of(&own, "roamer-withdraws")),
        )
        .await;
    assert_eq!(result(&withdrawn)["outcome"], "committed", "{withdrawn}");
    let after = desk
        .ask(ROAMER, GET, there(json!({ "order_id": own["id"] })))
        .await;
    let after = result(&after).clone();
    assert_eq!(after["state"], "withdrawn", "{after}");
    let severed = desk
        .ask(ROAMER, SEVER, there(input_on(&after, "roamer-severs")))
        .await;
    assert_eq!(
        error(&severed)["code"],
        crate::rpc::work_order_methods::WORK_ORDER_REFUSED_CODE,
        "{severed}"
    );
    assert_ne!(
        error(&severed)["data"]["kind"],
        "order_not_found",
        "the sever is answered about the order's state: {severed}"
    );

    // None of it is in the launch mob's graph.
    let in_the_launch = desk.ask(ROAMER, LIST, json!({})).await;
    assert_eq!(
        orders(&in_the_launch),
        Vec::<Value>::new(),
        "the roamer's orders of the second mob are not the launch mob's"
    );
    let read = desk
        .ask(ROAMER, GET, json!({ "order_id": own["id"] }))
        .await;
    assert!(no_such_order(&read, &own["id"]), "{read}");

    // The same grants and no rule that selects the second mob: refused it.
    for (method, params) in [
        (LIST, json!({})),
        (OFFER, offer_to("teller", &held, "manager-offers-there")),
    ] {
        let refused = desk.ask(MANAGER, method, there(params)).await;
        assert!(
            refuses_the_mob(&refused, second.as_str()),
            "{method}: {refused}"
        );
    }
    shut_down(&desk.host, &[&second]).await;
}

/// The names `meta/capabilities` lists `person` on `console` under `list`
/// (`methods`, or `feature_capabilities`).
async fn named(console: &axum::Router, person: &str, list: &str) -> Vec<String> {
    let capabilities = ask(console, person, "meta/capabilities", json!({})).await;
    result(&capabilities)[list]
        .as_array()
        .unwrap_or_else(|| panic!("the capabilities list {list}: {capabilities}"))
        .iter()
        .filter_map(|name| name.as_str().map(str::to_string))
        .collect()
}

/// `meta/capabilities` on the console lists the work order doors its
/// caller may call, each once: the order reads to a person with
/// `workgraph.view`, the order writes to a person with `workgraph.manage`,
/// the exchange's read to a person with `runtime.admin`. A read-only
/// console lists no order write. The exchange's apply is listed to nobody:
/// it is no method of the console.
///
/// It names the work orders feature to a caller that may read its orders,
/// and the launch declaration feature to a caller that may read the
/// exchange, while the launch's declaration stands as the applied one: not
/// on a host whose launch carried none, and no more once another revision
/// was applied at run time.
#[tokio::test]
async fn the_console_lists_the_work_order_doors_its_caller_may_call() {
    let desk = desk().await;
    let doors: Vec<&str> = ORDER_READS
        .into_iter()
        .chain(ORDER_WRITES)
        .chain([EXCHANGES_GET, EXCHANGES_APPLY])
        .collect();
    let work_orders = crate::rpc::work_order_methods::WORK_ORDERS_FEATURE;
    let launch_declaration =
        crate::rpc::work_order_exchange_methods::WORK_ORDER_LAUNCH_DECLARATION_FEATURE;
    // Each person with whether it holds workgraph.view, workgraph.manage
    // and runtime.admin.
    let people = [
        (NOBODY, false, false, false),
        (VIEWER, true, false, false),
        (WRITER, false, true, false),
        (MANAGER, true, true, false),
        (OPERATOR, false, false, true),
        (STEWARD, true, true, true),
        (ROOT, true, true, true),
    ];
    let consoles = [
        (&desk.console, "the console", true),
        (&desk.read_only_console, "the read-only console", false),
    ];
    let mut wrong = Vec::new();
    for (person, reads, writes, exchange) in people {
        for (console, named_console, takes_changes) in consoles {
            let listed = named(console, person, "methods").await;
            for door in &doors {
                let expected = if ORDER_READS.contains(door) {
                    reads
                } else if ORDER_WRITES.contains(door) {
                    writes && takes_changes
                } else {
                    *door == EXCHANGES_GET && exchange
                };
                let times = listed.iter().filter(|method| method == door).count();
                if times != usize::from(expected) {
                    wrong.push(format!(
                        "{named_console} lists {person} {door} {times} times, expected {}",
                        usize::from(expected)
                    ));
                }
            }
        }
    }

    // The two features, on three hosts: a launch that carried no
    // declaration, a launch whose declaration stands, and that launch after
    // another revision was applied at run time.
    let declared = desk_of_a_launch_declaring(Some("clerk")).await;
    for (step, (when, host, stands)) in [
        ("a launch that carried no declaration", &desk, false),
        ("a launch whose declaration stands", &declared, true),
        (
            "a launch whose declaration another apply replaced",
            &declared,
            false,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        if step == 2 {
            let later = declaration(2, declared.mob_id.as_str(), "clerk");
            let applied = stdio(
                &declared.host,
                EXCHANGES_APPLY,
                json!({ "declaration": later }),
            )
            .await;
            assert_eq!(result(&applied)["outcome"], "applied", "{applied}");
        }
        for (person, reads, _, exchange) in people {
            for (console, named_console) in [
                (&host.console, "the console"),
                (&host.read_only_console, "the read-only console"),
            ] {
                let features = named(console, person, "feature_capabilities").await;
                for (feature, expected) in [
                    (work_orders, reads),
                    (launch_declaration, exchange && stands),
                ] {
                    let times = features.iter().filter(|name| *name == feature).count();
                    if times != usize::from(expected) {
                        wrong.push(format!(
                            "{when}: {named_console} names {person} {feature} {times} times, \
                             expected {}",
                            usize::from(expected)
                        ));
                    }
                }
            }
        }
    }
    declared.host.shutdown().await;
    desk.host.shutdown().await;
    assert!(
        wrong.is_empty(),
        "the capabilities list other work order doors or features than the caller is served:\n{}",
        wrong.join("\n")
    );
}

// The rows of a caller who follows the work orders between two mobs.
//
// A caller that may view both mobs of a pair follows the orders between
// them: at the door of the pair's offering mob, the list that names the
// pair and the read of one order with the pair read the orders that mob
// sent under it, reduced to what the other side is told. A caller that
// may not is answered, by every request, exactly as for a pair that does
// not exist.

/// The pair of the rows of a follower.
const FOLLOWED: &str = "desk-to-vault";
/// A pair id no row of the host has.
const NO_SUCH_PAIR: &str = "no-such-pair";
/// What the offering member writes into its offer across.
const WORK_TITLE: &str = "count the vault";
const WORK_DESCRIPTION: &str = "the night shift left the door open";
const WORK_NOTE: &str = "before the audit";

/// [`desk`], of a host that enforces `rules`.
async fn desk_under(rules: AccessControlConfig) -> Desk {
    desk_with(Some(rules)).await
}

/// [`desk`], of a host that enforces `rules`; for no rules, of a host that
/// was given no access controller. A console of such a host still hands
/// the work order doors an access view of every caller: the view of a
/// default configuration, which is not enabled.
async fn desk_with(rules: Option<AccessControlConfig>) -> Desk {
    let state = tempfile::tempdir().expect("a state directory");
    let definition = definition("console-orders");
    let workgraph = crate::workgraph_wiring::scoped_workgraph_service(
        Arc::new(MemoryWorkGraphStore::new()),
        definition.id.as_str(),
    );
    let mut host = launch_over(&state, definition, Arc::new(ItemWriter), workgraph).await;
    let mob_id = host.mob_handle().mob_id().clone();
    if let Some(rules) = rules {
        host.set_access_controller(AccessController::new(rules).expect("the controller"));
    }
    let console = host.build_reference_app_router(sign_in(false));
    let read_only_console = host.build_reference_app_router(sign_in(true));
    Desk {
        host,
        mob_id,
        console,
        read_only_console,
        _state: state,
    }
}

/// [`access_rules`], not enforced: the host has rules and enforces none.
fn rules_not_enforced() -> AccessControlConfig {
    let mut rules = access_rules();
    rules.enabled = false;
    rules
}

/// A declaration at `revision` of the one pair [`FOLLOWED`]: the member
/// `offering.1` of the mob `offering.0` may offer to the member
/// `accepting.1` of the mob `accepting.0`. `more` is a further line of the
/// pair's row (what it discloses), or nothing.
fn pair_declared(
    revision: u64,
    offering: (&MobId, &str),
    accepting: (&MobId, &str),
    more: &str,
) -> String {
    format!(
        "[work_order_exchange]\nrevision = {revision}\n\n[[work_order_exchange.pair]]\n\
         id = \"{FOLLOWED}\"\nofferer_mob = \"{}\"\nofferer_members = [\"{}\"]\n\
         acceptor_mob = \"{}\"\nacceptor_member = \"{}\"\n{more}\n",
        offering.0, offering.1, accepting.0, accepting.1
    )
}

/// The WorkGraph service of the mob `mob` of `host` as its member `member`
/// acts through it: bound to the member in the seat it holds now, with the
/// host's answers for that mob.
async fn as_member_of(host: &UnifiedRuntime, mob: &MobId, member: &str) -> WorkGraphService {
    let resolved = host
        .resolve_mob(Some(mob))
        .await
        .expect("the mob of the host resolves");
    let facts = host.work_order_host_facts(resolved.mob_handle());
    let key = member_key(mob, member);
    let seat = facts
        .member_seat(&key)
        .await
        .seat()
        .expect("the member's seat");
    resolved
        .workgraph_service()
        .expect("the mob's WorkGraph")
        .bound_to(WorkActor::mob_member(key, seat).expect("the member's actor"))
        .with_order_host_facts(facts)
}

/// A desk, a second mob of its host, and the pair [`FOLLOWED`] between
/// the two, declared and applied by the operator: the launch mob's `liaison`
/// and the second mob's `teller` are seated, and one of them may offer to
/// the other.
struct Followed {
    desk: Desk,
    /// The second mob.
    vault: MobId,
    /// The pair's offering mob and the member of it that may offer.
    offering: (MobId, &'static str),
    /// The pair's accepting mob and the member of it that accepts.
    accepting: (MobId, &'static str),
}

impl Followed {
    /// The pair from the launch mob's liaison to the second mob's teller,
    /// under [`access_rules`]. `more` is a further line of the pair's row.
    async fn from_the_desk(more: &str) -> Self {
        Self::declared(access_rules(), true, more).await
    }

    /// The pair from the second mob's teller to the launch mob's liaison,
    /// under [`access_rules`].
    async fn from_the_vault(more: &str) -> Self {
        Self::declared(access_rules(), false, more).await
    }

    async fn declared(rules: AccessControlConfig, from_the_desk: bool, more: &str) -> Self {
        Self::over(desk_under(rules).await, from_the_desk, more).await
    }

    /// The pair over the desk `desk`, whatever access control its host
    /// has: from the launch mob's liaison to the second mob's teller for
    /// `from_the_desk`, from the teller to the liaison otherwise. `more` is a
    /// further line of the pair's row.
    async fn over(desk: Desk, from_the_desk: bool, more: &str) -> Self {
        let vault = second_mob(&desk.host, definition("console-orders-vault")).await;
        desk.seat("liaison").await;
        seated(&desk.host, &vault, "teller", BTreeMap::new()).await;
        let (offering, accepting) = if from_the_desk {
            ((desk.mob_id.clone(), "liaison"), (vault.clone(), "teller"))
        } else {
            ((vault.clone(), "teller"), (desk.mob_id.clone(), "liaison"))
        };
        let followed = Self {
            desk,
            vault,
            offering,
            accepting,
        };
        followed
            .apply(&pair_declared(
                1,
                (&followed.offering.0, followed.offering.1),
                (&followed.accepting.0, followed.accepting.1),
                more,
            ))
            .await;
        followed
    }

    /// The operator's apply of `declaration`, on the host's own door.
    async fn apply(&self, declaration: &str) {
        let applied = stdio(
            &self.desk.host,
            EXCHANGES_APPLY,
            json!({ "declaration": declaration }),
        )
        .await;
        assert_eq!(result(&applied)["outcome"], "applied", "{applied}");
    }

    /// The door of the pair's offering mob, as a request names it: no mob
    /// for the launch mob.
    fn offering_door(&self) -> Option<&MobId> {
        (self.offering.0 != self.desk.mob_id).then_some(&self.offering.0)
    }

    /// The door of the pair's accepting mob, as a request names it.
    fn accepting_door(&self) -> Option<&MobId> {
        (self.accepting.0 != self.desk.mob_id).then_some(&self.accepting.0)
    }

    /// The key of the pair's offering member in its own mob.
    fn offerer_key(&self) -> WorkOwnerKey {
        member_key(&self.offering.0, self.offering.1)
    }

    /// The offering member offers [`WORK_TITLE`] across under `key`, with
    /// a description and terms of its own: the sending half as that member
    /// reads it, in JSON. The fixture is checked: the member's own read
    /// holds its own key, its description and its note.
    async fn sent(&self, key: &str) -> Value {
        let mut request = OfferWorkOrderRequest::assign(
            WorkOrderDesignation::counterpart(
                meerkat::WorkExchangeId::new(FOLLOWED).expect("the pair's id"),
                meerkat::WorkCounterpartPartyRef::new(self.accepting.1)
                    .expect("the accepting member's name"),
            ),
            meerkat::ProposedWorkItem::new(WORK_TITLE).with_description(WORK_DESCRIPTION),
        );
        request.terms =
            serde_json::from_value(json!({ "holder_lease_seconds": 600, "note": WORK_NOTE }))
                .expect("the offer's terms");
        let service = as_member_of(&self.desk.host, &self.offering.0, self.offering.1).await;
        let offered = service
            .offer_order(request, WorkAdmissionKey::new(key).expect("a key"))
            .await
            .expect("the offer across is admitted");
        let order_id = offered
            .receipt()
            .expect("the offer across commits")
            .order_id
            .clone();
        let order = service
            .get_order(&order_id)
            .await
            .expect("the offering member reads its half");
        let sent = serde_json::to_value(&order).expect("the half in JSON");
        let own = sent.to_string();
        assert!(
            own.contains(self.offerer_key().id.as_str())
                && own.contains(WORK_TITLE)
                && own.contains(WORK_DESCRIPTION)
                && own.contains(WORK_NOTE),
            "the fixture: the offering member's own read holds its key and its own words: {own}"
        );
        sent
    }

    /// The receiving half, once the host's carrier offered it to the
    /// accepting member: passes are run until that member has an order.
    async fn received(&self) -> meerkat::WorkOrderRead {
        for _ in 0..200 {
            self.desk.host.work_order_host().carry().await;
            let (orders, _) = as_member_of(&self.desk.host, &self.accepting.0, self.accepting.1)
                .await
                .orders_page(meerkat::WorkOrderFilter::default())
                .await
                .expect("the accepting member's orders");
            if let Some(received) = orders.into_iter().next() {
                return received;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!(
            "the receiving half is offered to the accepting member: not after 200 passes; the \
             carrier: {:?}",
            self.desk.host.work_order_host().carrier_notes()
        );
    }

    /// The list that names the pair `pair` and nothing else, as `person`
    /// asks it at the door of `mob` (the launch mob for none).
    async fn page_of(&self, person: &str, mob: Option<&MobId>, pair: &str) -> Value {
        self.desk
            .ask(person, LIST, naming(json!({ "exchange": pair }), mob))
            .await
    }

    /// The read of the order `id` with the pair `pair`, as `person` asks
    /// it at the door of `mob` (the launch mob for none).
    async fn read_of(&self, person: &str, mob: Option<&MobId>, id: &Value, pair: &str) -> Value {
        self.desk
            .ask(
                person,
                GET,
                naming(json!({ "order_id": id, "exchange": pair }), mob),
            )
            .await
    }

    /// The sending half `id` as the offering member reads it through its
    /// own service, in the seat it holds now.
    async fn own_half(&self, id: &Value) -> meerkat::WorkOrderRead {
        let order_id: meerkat::WorkOrderId =
            serde_json::from_value(id.clone()).expect("the order's id");
        as_member_of(&self.desk.host, &self.offering.0, self.offering.1)
            .await
            .get_order(&order_id)
            .await
            .expect("the offering member reads its half")
    }

    async fn shut_down(self) {
        shut_down(&self.desk.host, &[&self.vault]).await;
    }
}

/// What a list that selects nothing answers.
fn no_orders() -> Value {
    json!({"orders": [], "next_cursor": null})
}

/// What is wrong with `shown` as a follower's read of the sending half
/// `sent`, whose offering member's own key is `offerer`, under a pair that
/// discloses the title, the description and the terms as `discloses` says
/// (in that order). A follower reads the order's id and state; of the
/// offerer's words what the pair discloses and nothing else; no party of
/// the offering mob by its own key; and the key and digest of no input.
fn not_as_the_other_side_is_told(
    shown: &Value,
    sent: &Value,
    offerer: &WorkOwnerKey,
    discloses: (bool, bool, bool),
) -> Vec<String> {
    let mut wrong = Vec::new();
    let text = shown.to_string();
    if shown["id"] != sent["id"] {
        wrong.push("it is another order".to_string());
    }
    if shown["state"] != json!("offered") {
        wrong.push("it does not read offered".to_string());
    }
    for (words, what, disclosed) in [
        (WORK_TITLE, "title", discloses.0),
        (WORK_DESCRIPTION, "description", discloses.1),
        (WORK_NOTE, "note of the terms", discloses.2),
    ] {
        if text.contains(words) != disclosed {
            wrong.push(format!(
                "the offerer's {what} is {}",
                if disclosed {
                    "disclosed by the pair and not shown"
                } else {
                    "shown and not disclosed by the pair"
                }
            ));
        }
    }
    if text.contains(offerer.id.as_str()) {
        wrong.push("the offering member is read by its own key".to_string());
    }
    let identities = shown["decisions"].as_array().is_some_and(|decisions| {
        decisions
            .iter()
            .any(|decision| decision.get("identity").is_some_and(|it| !it.is_null()))
    });
    if identities {
        wrong.push("an input's key and digest are shown".to_string());
    }
    wrong
}

/// What is wrong with the read of the sending half `sent` by its id as the
/// operator `person` reads it at the launch mob's door, with the pair
/// named: an operator of the host reads one order by its id whole, so the
/// read with the pair is the read without it, and it holds the offering
/// member's own key and the offerer's own words, whatever the pair
/// discloses.
async fn not_whole_by_id(
    followed: &Followed,
    person: &str,
    sent: &Value,
    offerer: &WorkOwnerKey,
) -> Vec<String> {
    let mut wrong = Vec::new();
    let plain = followed
        .desk
        .ask(person, GET, json!({ "order_id": sent["id"] }))
        .await;
    let with_the_pair = followed.read_of(person, None, &sent["id"], FOLLOWED).await;
    if with_the_pair != plain {
        wrong.push(format!(
            "{person}: the read by id with the pair is not the read without it: \
             {with_the_pair}\n  without the pair: {plain}"
        ));
    }
    let text = with_the_pair["result"].to_string();
    if with_the_pair["result"]["id"] != sent["id"]
        || !text.contains(offerer.id.as_str())
        || !text.contains(WORK_DESCRIPTION)
        || !text.contains(WORK_NOTE)
    {
        wrong.push(format!(
            "{person}: the read by id with the pair is not the operator's whole read: \
             {with_the_pair}"
        ));
    }
    wrong
}

/// A caller who may view both mobs of a pair follows the orders between
/// them. A person with `workgraph.view` whom a rule lets address the second
/// mob lists, at the offering mob's door, the list that names the pair: it
/// holds the half the offering member sent, as the other side is told it
/// (the title the pair discloses, neither the description nor the terms it
/// does not, the offering member by no key of its own, no input's key).
/// The read of that order with the pair is the same read. The pair is
/// named by the request: the same person's read without it finds no order,
/// and its plain list is empty. A person with the same grant who may not
/// address the second mob finds nothing with the pair either.
#[tokio::test]
async fn a_viewer_of_both_mobs_reads_the_orders_a_pair_carries() {
    let followed = Followed::from_the_desk("disclose = [\"title\"]").await;
    let sent = followed.sent("liaison-offers-across").await;
    let liaison = followed.offerer_key();

    let page = followed.page_of(ROAMER, None, FOLLOWED).await;
    let listed = orders(&page);
    assert_eq!(
        listed.len(),
        1,
        "a viewer of both mobs lists the half the pair carries: {page}"
    );
    let wrong = not_as_the_other_side_is_told(&listed[0], &sent, &liaison, (true, false, false));
    assert!(
        wrong.is_empty(),
        "the listed half is not what the other side is told: {wrong:?}: {page}"
    );
    let read = followed.read_of(ROAMER, None, &sent["id"], FOLLOWED).await;
    assert_eq!(
        result(&read),
        &listed[0],
        "the read of the order with the pair is the list's read"
    );

    // The request names the pair: without it the person is nobody's party.
    let unnamed = followed
        .desk
        .ask(ROAMER, GET, json!({ "order_id": sent["id"] }))
        .await;
    assert!(no_such_order(&unnamed, &sent["id"]), "{unnamed}");
    let plain = followed.desk.ask(ROAMER, LIST, json!({})).await;
    assert_eq!(result(&plain), &no_orders(), "{plain}");

    // The same grant without the second mob's address.
    for person in [VIEWER, MANAGER] {
        let page = followed.page_of(person, None, FOLLOWED).await;
        assert_eq!(result(&page), &no_orders(), "{person}: {page}");
        let read = followed.read_of(person, None, &sent["id"], FOLLOWED).await;
        assert!(no_such_order(&read, &sent["id"]), "{person}: {read}");
    }
    followed.shut_down().await;
}

/// A viewer of the offering mob alone is answered as for a pair that does
/// not exist. A person with `workgraph.view` who may not address the
/// accepting mob asks the offering mob's door about a pair under which an
/// order was sent, and about a pair no row has: the two lists are one
/// answer, the read of the order that was sent is the read of an id no
/// order has (apart from the id asked), and the read under the pair is the
/// read under a pair no row has.
#[tokio::test]
async fn a_viewer_of_the_offering_mob_alone_is_answered_as_for_a_pair_that_does_not_exist() {
    let followed = Followed::from_the_desk("disclose = [\"title\"]").await;
    let sent = followed.sent("liaison-offers-across").await;
    let absent = absent_order();
    for person in [VIEWER, MANAGER] {
        let of_the_pair = followed.page_of(person, None, FOLLOWED).await;
        let of_no_pair = followed.page_of(person, None, NO_SUCH_PAIR).await;
        assert_eq!(
            of_the_pair, of_no_pair,
            "{person}: the list under the pair is the list under a pair no row has"
        );
        assert_eq!(
            result(&of_the_pair),
            &no_orders(),
            "{person}: {of_the_pair}"
        );

        let of_the_order = followed.read_of(person, None, &sent["id"], FOLLOWED).await;
        let of_no_order = followed.read_of(person, None, &absent, FOLLOWED).await;
        assert_eq!(
            apart_from_the_order_named(&of_the_order, &sent["id"]),
            apart_from_the_order_named(&of_no_order, &absent),
            "{person}: the read of the order that was sent is the read of an id no order has"
        );
        let under_no_pair = followed
            .read_of(person, None, &sent["id"], NO_SUCH_PAIR)
            .await;
        assert_eq!(
            of_the_order, under_no_pair,
            "{person}: the read under the pair is the read under a pair no row has"
        );
    }
    followed.shut_down().await;
}

/// A caller who views neither mob of a pair is stopped before any order
/// door, alike whatever pair it names. A signed-in person without
/// `workgraph.view` (one no rule names, and one who holds
/// `workgraph.manage` alone) asks for the list under a pair under which an
/// order was sent and for the read of that order with the pair: each
/// answer is the console's own access refusal, and it is the same answer,
/// byte for byte, under a pair no row has and for an id no order has. At
/// the second mob's door such a person is answered as at the door of an id
/// no mob has.
#[tokio::test]
async fn a_caller_who_views_neither_mob_is_answered_alike_whatever_pair_it_names() {
    let followed = Followed::from_the_desk("disclose = [\"title\"]").await;
    let sent = followed.sent("liaison-offers-across").await;
    let absent = absent_order();
    let nowhere = MobId::from(ABSENT_MOB);
    for person in [NOBODY, WRITER] {
        let of_the_pair = followed.page_of(person, None, FOLLOWED).await;
        assert!(
            refuses_the_access(&of_the_pair, "workgraph.view"),
            "{person}: the list is refused by the rules: {of_the_pair}"
        );
        assert_eq!(
            of_the_pair,
            followed.page_of(person, None, NO_SUCH_PAIR).await,
            "{person}: the list is refused alike under a pair no row has"
        );

        let of_the_order = followed.read_of(person, None, &sent["id"], FOLLOWED).await;
        assert!(
            refuses_the_access(&of_the_order, "workgraph.view"),
            "{person}: the read is refused by the rules: {of_the_order}"
        );
        assert_eq!(
            of_the_order,
            followed
                .read_of(person, None, &sent["id"], NO_SUCH_PAIR)
                .await,
            "{person}: the read is refused alike under a pair no row has"
        );
        assert_eq!(
            of_the_order,
            followed.read_of(person, None, &absent, FOLLOWED).await,
            "{person}: the read is refused alike for an id no order has"
        );

        let there = followed
            .page_of(person, Some(&followed.vault), FOLLOWED)
            .await;
        let at_no_mob = followed.page_of(person, Some(&nowhere), FOLLOWED).await;
        assert_eq!(
            there.to_string().replace(followed.vault.as_str(), "<mob>"),
            at_no_mob.to_string().replace(ABSENT_MOB, "<mob>"),
            "{person}: the second mob's door answers as the door of an id no mob has"
        );
    }
    followed.shut_down().await;
}

/// A caller who cannot address a pair's offering mob is answered at that
/// mob's door as for an id no mob has, with or without the pair: here the
/// second mob offers to the launch mob. And at the launch mob's door, which
/// only accepts under the pair, such a caller reads nothing of it: the list
/// under the pair is the list under a pair no row has.
#[tokio::test]
async fn a_caller_who_cannot_address_the_offering_mob_is_answered_as_for_a_mob_no_host_has() {
    let followed = Followed::from_the_vault("").await;
    let sent = followed.sent("teller-offers-across").await;
    let nowhere = MobId::from(ABSENT_MOB);
    for person in [VIEWER, MANAGER] {
        for (method, params) in [
            (LIST, json!({ "exchange": FOLLOWED })),
            (GET, json!({ "order_id": sent["id"], "exchange": FOLLOWED })),
        ] {
            let there = followed
                .desk
                .ask(
                    person,
                    method,
                    naming(params.clone(), Some(&followed.vault)),
                )
                .await;
            let at_no_mob = followed
                .desk
                .ask(person, method, naming(params, Some(&nowhere)))
                .await;
            assert!(
                refuses_the_mob(&there, followed.vault.as_str()),
                "{person}, {method}: {there}"
            );
            assert_eq!(
                there.to_string().replace(followed.vault.as_str(), "<mob>"),
                at_no_mob.to_string().replace(ABSENT_MOB, "<mob>"),
                "{person}, {method}: the offering mob is refused as an id no mob has"
            );
        }
        assert_eq!(
            followed.page_of(person, None, FOLLOWED).await,
            followed.page_of(person, None, NO_SUCH_PAIR).await,
            "{person}: the accepting mob's door lists the pair as a pair no row has"
        );
    }
    followed.shut_down().await;
}

/// A pair that is not in force is followed by nobody. A person who may
/// view both mobs is answered, about a pair no row has, about a pair the
/// host declared again with another acceptor (a new generation: the half
/// sent under the earlier one is no order of it) and about a pair the host
/// removed, with the empty list and with the read of an id no order has.
///
/// The half that was sent is still OPEN at each step: the host's carrier
/// is held from the offer on, so no pass of it has ended the half under
/// the pair that was declared again or removed, and the offering member
/// reads its order offered. An order still open under a pair that is not
/// in force any more is not followed while the host has not ended it: who
/// follows stands on the declaration in force, not on what is still open.
#[tokio::test]
async fn a_pair_that_is_not_in_force_is_followed_by_nobody() {
    let followed = Followed::from_the_desk("").await;
    let sent = followed.sent("liaison-offers-across").await;
    let absent = absent_order();
    let vault = followed.vault.clone();
    let desk = followed.desk.mob_id.clone();
    // No pass of the carrier from here on: nothing ends the half.
    followed.desk.host.work_order_host().hold_the_carrier(true);

    let mut wrong = Vec::new();
    for step in [
        "a pair no row has",
        "the pair declared again",
        "the pair removed",
    ] {
        let pair = match step {
            "a pair no row has" => NO_SUCH_PAIR,
            "the pair declared again" => {
                seated(&followed.desk.host, &vault, "auditor", BTreeMap::new()).await;
                followed
                    .apply(&pair_declared(
                        2,
                        (&desk, "liaison"),
                        (&vault, "auditor"),
                        "",
                    ))
                    .await;
                FOLLOWED
            }
            _ => {
                followed
                    .apply("[work_order_exchange]\nrevision = 3\n")
                    .await;
                FOLLOWED
            }
        };
        let own = followed.own_half(&sent["id"]).await;
        if own.state != meerkat::WorkOrderState::Offered {
            wrong.push(format!(
                "{step}: the fixture: the half that was sent is not open any more: {own:?}"
            ));
        }
        let page = followed.page_of(ROAMER, None, pair).await;
        if page["result"] != no_orders() {
            wrong.push(format!("{step}: the list is not empty: {page}"));
        }
        let of_the_order = followed.read_of(ROAMER, None, &sent["id"], pair).await;
        let of_no_order = followed.read_of(ROAMER, None, &absent, pair).await;
        if apart_from_the_order_named(&of_the_order, &sent["id"])
            != apart_from_the_order_named(&of_no_order, &absent)
        {
            wrong.push(format!(
                "{step}: the read of the half that was sent is not the read of an id no order \
                 has: {of_the_order}"
            ));
        }
    }
    followed.desk.host.work_order_host().hold_the_carrier(false);
    followed.shut_down().await;
    assert!(
        wrong.is_empty(),
        "a pair that is not in force is followed:\n{}",
        wrong.join("\n")
    );
}

/// An order is read where it was sent. Under a pair from the second mob to
/// the launch mob, a person who may view both asks both doors once the
/// receiving half stands. The accepting mob's door (the launch mob's) lists
/// nothing under the pair and finds neither half by its id. The offering
/// mob's door lists the sending half once, as the other side is told it,
/// and finds no order under the receiving half's id.
#[tokio::test]
async fn a_received_half_is_read_where_it_was_sent() {
    let followed = Followed::from_the_vault("").await;
    let sent = followed.sent("teller-offers-across").await;
    let received = json!(followed.received().await.id);
    let teller = followed.offerer_key();
    assert_ne!(received, sent["id"], "the two halves are two orders");

    let here = followed.accepting_door();
    let page = followed.page_of(ROAMER, here, FOLLOWED).await;
    assert_eq!(
        result(&page),
        &no_orders(),
        "the accepting mob's door lists nothing under the pair: {page}"
    );
    for id in [&received, &sent["id"]] {
        let read = followed.read_of(ROAMER, here, id, FOLLOWED).await;
        assert!(
            no_such_order(&read, id),
            "the accepting mob's door finds no order: {read}"
        );
    }

    let there = followed.offering_door();
    assert!(there.is_some(), "the fixture: the second mob offers");
    let page = followed.page_of(ROAMER, there, FOLLOWED).await;
    let listed = orders(&page);
    assert_eq!(
        listed.len(),
        1,
        "the offering mob's door lists the half it sent, once: {page}"
    );
    let wrong = not_as_the_other_side_is_told(&listed[0], &sent, &teller, (true, true, true));
    assert!(
        wrong.is_empty(),
        "the listed half is not what the other side is told: {wrong:?}: {page}"
    );
    let read = followed.read_of(ROAMER, there, &received, FOLLOWED).await;
    assert!(
        no_such_order(&read, &received),
        "the offering mob's door finds no order under the receiving half's id: {read}"
    );
    followed.shut_down().await;
}

/// A page that asks for the caller's own part, or selects by a party, is
/// not widened for a follower: with the pair named too, the list that asks
/// for the caller's orders as their offerer or acceptor, the list that
/// selects by the offering member, and the pending list answer a person who
/// may view both mobs, and an administrator, with their own orders, which
/// are none.
#[tokio::test]
async fn a_page_that_asks_for_the_callers_own_part_is_not_widened_for_a_follower() {
    let followed = Followed::from_the_desk("").await;
    let _sent = followed.sent("liaison-offers-across").await;
    let by_the_liaison = json!(WorkOrderDesignation::local(followed.offerer_key()));
    let mut wrong = Vec::new();
    for (method, params) in [
        (LIST, json!({ "exchange": FOLLOWED, "mine": "offerer" })),
        (LIST, json!({ "exchange": FOLLOWED, "mine": "acceptor" })),
        (
            LIST,
            json!({ "exchange": FOLLOWED, "offerer": by_the_liaison }),
        ),
        (PENDING, json!({ "exchange": FOLLOWED })),
        (PENDING, json!({ "exchange": FOLLOWED, "role": "acceptor" })),
    ] {
        for person in [ROAMER, ROOT] {
            let answer = followed.desk.ask(person, method, params.clone()).await;
            if answer["result"] != no_orders() {
                wrong.push(format!("{person}, {method} {params}: {answer}"));
            }
        }
    }
    followed.shut_down().await;
    assert!(
        wrong.is_empty(),
        "a page of the caller's own part lists another party's order:\n{}",
        wrong.join("\n")
    );
}

/// A follower writes nothing. A person who may view both mobs and holds
/// `workgraph.manage` is answered by each of the five inputs on the half it
/// reads as for an id no order has, and the half stays offered.
#[tokio::test]
async fn a_follower_writes_nothing() {
    let followed = Followed::from_the_desk("").await;
    let sent = followed.sent("liaison-offers-across").await;
    let mut inputs = vec![
        (WITHDRAW, withdrawal_of(&sent, "roamer-withdraws")),
        (SEVER, input_on(&sent, "roamer-severs")),
    ];
    inputs.extend(acceptor_inputs(&sent, "roamer"));
    for (method, params) in inputs {
        let answer = followed.desk.ask(ROAMER, method, params).await;
        assert!(
            no_such_order(&answer, &sent["id"]),
            "{method} on a half the person follows: {answer}"
        );
    }
    let after = followed.own_half(&sent["id"]).await;
    assert_eq!(
        after.state,
        meerkat::WorkOrderState::Offered,
        "the half stays offered: {after:?}"
    );
    followed.shut_down().await;
}

/// Under a pair that discloses no title, a follower reads the sending half
/// under the title the accepting member reads its receiving half under: one
/// that names the pair and nothing of the work.
#[tokio::test]
async fn the_withheld_title_of_a_followed_half_is_the_receiving_halfs_title() {
    let followed = Followed::from_the_desk("disclose = []").await;
    let _sent = followed.sent("liaison-offers-across").await;
    let received = followed.received().await;
    let theirs = match &received.subject {
        meerkat::WorkOrderSubject::Proposed(item) => item.title.clone(),
        other => panic!("the receiving half proposes an item: {other:?}"),
    };
    assert!(
        !theirs.contains(WORK_TITLE) && theirs.contains(FOLLOWED),
        "the receiving half's title names the pair and nothing of the work: {theirs}"
    );

    let page = followed.page_of(ROAMER, None, FOLLOWED).await;
    let listed = orders(&page);
    assert_eq!(
        listed.len(),
        1,
        "a viewer of both mobs lists the half the pair carries: {page}"
    );
    let shown = listed[0].to_string();
    assert!(
        shown.contains(&theirs)
            && !shown.contains(WORK_TITLE)
            && !shown.contains(WORK_DESCRIPTION)
            && !shown.contains(WORK_NOTE),
        "the followed half reads under the receiving half's title and shows none of the \
         offerer's words: {shown}"
    );
    followed.shut_down().await;
}

/// An administrator follows a pair: it may view every mob. Its list that
/// names the pair holds the half the pair carries, as the other side is
/// told it. By its id it reads that order as an operator of the host
/// does: the read with the pair is the read without it, whole, with the
/// offering member's own key and the words the pair does not disclose. A
/// person who holds `runtime.admin` by a rule and may not address the
/// second mob is an operator of the host and no viewer of both mobs: its
/// list under the pair is empty, and its read by id is the operator's
/// whole read, with the pair as without it.
#[tokio::test]
async fn an_administrator_follows_a_pair() {
    let followed = Followed::from_the_desk("disclose = [\"title\"]").await;
    let sent = followed.sent("liaison-offers-across").await;
    let liaison = followed.offerer_key();
    let page = followed.page_of(ROOT, None, FOLLOWED).await;
    let listed = orders(&page);
    assert_eq!(
        listed.len(),
        1,
        "an administrator lists the half the pair carries: {page}"
    );
    let wrong = not_as_the_other_side_is_told(&listed[0], &sent, &liaison, (true, false, false));
    assert!(
        wrong.is_empty(),
        "the listed half is not what the other side is told: {wrong:?}: {page}"
    );
    let page = followed.page_of(STEWARD, None, FOLLOWED).await;
    assert_eq!(
        result(&page),
        &no_orders(),
        "an operator who may not address the second mob lists nothing under the pair: {page}"
    );
    for person in [ROOT, STEWARD] {
        let wrong = not_whole_by_id(&followed, person, &sent, &liaison).await;
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
    followed.shut_down().await;
}

/// A console whose host enforces no access control lets every signed-in
/// caller follow: every caller may view every mob there. A person no rule
/// names lists the half the pair carries, as the other side is told it.
/// Every caller is an operator of such a host, so by its id each reads the
/// order whole, with the pair as without it.
#[tokio::test]
async fn a_console_that_enforces_no_access_lets_every_signed_in_caller_follow() {
    let followed = Followed::declared(rules_not_enforced(), true, "disclose = [\"title\"]").await;
    let sent = followed.sent("liaison-offers-across").await;
    let liaison = followed.offerer_key();
    for person in [NOBODY, VIEWER] {
        let page = followed.page_of(person, None, FOLLOWED).await;
        let listed = orders(&page);
        assert_eq!(
            listed.len(),
            1,
            "{person} lists the half the pair carries: {page}"
        );
        let wrong =
            not_as_the_other_side_is_told(&listed[0], &sent, &liaison, (true, false, false));
        assert!(
            wrong.is_empty(),
            "{person}: the listed half is not what the other side is told: {wrong:?}: {page}"
        );
        let wrong = not_whole_by_id(&followed, person, &sent, &liaison).await;
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
    followed.shut_down().await;
}

/// A console of a host that was given no access controller lets every
/// signed-in caller follow, and its read of the exchange holds no
/// `not_carried` for any of them. A console always hands the work order
/// doors an access view of the caller: with no controller, the view of a
/// default configuration, which is not enabled. Under a view that is not
/// enforced every caller may view every mob and is an operator of the
/// host. The launch mob's liaison offers across to a member of the second mob
/// that no apply reached in this load, so the host's carrier leaves the
/// offer not carried, and the host's own door reads that beside the pair.
/// A person reads at the launch mob's door the pair that mob offers under;
/// lists under the pair the half it carries, as the other side is told it,
/// named not yet carried; and by its id reads the order whole, with the
/// pair as without it apart from that it is not yet carried. The same
/// person's read of the exchange on the console holds no `not_carried`:
/// that member is read by a caller that came with no access view, and a
/// console caller always comes with one.
#[tokio::test]
async fn callers_of_a_console_whose_host_has_no_access_controller_follow_and_read_no_not_carried() {
    let followed = Followed::over(desk_with(None).await, true, "disclose = [\"title\"]").await;
    assert!(
        followed.desk.host.access_controller().is_none(),
        "the fixture: the host was given no access controller"
    );
    // The second mob is loaded again: no apply stands for its teller, so
    // the carrier's offer to it is refused and the sending half waits.
    followed
        .desk
        .host
        .work_order_host()
        .exchange()
        .await
        .expect("the exchange")
        .mob_loaded(followed.vault.as_str());
    let sent = followed.sent("liaison-offers-across").await;
    carried(&followed.desk.host).await;
    let liaison = followed.offerer_key();

    // The host's own door reads, beside the pair, the offer that is not
    // carried.
    let own = stdio(&followed.desk.host, EXCHANGES_GET, json!({})).await;
    let waiting: Vec<Value> = result(&own)["pairs"][0]["not_carried"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|left| left["order_id"].clone())
        .collect();
    assert_eq!(
        waiting,
        vec![sent["id"].clone()],
        "the host's own read of the exchange names the offer that is not carried: {own}"
    );

    for person in [NOBODY, VIEWER] {
        let pairs = followed.desk.ask(person, PAIRS, json!({})).await;
        let named: Vec<(Value, Value)> = result(&pairs)["pairs"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|pair| (pair["pair"].clone(), pair["side"].clone()))
            .collect();
        assert_eq!(
            named,
            vec![(json!(FOLLOWED), json!("offerer"))],
            "{person} reads the pair the launch mob offers under: {pairs}"
        );

        let page = followed.page_of(person, None, FOLLOWED).await;
        let listed = orders(&page);
        assert_eq!(
            listed.len(),
            1,
            "{person} lists the half the pair carries: {page}"
        );
        let wrong =
            not_as_the_other_side_is_told(&listed[0], &sent, &liaison, (true, false, false));
        assert!(
            wrong.is_empty(),
            "{person}: the listed half is not what the other side is told: {wrong:?}: {page}"
        );
        assert_eq!(
            result(&page)["not_yet_carried"],
            json!([sent["id"]]),
            "{person} is told that the half is not yet carried: {page}"
        );

        // By its id the order reads whole, with the pair as without it:
        // the read with the pair says, besides, that the order is not yet
        // carried.
        let plain = followed
            .desk
            .ask(person, GET, json!({ "order_id": sent["id"] }))
            .await;
        let text = result(&plain).to_string();
        assert!(
            result(&plain)["id"] == sent["id"]
                && text.contains(liaison.id.as_str())
                && text.contains(WORK_DESCRIPTION)
                && text.contains(WORK_NOTE),
            "{person}: the read by id is not the operator's whole read: {plain}"
        );
        let mut with_the_pair = followed.read_of(person, None, &sent["id"], FOLLOWED).await;
        let told = with_the_pair["result"]
            .as_object_mut()
            .and_then(|read| read.remove("not_yet_carried"));
        assert_eq!(
            told,
            Some(json!(true)),
            "{person}: the read by id with the pair does not say that the order is not yet \
             carried: {with_the_pair}"
        );
        assert_eq!(
            with_the_pair, plain,
            "{person}: apart from that, the read by id with the pair is not the read without it"
        );

        // The exchange's read on the console is served, and holds nothing
        // of what is not carried.
        let read = followed.desk.ask(person, EXCHANGES_GET, json!({})).await;
        assert_eq!(
            result(&read)["pairs"][0]["id"],
            FOLLOWED,
            "{person} reads the exchange on the console: {read}"
        );
        assert!(
            !read.to_string().contains("not_carried"),
            "{person} reads on the console what is not carried: {read}"
        );
    }
    followed.shut_down().await;
}

/// The read of the pairs a caller follows.
const PAIRS: &str = "meta/workgraph/orders/pairs";

/// The pairs read lists what the caller follows, and nothing else. Under
/// one pair from the launch mob to the second mob, a person who may view
/// both mobs, and an administrator, read at the launch mob's door the pair
/// with its id, the host's label, its two mobs and the side `offerer`
/// (named by no mob and by the launch mob's id alike), and at the second
/// mob's door the same pair with the side `acceptor`: the read answers for
/// the mob a request names. A person who may view the launch mob alone,
/// and an operator who may not address the second mob, read an empty list,
/// in the same answer as on a host that declared no pair; the second mob's
/// door refuses such a person as an id no mob has. A person without
/// `workgraph.view` is refused by the rules. The read takes no field. The
/// console lists it to a caller that holds `workgraph.view`, once, on the
/// read-only console too.
#[tokio::test]
async fn the_pairs_read_lists_what_the_caller_follows_and_nothing_else() {
    let followed = Followed::from_the_desk("label = \"the night desk\"").await;
    let plain = desk().await;
    let launch = followed.desk.mob_id.clone();
    let vault = followed.vault.clone();
    let the_pair = |side: &str| {
        json!({ "pairs": [{
            "pair": FOLLOWED,
            "label": "the night desk",
            "offerer_mob": launch.as_str(),
            "acceptor_mob": vault.as_str(),
            "side": side,
        }] })
    };

    let mut wrong = Vec::new();
    for person in [ROAMER, ROOT] {
        let here = followed.desk.ask(person, PAIRS, json!({})).await;
        if here["result"] != the_pair("offerer") {
            wrong.push(format!(
                "{person}, the launch mob's door: not the pair it offers under: {here}"
            ));
        }
        let by_id = followed
            .desk
            .ask(person, PAIRS, naming(json!({}), Some(&launch)))
            .await;
        if by_id != here {
            wrong.push(format!(
                "{person}: the launch mob's id is answered unlike no mob: {by_id}"
            ));
        }
        let there = followed
            .desk
            .ask(person, PAIRS, naming(json!({}), Some(&vault)))
            .await;
        if there["result"] != the_pair("acceptor") {
            wrong.push(format!(
                "{person}, the second mob's door: not the pair it accepts under: {there}"
            ));
        }
    }

    // A caller that follows none reads what a host with no pair answers.
    for person in [VIEWER, MANAGER, STEWARD] {
        let none = followed.desk.ask(person, PAIRS, json!({})).await;
        let of_no_pair = plain.ask(person, PAIRS, json!({})).await;
        if none["result"] != json!({ "pairs": [] }) || none != of_no_pair {
            wrong.push(format!(
                "{person} follows no pair and is not answered as on a host with none: {none}\n  \
                 a host with none: {of_no_pair}"
            ));
        }
    }
    let refused = followed
        .desk
        .ask(VIEWER, PAIRS, naming(json!({}), Some(&vault)))
        .await;
    if !refuses_the_mob(&refused, vault.as_str()) {
        wrong.push(format!(
            "the second mob's door is served to a person who may not address it: {refused}"
        ));
    }
    let denied = followed.desk.ask(NOBODY, PAIRS, json!({})).await;
    if !refuses_the_access(&denied, "workgraph.view") {
        wrong.push(format!(
            "a person without workgraph.view is not refused by the rules: {denied}"
        ));
    }
    let with_a_field = followed
        .desk
        .ask(ROAMER, PAIRS, json!({ "pair": FOLLOWED }))
        .await;
    if with_a_field["error"]["code"] != json!(-32602) {
        wrong.push(format!("the read takes a field: {with_a_field}"));
    }

    // The console lists the read to a caller that holds workgraph.view.
    for (person, reads) in [(NOBODY, false), (VIEWER, true), (ROOT, true)] {
        for (console, named_console) in [
            (&followed.desk.console, "the console"),
            (&followed.desk.read_only_console, "the read-only console"),
        ] {
            let times = named(console, person, "methods")
                .await
                .iter()
                .filter(|method| method.as_str() == PAIRS)
                .count();
            if times != usize::from(reads) {
                wrong.push(format!(
                    "{named_console} lists {person} the pairs read {times} times, expected {}",
                    usize::from(reads)
                ));
            }
        }
    }

    plain.host.shutdown().await;
    followed.shut_down().await;
    assert!(
        wrong.is_empty(),
        "the pairs read does not list what its caller follows:\n{}",
        wrong.join("\n")
    );
}

// The rows that pin more of the follower's door: what a follower reads a
// party under, which pairs a caller follows where it may view the mobs of
// one and not of another, the pairs read through the host's own door, and
// a table this run did not declare.

/// The reference a follower reads a party of the offering side under where
/// the host names that party to the other side by nothing.
const UNNAMED_PARTY: &str = "a party of the offering side";
/// The second pair of the row of two pairs.
const TO_THE_ANNEX: &str = "desk-to-annex";

/// Every string the JSON value `value` holds, at any depth.
fn strings_of(value: &Value) -> Vec<String> {
    match value {
        Value::String(text) => vec![text.clone()],
        Value::Array(items) => items.iter().flat_map(strings_of).collect(),
        Value::Object(members) => members.values().flat_map(strings_of).collect(),
        _ => Vec::new(),
    }
}

/// The member `member` of the mob `mob` offers [`WORK_TITLE`] across under
/// the pair `pair` to the name `to`, under `key`: the offer commits. The
/// sending half's id.
async fn offered_across(
    host: &UnifiedRuntime,
    mob: &MobId,
    member: &str,
    pair: &str,
    to: &str,
    key: &str,
) -> Value {
    let request = OfferWorkOrderRequest::assign(
        WorkOrderDesignation::counterpart(
            meerkat::WorkExchangeId::new(pair).expect("the pair's id"),
            meerkat::WorkCounterpartPartyRef::new(to).expect("the accepting member's name"),
        ),
        meerkat::ProposedWorkItem::new(WORK_TITLE),
    );
    let offered = as_member_of(host, mob, member)
        .await
        .offer_order(request, WorkAdmissionKey::new(key).expect("a key"))
        .await
        .expect("the offer across is admitted");
    json!(
        offered
            .receipt()
            .expect("the offer across commits")
            .order_id
    )
}

/// A follower reads the offering member under the name the other side
/// holds for it. The host's carrier offers the receiving half as the
/// offering member, by its name in its mob. A viewer of both mobs reads
/// the sending half with that member under the same name and under no
/// fixed reference: no more of who acts than the other side is told, and
/// no less.
#[tokio::test]
async fn a_follower_reads_the_offering_member_under_the_name_the_other_side_holds_for_it() {
    let followed = Followed::from_the_desk("disclose = [\"title\"]").await;
    let sent = followed.sent("liaison-offers-across").await;
    let received =
        serde_json::to_value(followed.received().await).expect("the receiving half in JSON");
    let told = followed.offering.1.to_string();
    assert!(
        strings_of(&received["offerer"]).contains(&told),
        "the fixture: the carrier names the offering member to the other side by its name in \
         its mob: {received}"
    );

    let page = followed.page_of(ROAMER, None, FOLLOWED).await;
    let listed = orders(&page);
    assert_eq!(
        listed.len(),
        1,
        "a viewer of both mobs lists the half the pair carries: {page}"
    );
    assert_eq!(listed[0]["id"], sent["id"], "{page}");
    let shown = strings_of(&listed[0]);
    assert!(
        shown.contains(&told),
        "the follower does not read the offering member under the name the other side holds \
         for it ({told}): {page}"
    );
    assert!(
        !shown.iter().any(|text| text == UNNAMED_PARTY),
        "the follower reads a party the other side is told by name under the fixed \
         reference: {page}"
    );
    followed.shut_down().await;
}

/// A caller follows the pairs both of whose mobs it may view, and no
/// other. The launch mob's liaison may offer to the second mob's teller under
/// one pair and to a third mob's clerk under another, and has an offer
/// open under each. A person with `workgraph.view` whom a rule lets
/// address the second mob and no other reads, at the launch mob's door,
/// the first pair in the pairs read and its half in the list that names
/// it; under the second pair it is answered as under a pair no row has,
/// by the list and by the read. A person a rule lets address every mob
/// reads both pairs and both halves.
#[tokio::test]
async fn a_caller_follows_one_pair_and_not_another() {
    let vault_definition = definition("console-orders-vault");
    let annex_definition = definition("console-orders-annex");
    let mut rules = access_rules();
    rules.rules.push(
        serde_json::from_value(json!({
            "id": "vault-visitors",
            "subjects": [VIEWER],
            "actions": ["agent.view"],
            "mobs": [vault_definition.id.as_str()],
        }))
        .expect("the rule that gives the second mob's address"),
    );
    let desk = desk_under(rules).await;
    let vault = second_mob(&desk.host, vault_definition).await;
    let annex = second_mob(&desk.host, annex_definition).await;
    desk.seat("liaison").await;
    seated(&desk.host, &vault, "teller", BTreeMap::new()).await;
    seated(&desk.host, &annex, "clerk", BTreeMap::new()).await;
    let launch = desk.mob_id.clone();
    let applied = stdio(
        &desk.host,
        EXCHANGES_APPLY,
        json!({ "declaration": format!(
            "[work_order_exchange]\nrevision = 1\n\n[[work_order_exchange.pair]]\n\
             id = \"{FOLLOWED}\"\nofferer_mob = \"{launch}\"\nofferer_members = [\"liaison\"]\n\
             acceptor_mob = \"{vault}\"\nacceptor_member = \"teller\"\n\n\
             [[work_order_exchange.pair]]\n\
             id = \"{TO_THE_ANNEX}\"\nofferer_mob = \"{launch}\"\nofferer_members = [\"liaison\"]\n\
             acceptor_mob = \"{annex}\"\nacceptor_member = \"clerk\"\n"
        ) }),
    )
    .await;
    assert_eq!(result(&applied)["outcome"], "applied", "{applied}");
    let to_the_vault = offered_across(
        &desk.host,
        &launch,
        "liaison",
        FOLLOWED,
        "teller",
        "liaison-to-the-vault",
    )
    .await;
    let to_the_annex = offered_across(
        &desk.host,
        &launch,
        "liaison",
        TO_THE_ANNEX,
        "clerk",
        "liaison-to-the-annex",
    )
    .await;

    let the_pair = |pair: &str, accepting: &MobId| {
        json!({
            "pair": pair,
            "label": null,
            "offerer_mob": launch.as_str(),
            "acceptor_mob": accepting.as_str(),
            "side": "offerer",
        })
    };
    // The pairs a pairs read lists, by their ids.
    let listed_pairs = |answer: &Value| {
        let mut pairs = answer["result"]["pairs"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        pairs.sort_by_key(|pair| pair["pair"].as_str().map(str::to_string));
        pairs
    };
    let mut wrong = Vec::new();

    // The person who may view the second mob and not the third.
    let pairs = desk.ask(VIEWER, PAIRS, json!({})).await;
    if listed_pairs(&pairs) != vec![the_pair(FOLLOWED, &vault)] {
        wrong.push(format!(
            "the pairs read does not list exactly the pair whose two mobs the person may view: \
             {pairs}"
        ));
    }
    let page = desk
        .ask(VIEWER, LIST, json!({ "exchange": FOLLOWED }))
        .await;
    let listed = orders(&page);
    if listed.len() != 1 || listed[0]["id"] != to_the_vault {
        wrong.push(format!(
            "the person does not list the half of the pair it follows: {page}"
        ));
    }
    let other = desk
        .ask(VIEWER, LIST, json!({ "exchange": TO_THE_ANNEX }))
        .await;
    let of_no_pair = desk
        .ask(VIEWER, LIST, json!({ "exchange": NO_SUCH_PAIR }))
        .await;
    if other != of_no_pair || other["result"] != no_orders() {
        wrong.push(format!(
            "the list under the pair the person does not follow is not the list under a pair no \
             row has: {other}\n  a pair no row has: {of_no_pair}"
        ));
    }
    let read = desk
        .ask(
            VIEWER,
            GET,
            json!({ "order_id": to_the_annex, "exchange": TO_THE_ANNEX }),
        )
        .await;
    if !no_such_order(&read, &to_the_annex) {
        wrong.push(format!(
            "the read of the half of the pair the person does not follow finds an order: {read}"
        ));
    }

    // The person who may view every mob.
    let pairs = desk.ask(ROAMER, PAIRS, json!({})).await;
    if listed_pairs(&pairs) != vec![the_pair(TO_THE_ANNEX, &annex), the_pair(FOLLOWED, &vault)] {
        wrong.push(format!(
            "a person who may view every mob does not read both pairs: {pairs}"
        ));
    }
    for (pair, half) in [(FOLLOWED, &to_the_vault), (TO_THE_ANNEX, &to_the_annex)] {
        let page = desk.ask(ROAMER, LIST, json!({ "exchange": pair })).await;
        let listed = orders(&page);
        if listed.len() != 1 || &listed[0]["id"] != half {
            wrong.push(format!(
                "a person who may view every mob does not list the half under {pair}: {page}"
            ));
        }
    }

    shut_down(&desk.host, &[&vault, &annex]).await;
    assert!(
        wrong.is_empty(),
        "a caller does not follow exactly the pairs whose two mobs it may view:\n{}",
        wrong.join("\n")
    );
}

/// The host's own door reads the pairs of the mob a request names: it
/// follows every pair. Under one pair from the launch mob to the second
/// mob it reads, with no mob named, the pair with the side `offerer`, and
/// with the second mob named the same pair with the side `acceptor`. On a
/// host that declared no pair it reads an empty list. The read takes no
/// field on this door either.
#[tokio::test]
async fn the_hosts_own_door_reads_the_pairs_of_the_mob_a_request_names() {
    let followed = Followed::from_the_desk("label = \"the night desk\"").await;
    let plain = desk().await;
    let launch = followed.desk.mob_id.clone();
    let vault = followed.vault.clone();
    let the_pair = |side: &str| {
        json!({ "pairs": [{
            "pair": FOLLOWED,
            "label": "the night desk",
            "offerer_mob": launch.as_str(),
            "acceptor_mob": vault.as_str(),
            "side": side,
        }] })
    };

    let here = stdio(&followed.desk.host, PAIRS, json!({})).await;
    assert_eq!(
        result(&here),
        &the_pair("offerer"),
        "the host's own door, the launch mob: {here}"
    );
    let there = stdio(&followed.desk.host, PAIRS, naming(json!({}), Some(&vault))).await;
    assert_eq!(
        result(&there),
        &the_pair("acceptor"),
        "the host's own door, the second mob: {there}"
    );
    let none = stdio(&plain.host, PAIRS, json!({})).await;
    assert_eq!(
        result(&none),
        &json!({ "pairs": [] }),
        "the host's own door of a host with no pair: {none}"
    );
    let with_a_field = stdio(&followed.desk.host, PAIRS, json!({ "pair": FOLLOWED })).await;
    assert_eq!(
        with_a_field["error"]["code"],
        json!(-32602),
        "the read takes a field on the host's own door: {with_a_field}"
    );

    plain.host.shutdown().await;
    followed.shut_down().await;
}

/// A table this run did not declare is followed by nobody. A viewer of
/// both mobs lists the half a pair carries while the run that declared the
/// pair serves it. Once the host's exchange stands as a launch that
/// declared nothing opens it over the same record, its read names no row
/// in force (as where the stored declaration cannot be read), and every
/// caller is answered as for a pair no row has: by the list, by the read
/// of the order, and by the pairs read, on the console and on the host's
/// own door.
#[tokio::test]
async fn a_table_this_run_did_not_declare_is_followed_by_nobody() {
    let followed = Followed::from_the_desk("disclose = [\"title\"]").await;
    let sent = followed.sent("liaison-offers-across").await;
    let page = followed.page_of(ROAMER, None, FOLLOWED).await;
    assert_eq!(
        orders(&page).len(),
        1,
        "the fixture: a viewer of both mobs lists the half while this run declared the table: \
         {page}"
    );

    followed
        .desk
        .host
        .work_order_host()
        .exchange()
        .await
        .expect("the host's exchange")
        .reopen_as_a_launch_without_a_declaration()
        .await;

    for person in [ROAMER, ROOT] {
        let page = followed.page_of(person, None, FOLLOWED).await;
        let of_no_pair = followed.page_of(person, None, NO_SUCH_PAIR).await;
        assert_eq!(
            page, of_no_pair,
            "{person}: the list under the pair is not the list under a pair no row has"
        );
        assert_eq!(result(&page), &no_orders(), "{person}: {page}");
        let pairs = followed.desk.ask(person, PAIRS, json!({})).await;
        assert_eq!(
            result(&pairs),
            &json!({ "pairs": [] }),
            "{person}: the pairs read names a pair of a table this run did not declare: {pairs}"
        );
    }
    let read = followed.read_of(ROAMER, None, &sent["id"], FOLLOWED).await;
    assert!(no_such_order(&read, &sent["id"]), "{read}");
    let on_the_host_door = stdio(&followed.desk.host, PAIRS, json!({})).await;
    assert_eq!(
        result(&on_the_host_door),
        &json!({ "pairs": [] }),
        "the host's own door names a pair of a table this run did not declare: \
         {on_the_host_door}"
    );
    followed.shut_down().await;
}

// The rows of a pair one of whose members is private to a person: such a
// member is no party of an exchange.

/// How the launch mob's `liaison` stands when a row's pair is applied.
#[derive(Clone, Copy)]
enum Liaison {
    /// Seated, private to a person who is none of the people of the rows.
    Private,
    /// Not seated: the mob holds no member under the name.
    NotSeated,
}

impl Followed {
    /// The pair between the launch mob's `liaison` and the second mob's
    /// `teller`, under [`access_rules`], with the liaison as `liaison` says: from
    /// the liaison to the teller for `from_the_desk`, from the teller to the
    /// liaison otherwise. The pair discloses the title.
    async fn with_the_liaison(liaison: Liaison, from_the_desk: bool) -> Self {
        let desk = desk_under(access_rules()).await;
        let vault = second_mob(&desk.host, definition("console-orders-vault")).await;
        match liaison {
            Liaison::Private => desk.seat_private("liaison").await,
            Liaison::NotSeated => {}
        }
        seated(&desk.host, &vault, "teller", BTreeMap::new()).await;
        let (offering, accepting) = if from_the_desk {
            ((desk.mob_id.clone(), "liaison"), (vault.clone(), "teller"))
        } else {
            ((vault.clone(), "teller"), (desk.mob_id.clone(), "liaison"))
        };
        let followed = Self {
            desk,
            vault,
            offering,
            accepting,
        };
        followed
            .apply(&pair_declared(
                1,
                (&followed.offering.0, followed.offering.1),
                (&followed.accepting.0, followed.accepting.1),
                "disclose = [\"title\"]",
            ))
            .await;
        followed
    }
}

/// The row of the declared member `member` in the list `list` of the
/// host's read of its exchange (`members`: the accepting members;
/// `offerers`: the members that may offer), on the host's own door.
async fn declared_row(host: &UnifiedRuntime, list: &str, member: &str) -> Value {
    let read = stdio(host, EXCHANGES_GET, json!({})).await;
    result(&read)[list]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["member"] == member))
        .cloned()
        .unwrap_or_else(|| panic!("the host's read lists {member} among its {list}: {read}"))
}

/// Passes of the host's carrier: more than the one a receiving half is
/// offered in.
async fn carried(host: &UnifiedRuntime) {
    for _ in 0..10 {
        host.work_order_host().carry().await;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The seat the mob `mob` itself gives its member `member` for work
/// orders, whatever the host answers Core about that member.
async fn seat_the_mob_gives(
    host: &UnifiedRuntime,
    mob: &MobId,
    member: &str,
) -> Option<meerkat::WorkMemberSeat> {
    let resolved = host
        .resolve_mob(Some(mob))
        .await
        .expect("the mob of the host resolves");
    let own = resolved.mob_handle().work_order_host_facts();
    meerkat::WorkOrderHostFacts::member_seat(&own, &member_key(mob, member))
        .await
        .seat()
}

/// The WorkGraph service of the mob `mob` bound to its member `member` in
/// the seat the mob itself gives it, with the host's answers. A row acts
/// through it as a member the host answers no seat for: the actor is made
/// by hand, as no product path makes one for such a member.
async fn as_seated_by_the_mob(
    host: &UnifiedRuntime,
    mob: &MobId,
    member: &str,
) -> WorkGraphService {
    let seat = seat_the_mob_gives(host, mob, member)
        .await
        .expect("the mob seats the member");
    let resolved = host
        .resolve_mob(Some(mob))
        .await
        .expect("the mob of the host resolves");
    resolved
        .workgraph_service()
        .expect("the mob's WorkGraph")
        .bound_to(WorkActor::mob_member(member_key(mob, member), seat).expect("the member's actor"))
        .with_order_host_facts(host.work_order_host_facts(resolved.mob_handle()))
}

/// The orders the member `member` of the mob `mob` reads as its own, each
/// in JSON.
async fn orders_of(host: &UnifiedRuntime, mob: &MobId, member: &str) -> Vec<Value> {
    let (orders, _) = as_seated_by_the_mob(host, mob, member)
        .await
        .orders_page(meerkat::WorkOrderFilter::default())
        .await
        .expect("the member's orders");
    orders
        .iter()
        .map(|order| serde_json::to_value(order).expect("an order in JSON"))
        .collect()
}

/// An offer of [`WORK_TITLE`] across under [`FOLLOWED`] to the name `to`.
fn an_offer_across(to: &str) -> OfferWorkOrderRequest {
    OfferWorkOrderRequest::assign(
        WorkOrderDesignation::counterpart(
            meerkat::WorkExchangeId::new(FOLLOWED).expect("the pair's id"),
            meerkat::WorkCounterpartPartyRef::new(to).expect("the accepting member's name"),
        ),
        meerkat::ProposedWorkItem::new(WORK_TITLE),
    )
}

/// `text` with the ids of the two mobs of `followed` replaced by what each
/// is: the ids differ from one host of a row to the next.
fn without_the_mobs(followed: &Followed, text: &str) -> String {
    text.replace(followed.desk.mob_id.as_str(), "<the launch mob>")
        .replace(followed.vault.as_str(), "<the second mob>")
}

/// `read` in fixed words for what each host of a row makes anew, so that
/// the reads of two hosts of one scene compare value for value: each time
/// reads as one word, the incarnation of the mob a seat is of as another,
/// the digest of a member's own input (made over its seat) as a third,
/// the two mobs of `followed` as what each is ([`without_the_mobs`]), and
/// the id of the half `sent` as one word where a half was sent (null for
/// none). Every other value stands as it was read.
fn in_fixed_words(followed: &Followed, sent: &Value, read: &Value) -> Value {
    fn fixed(value: &mut Value, under: &str) {
        match value {
            Value::Object(members) => {
                for (key, member) in members.iter_mut() {
                    fixed(member, key);
                }
            }
            Value::Array(items) => {
                for item in items {
                    fixed(item, under);
                }
            }
            Value::Null => {}
            other => {
                let a_time = other
                    .as_str()
                    .is_some_and(|text| chrono::DateTime::parse_from_rfc3339(text).is_ok());
                if a_time {
                    *other = json!("<a time>");
                } else if under == "mob_incarnation" || under == "request_digest" {
                    *other = json!(format!("<the {under} of this host>"));
                }
            }
        }
    }
    let mut read = read.clone();
    fixed(&mut read, "");
    let mut text = without_the_mobs(followed, &read.to_string());
    if let Some(id) = sent["id"].as_str() {
        text = text.replace(id, "<the half sent>");
    }
    serde_json::from_str(&text).expect("the read in fixed words")
}

/// The places where the reads `one` and `other` differ, each with the two
/// values that stand there, or with the member only one of the two holds.
fn differing(one: &Value, other: &Value) -> Vec<String> {
    fn at(one: &Value, other: &Value, place: &str, found: &mut Vec<String>) {
        match (one, other) {
            (Value::Object(one), Value::Object(other)) => {
                let keys: std::collections::BTreeSet<&String> =
                    one.keys().chain(other.keys()).collect();
                for key in keys {
                    let place = format!("{place}.{key}");
                    match (one.get(key), other.get(key)) {
                        (Some(one), Some(other)) => at(one, other, &place, found),
                        (one, other) => found.push(format!("{place}: {one:?} against {other:?}")),
                    }
                }
            }
            (Value::Array(one), Value::Array(other)) if one.len() == other.len() => {
                for (index, (one, other)) in one.iter().zip(other).enumerate() {
                    at(one, other, &format!("{place}.{index}"), found);
                }
            }
            (one, other) => {
                if one != other {
                    found.push(format!("{place}: {one} against {other}"));
                }
            }
        }
    }
    let mut found = Vec::new();
    at(one, other, "", &mut found);
    found
}

/// What a person who may view both mobs of the pair of `followed`, and is
/// no administrator, reads of the pair at the two mobs' doors, each answer
/// whole and in fixed words ([`in_fixed_words`]; `sent` is the half the
/// offering member sent, null where it sent none): the pairs read and the
/// list under the pair at each door, and what is offered to that person at
/// the accepting mob's door.
async fn read_at_the_doors(followed: &Followed, sent: &Value) -> Value {
    let mut read = serde_json::Map::new();
    for (mob, door) in [
        (followed.offering_door(), "the offering mob's door"),
        (followed.accepting_door(), "the accepting mob's door"),
    ] {
        let pairs = followed
            .desk
            .ask(ROAMER, PAIRS, naming(json!({}), mob))
            .await;
        let page = followed.page_of(ROAMER, mob, FOLLOWED).await;
        read.insert(
            door.to_string(),
            json!({ "the pairs read": pairs, "the list under the pair": page }),
        );
    }
    let pending = followed
        .desk
        .ask(
            ROAMER,
            PENDING,
            naming(json!({ "role": "acceptor" }), followed.accepting_door()),
        )
        .await;
    read.insert(
        "offered to the person at the accepting mob's door".to_string(),
        pending,
    );
    in_fixed_words(followed, sent, &Value::Object(read))
}

/// What the callers that are no administrators read of the pair of
/// `followed` once its offering member sent the half `sent` and the
/// carrier passed, each answer whole and in fixed words
/// ([`in_fixed_words`]): the offering member of its own half; and a person
/// who may view both mobs of the read of that half by its id, with the
/// pair and without it, and of the two mobs' doors
/// ([`read_at_the_doors`]).
async fn read_by_others(followed: &Followed, sent: &Value) -> Value {
    let door = followed.offering_door();
    let own = serde_json::to_value(followed.own_half(&sent["id"]).await)
        .expect("the offering member's half in JSON");
    let by_id = followed.read_of(ROAMER, door, &sent["id"], FOLLOWED).await;
    let unnamed = followed
        .desk
        .ask(ROAMER, GET, naming(json!({ "order_id": sent["id"] }), door))
        .await;
    let of_the_half = json!({
        "the offering member's own half": own,
        "a follower's read by id": by_id,
        "the read by id without the pair": unnamed,
    });
    json!({
        "the reads of the half": in_fixed_words(followed, sent, &of_the_half),
        "the doors": read_at_the_doors(followed, sent).await,
    })
}

/// A member private to a person is not marked as the accepting member of
/// a pair. The second mob's teller may offer to the launch mob's liaison, who
/// is seated and private to a person. The host's apply marks no seat for
/// the liaison, and the host's read of its exchange says why. The teller's
/// offer across commits, as an offer across to a name no member holds
/// does; no pass of the carrier offers the liaison an order. Every reader
/// that is no administrator reads what it reads where the mob holds no
/// member under the name: the offering member of its own half, and a
/// person who may view both mobs of the list under the pair and of the
/// pairs read.
#[tokio::test]
async fn a_member_private_to_a_person_is_not_marked_as_the_accepting_member_of_a_pair() {
    let followed = Followed::with_the_liaison(Liaison::Private, false).await;
    let unplaced = Followed::with_the_liaison(Liaison::NotSeated, false).await;
    let mut wrong = Vec::new();

    let row = declared_row(&followed.desk.host, "members", "liaison").await;
    if row["standing"] != "not_pinned"
        || row["reason"] != "private_member"
        || !row["seat"].is_null()
    {
        wrong.push(format!(
            "the host's read does not show the private member as not pinned, and why: {row}"
        ));
    }
    let contrast = declared_row(&unplaced.desk.host, "members", "liaison").await;
    assert_eq!(
        (contrast["standing"].clone(), contrast["reason"].clone()),
        (json!("not_pinned"), json!("no_live_seat")),
        "the fixture: a name no member holds is not pinned: {contrast}"
    );

    let sent = followed.sent("an-offer-across").await;
    let sent_to_nobody = unplaced.sent("an-offer-across").await;
    carried(&followed.desk.host).await;
    carried(&unplaced.desk.host).await;
    let held = orders_of(&followed.desk.host, &followed.accepting.0, "liaison").await;
    if !held.is_empty() {
        wrong.push(format!(
            "an order was offered to the private member: {held:?}"
        ));
    }
    let read = read_by_others(&followed, &sent).await;
    let of_nobody = read_by_others(&unplaced, &sent_to_nobody).await;
    for place in differing(&read, &of_nobody) {
        wrong.push(format!(
            "the other readers do not read what they read where no member holds the name, at \
             {place}"
        ));
    }

    unplaced.shut_down().await;
    followed.shut_down().await;
    assert!(
        wrong.is_empty(),
        "a member private to a person is a pair's accepting member:\n{}",
        wrong.join("\n")
    );
}

/// A member private to a person is not marked as one that may offer. The
/// launch mob's liaison, seated and private to a person, is named by a pair
/// as the member that may offer to the second mob's teller. The host's
/// apply marks no seat for the liaison, and the host's read says why. An
/// offer across made as the liaison is not admitted, and is answered what the
/// offer of a member no apply marked is answered; no order is written: a
/// person who may view both mobs lists nothing under the pair, and the
/// teller holds no order.
#[tokio::test]
async fn a_member_private_to_a_person_is_not_marked_as_one_that_may_offer() {
    let followed = Followed::with_the_liaison(Liaison::Private, true).await;
    // A liaison that is seated only after the apply: no apply marked it.
    let unmarked = Followed::with_the_liaison(Liaison::NotSeated, true).await;
    unmarked.desk.seat("liaison").await;
    let mut wrong = Vec::new();

    let row = declared_row(&followed.desk.host, "offerers", "liaison").await;
    if row["standing"] != "not_pinned"
        || row["reason"] != "private_member"
        || !row["seat"].is_null()
    {
        wrong.push(format!(
            "the host's read does not show the private member as not pinned, and why: {row}"
        ));
    }

    let offered = as_seated_by_the_mob(&followed.desk.host, &followed.desk.mob_id, "liaison")
        .await
        .offer_order(
            an_offer_across("teller"),
            WorkAdmissionKey::new("a-private-offer").expect("a key"),
        )
        .await;
    let committed = offered
        .as_ref()
        .is_ok_and(|offered| offered.receipt().is_some());
    let answer = offered
        .err()
        .map(|refusal| without_the_mobs(&followed, &refusal.to_string()));
    let of_no_mark = as_seated_by_the_mob(&unmarked.desk.host, &unmarked.desk.mob_id, "liaison")
        .await
        .offer_order(
            an_offer_across("teller"),
            WorkAdmissionKey::new("a-private-offer").expect("a key"),
        )
        .await;
    assert!(
        !of_no_mark
            .as_ref()
            .is_ok_and(|offered| offered.receipt().is_some()),
        "the fixture: the offer of a member no apply marked is not admitted"
    );
    let answer_of_no_mark = of_no_mark
        .err()
        .map(|refusal| without_the_mobs(&unmarked, &refusal.to_string()));
    if committed {
        wrong.push("an offer across made as the private member is admitted".to_string());
    } else if answer != answer_of_no_mark {
        wrong.push(format!(
            "the private member's offer is not answered as the offer of a member no apply \
             marked: {answer:?}\n  a member no apply marked: {answer_of_no_mark:?}"
        ));
    }

    carried(&followed.desk.host).await;
    carried(&unmarked.desk.host).await;
    let page = followed.page_of(ROAMER, None, FOLLOWED).await;
    if result(&page) != &no_orders() {
        wrong.push(format!(
            "a person who may view both mobs lists an order under the pair: {page}"
        ));
    }
    let at_the_doors = read_at_the_doors(&followed, &Value::Null).await;
    let of_no_mark = read_at_the_doors(&unmarked, &Value::Null).await;
    for place in differing(&at_the_doors, &of_no_mark) {
        wrong.push(format!(
            "the doors do not read what they read where no apply marked the member, at {place}"
        ));
    }
    let held = orders_of(&followed.desk.host, &followed.vault, "teller").await;
    if !held.is_empty() {
        wrong.push(format!("the accepting member holds an order: {held:?}"));
    }

    unmarked.shut_down().await;
    followed.shut_down().await;
    assert!(
        wrong.is_empty(),
        "a member private to a person may offer under a pair:\n{}",
        wrong.join("\n")
    );
}

/// A row of every member does not count a member private to a person. The
/// launch mob seats a clerk, and a liaison that is private to a person, and a
/// pair lets every member of it offer to the second mob's teller. The
/// host's apply marks the clerk's seat and lists the clerk among the
/// members that may offer; it marks no seat for the private liaison and does
/// not list it.
#[tokio::test]
async fn a_row_of_every_member_does_not_count_a_member_private_to_a_person() {
    let desk = desk().await;
    let vault = second_mob(&desk.host, definition("console-orders-vault")).await;
    desk.seat("clerk").await;
    desk.seat_private("liaison").await;
    seated(&desk.host, &vault, "teller", BTreeMap::new()).await;
    let applied = stdio(
        &desk.host,
        EXCHANGES_APPLY,
        json!({ "declaration": pair_declared(1, (&desk.mob_id, "*"), (&vault, "teller"), "") }),
    )
    .await;
    assert_eq!(result(&applied)["outcome"], "applied", "{applied}");
    let read = stdio(&desk.host, EXCHANGES_GET, json!({})).await;
    let offerers: Vec<String> = result(&read)["offerers"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row["member"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    assert!(
        offerers.contains(&"clerk".to_string()),
        "the fixture: the apply marks a member the mob seats for everyone: {read}"
    );
    shut_down(&desk.host, &[&vault]).await;
    assert!(
        !offerers.contains(&"liaison".to_string()),
        "a row of every member counts a member private to a person: {read}"
    );
}

/// A member seated private under a name a pair holds is not marked by the
/// next apply. The second mob's teller may offer to the launch mob's liaison,
/// and an apply marked the liaison's seat. The liaison is retired, and a member
/// private to a person is seated under its name: it holds another seat,
/// which no apply marked, and the host's read says that it is private to
/// a person. The same declaration applied again marks no seat for it, and
/// the host's read says why; an offer across the teller makes after that
/// is never offered to it.
#[tokio::test]
async fn a_member_seated_private_under_a_name_a_pair_holds_is_not_marked_by_the_next_apply() {
    let followed = Followed::from_the_vault("disclose = [\"title\"]").await;
    let host = &followed.desk.host;
    let before = declared_row(host, "members", "liaison").await;
    assert_eq!(
        before["standing"], "pinned",
        "the fixture: the apply marked the seat of the liaison: {before}"
    );
    let mut wrong = Vec::new();

    followed.desk.retired("liaison").await;
    followed.desk.seat_private("liaison").await;
    let unmarked = declared_row(host, "members", "liaison").await;
    if unmarked["standing"] != "not_pinned" || unmarked["reason"] != "private_member" {
        wrong.push(format!(
            "before any apply the host's read does not say that the member seated under the \
             name is private to a person: {unmarked}"
        ));
    }

    let again = stdio(
        host,
        EXCHANGES_APPLY,
        json!({ "declaration": pair_declared(
            1,
            (&followed.offering.0, followed.offering.1),
            (&followed.accepting.0, followed.accepting.1),
            "disclose = [\"title\"]",
        ) }),
    )
    .await;
    assert!(
        result(&again)["outcome"].is_string(),
        "the fixture: the same declaration is applied again: {again}"
    );
    let after = declared_row(host, "members", "liaison").await;
    if after["standing"] != "not_pinned" || after["reason"] != "private_member" {
        wrong.push(format!(
            "the next apply marked the seat of the private member, or the host's read does not \
             say why it did not: {after}"
        ));
    }

    let sent = offered_across(
        host,
        &followed.offering.0,
        "teller",
        FOLLOWED,
        "liaison",
        "after-the-private-seat",
    )
    .await;
    let id = sent.as_str().unwrap_or_default().to_string();
    assert!(!id.is_empty(), "the fixture: the sending half's id: {sent}");
    carried(host).await;
    let held = orders_of(host, &followed.accepting.0, "liaison").await;
    if held.iter().any(|order| order.to_string().contains(&id)) {
        wrong.push(format!(
            "the offer across made after the private member was seated was offered to it: \
             {held:?}"
        ));
    }

    followed.shut_down().await;
    assert!(
        wrong.is_empty(),
        "a member seated private under a name a pair holds is marked or offered to:\n{}",
        wrong.join("\n")
    );
}

// The rows of what the host answers Core about a member private to a
// person, and of what Core makes of the answers.

/// The labels of a member private to a person who is none of the people of
/// the rows.
fn private_to_someone_else() -> BTreeMap<String, String> {
    BTreeMap::from([(
        crate::access::PRIVATE_TO_LABEL.to_string(),
        "console-caller:v1:someone-else".to_string(),
    )])
}

/// What the host answers Core about the member `member` of the mob `mob`
/// as the acceptor of a new offer: whether it has a seat an order can be
/// made for, and how it stands under the host's exchange.
async fn answered_about(host: &UnifiedRuntime, mob: &MobId, member: &str) -> (bool, String) {
    let resolved = host
        .resolve_mob(Some(mob))
        .await
        .expect("the mob of the host resolves");
    let facts = host.work_order_host_facts(resolved.mob_handle());
    let key = member_key(mob, member);
    (
        facts.member_seat(&key).await.seat().is_some(),
        format!("{:?}", facts.offer_apply(&key).await),
    )
}

/// An item of the mob `mob` that its member `member` holds: its id and its
/// revision.
async fn item_held_by_the_member(
    host: &UnifiedRuntime,
    mob: &MobId,
    member: &str,
    title: &str,
) -> (meerkat::WorkItemId, u64) {
    let created = stdio(
        host,
        "meta/workgraph/create",
        naming(json!({ "title": title }), Some(mob)),
    )
    .await;
    let created = result(&created);
    let item = created.get("item").unwrap_or(created);
    let id: meerkat::WorkItemId =
        serde_json::from_value(item["id"].clone()).expect("the item's id");
    let resolved = host
        .resolve_mob(Some(mob))
        .await
        .expect("the mob of the host resolves");
    let claimed = resolved
        .workgraph_service()
        .expect("the mob's WorkGraph")
        .claim(ClaimWorkItemRequest {
            id: id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: item["revision"].as_u64().expect("the item's revision"),
            owner: WorkOwner::new(member_key(mob, member)),
            lease_seconds: None,
            lease_expires_at: None,
        })
        .await
        .expect("the member claims the item");
    (id, claimed.revision)
}

/// What an offer was answered: its refusal, by code and in words, or that
/// it was not refused.
fn answered(result: Result<meerkat::WorkOrderOutcome, meerkat::WorkOrderError>) -> String {
    match result {
        Err(meerkat::WorkOrderError::Refused(refusal)) => {
            format!("refused {}: {refusal}", refusal.code())
        }
        other => format!("not refused: {other:?}"),
    }
}

/// The host answers about a member private to a person as about a name no
/// member holds. Core asks the host two things about the acceptor of a new
/// offer: whether it has a seat an order can be made for, and how it
/// stands under the host's exchange. For a member private to a person,
/// which its mob seats, both answers are the answers for a name no member
/// holds: where no declaration names the member, in the launch mob and in
/// a second mob of the host, and where a pair names it as its accepting
/// member.
#[tokio::test]
async fn the_host_answers_about_a_member_private_to_a_person_as_about_a_name_no_member_holds() {
    let mut wrong = Vec::new();

    // No declaration names the member.
    let desk = desk().await;
    let vault = second_mob(&desk.host, definition("console-orders-vault")).await;
    desk.seat_private("confidant").await;
    seated(&desk.host, &vault, "confidant", private_to_someone_else()).await;
    for (mob, named) in [(&desk.mob_id, "the launch mob"), (&vault, "a second mob")] {
        assert!(
            seat_the_mob_gives(&desk.host, mob, "confidant")
                .await
                .is_some(),
            "the fixture: {named} seats the private member"
        );
        let private = answered_about(&desk.host, mob, "confidant").await;
        let nobody = answered_about(&desk.host, mob, "ghost").await;
        if private != nobody {
            wrong.push(format!(
                "{named}, a member no declaration names: {private:?}\n  a name no member holds: \
                 {nobody:?}"
            ));
        }
    }
    shut_down(&desk.host, &[&vault]).await;

    // A pair names the member as its accepting member.
    let followed = Followed::with_the_liaison(Liaison::Private, false).await;
    let unplaced = Followed::with_the_liaison(Liaison::NotSeated, false).await;
    let private = answered_about(&followed.desk.host, &followed.accepting.0, "liaison").await;
    let nobody = answered_about(&unplaced.desk.host, &unplaced.accepting.0, "liaison").await;
    if private != nobody {
        wrong.push(format!(
            "a pair's accepting member: {private:?}\n  a declared name no member holds: {nobody:?}"
        ));
    }
    unplaced.shut_down().await;
    followed.shut_down().await;

    assert!(
        wrong.is_empty(),
        "the host answers about a member private to a person otherwise than about a name no \
         member holds:\n{}",
        wrong.join("\n")
    );
}

/// A member's offer to a colleague private to a person is answered as an
/// offer to a name no member holds. In the launch mob and in a second mob
/// of the host, the liaison holds an item and offers it, through its own
/// service, to a colleague that is private to a person: the answer is
/// Core's one refusal about an acceptor, the answer of the same offer to a
/// name no member holds, and nothing is written. The refusal is about the
/// acceptor: the same item then goes to a colleague the mob seats for
/// everyone.
#[tokio::test]
async fn a_members_offer_to_a_private_colleague_is_answered_as_to_a_name_no_member_holds() {
    let desk = desk().await;
    let host = &desk.host;
    let vault = second_mob(host, definition("console-orders-vault")).await;
    let launch = desk.mob_id.clone();
    for mob in [&launch, &vault] {
        seated(host, mob, "liaison", BTreeMap::new()).await;
        seated(host, mob, "clerk", BTreeMap::new()).await;
        seated(host, mob, "confidant", private_to_someone_else()).await;
    }
    let mut wrong = Vec::new();
    for (mob, named) in [(&launch, "the launch mob"), (&vault, "a second mob")] {
        let item =
            item_held_by_the_member(host, mob, "liaison", "an item the liaison hands on").await;
        let offer_to = |to: &str| {
            OfferWorkOrderRequest::transfer(
                WorkOrderDesignation::local(member_key(mob, to)),
                item.0.clone(),
                item.1,
            )
        };
        let key = |text: &str| WorkAdmissionKey::new(text).expect("a key");
        let liaison = as_member_of(host, mob, "liaison").await;
        let to_the_private = answered(
            liaison
                .offer_order(offer_to("confidant"), key("to-the-private-member"))
                .await,
        );
        let to_nobody = answered(
            liaison
                .offer_order(offer_to("ghost"), key("to-nobody"))
                .await,
        );
        assert!(
            to_nobody.starts_with("refused authority_not_live"),
            "the fixture: {named}: an offer to a name no member holds is Core's one refusal about \
             an acceptor: {to_nobody}"
        );
        if to_the_private != to_nobody {
            wrong.push(format!(
                "{named}: the offer to the private member: {to_the_private}\n  to a name no \
                 member holds: {to_nobody}"
            ));
            continue;
        }
        let (written, _) = liaison
            .orders_page(meerkat::WorkOrderFilter::default())
            .await
            .expect("the offering member's orders");
        let offered = orders_of(host, mob, "confidant").await;
        if !written.is_empty() || !offered.is_empty() {
            wrong.push(format!(
                "{named}: a refused offer wrote an order: {written:?}; offered to the private \
                 member: {offered:?}"
            ));
        }
        let to_a_colleague = liaison
            .offer_order(offer_to("clerk"), key("to-a-colleague"))
            .await;
        assert!(
            matches!(
                to_a_colleague,
                Ok(meerkat::WorkOrderOutcome::Committed { .. })
            ),
            "the fixture: {named}: the same item goes to a colleague the mob seats for everyone: \
             {to_a_colleague:?}"
        );
    }
    shut_down(host, &[&vault]).await;
    assert!(
        wrong.is_empty(),
        "a member's offer to a member private to a person is not answered as to nobody:\n{}",
        wrong.join("\n")
    );
}

/// A holder's hand-over to a colleague private to a person is answered as
/// a hand-over to a name no member holds. The clerk holds an item under an
/// order of the liaison's that it accepted, and hands it on as a holder does:
/// by its own offer of the item to a colleague. To a colleague that is
/// private to a person the answer is Core's one refusal about an acceptor,
/// the answer of the same hand-over to a name no member holds, and nothing
/// is offered to that colleague. The refusal is about the acceptor: the
/// clerk then hands the item on to a colleague the mob seats for everyone.
#[tokio::test]
async fn a_holders_hand_over_to_a_private_colleague_is_answered_as_to_a_name_no_member_holds() {
    let desk = desk().await;
    let host = &desk.host;
    let mob = desk.mob_id.clone();
    for member in ["liaison", "clerk", "intake"] {
        desk.seat(member).await;
    }
    desk.seat_private("confidant").await;
    let key = |text: &str| WorkAdmissionKey::new(text).expect("a key");

    // The clerk holds the item under the liaison's order.
    let item = item_held_by_the_member(host, &mob, "liaison", "an item that is handed on").await;
    let offered = as_member_of(host, &mob, "liaison")
        .await
        .offer_order(
            OfferWorkOrderRequest::transfer(
                WorkOrderDesignation::local(member_key(&mob, "clerk")),
                item.0.clone(),
                item.1,
            ),
            key("liaison-hands-on"),
        )
        .await
        .expect("the liaison's offer to the clerk is admitted");
    let order_id = json!(offered.receipt().expect("the offer commits").order_id);
    let order = desk.order_read_by_member("liaison", &order_id).await;
    desk.accepted_by_member("clerk", &order, "clerk-takes")
        .await;
    let held = host
        .workgraph_service()
        .expect("the WorkGraph service")
        .get(None, None, item.0.clone())
        .await
        .expect("the item the clerk holds");

    let hand_over_to = |to: &str| {
        OfferWorkOrderRequest::transfer(
            WorkOrderDesignation::local(member_key(&mob, to)),
            item.0.clone(),
            held.revision,
        )
    };
    let clerk = as_member_of(host, &mob, "clerk").await;
    let to_the_private = answered(
        clerk
            .offer_order(hand_over_to("confidant"), key("on-to-the-private-member"))
            .await,
    );
    let to_nobody = answered(
        clerk
            .offer_order(hand_over_to("ghost"), key("on-to-nobody"))
            .await,
    );
    assert!(
        to_nobody.starts_with("refused authority_not_live"),
        "the fixture: a hand-over to a name no member holds is Core's one refusal about an \
         acceptor: {to_nobody}"
    );
    let mut wrong = Vec::new();
    if to_the_private == to_nobody {
        let offered = orders_of(host, &mob, "confidant").await;
        if !offered.is_empty() {
            wrong.push(format!(
                "a refused hand-over offered the private member an order: {offered:?}"
            ));
        }
        let to_a_colleague = clerk
            .offer_order(hand_over_to("intake"), key("on-to-a-colleague"))
            .await;
        assert!(
            matches!(
                to_a_colleague,
                Ok(meerkat::WorkOrderOutcome::Committed { .. })
            ),
            "the fixture: the clerk hands the item on to a colleague the mob seats for everyone: \
             {to_a_colleague:?}"
        );
    } else {
        wrong.push(format!(
            "the hand-over to the private member: {to_the_private}\n  to a name no member holds: \
             {to_nobody}"
        ));
    }
    desk.host.shutdown().await;
    assert!(
        wrong.is_empty(),
        "a holder's hand-over to a member private to a person is not answered as to nobody:\n{}",
        wrong.join("\n")
    );
}

// The rows of a member that comes to be private to a person in the seat
// it holds. No row drives the path that makes a seated member so (an
// adoption that records labels the agent's host configures): each row has
// the read of who a member is private to answer for the member by that
// read's test-only hook. That such an adoption makes the read answer so
// is read in the code, and is not shown by a run.

/// From now on the mob `mob` is read as holding its member `member`
/// private to a person, in the seat the member holds.
fn reads_private_from_now_on(mob: &MobId, member: &str) {
    crate::workgraph_admission::read_a_member_as_private_in_tests(mob, member, true);
}

/// The member `member` of the mob `mob` closes `order`, read at its
/// version, as called off, through its own service in the seat its mob
/// gives it: what the close was answered.
async fn close_called_off_by(
    host: &UnifiedRuntime,
    mob: &MobId,
    member: &str,
    order: &Value,
    key: &str,
) -> String {
    let order_id: meerkat::WorkOrderId =
        serde_json::from_value(order["id"].clone()).expect("the order's id");
    let input: WorkOrderInput = serde_json::from_value(json!({
        "kind": "close",
        "outcome": "cancelled",
        "reason": { "note": "called off" },
    }))
    .expect("a close");
    answered(
        as_seated_by_the_mob(host, mob, member)
            .await
            .order_input(
                WorkOrderInputRequest::new(
                    order_id,
                    order["version"].as_u64().expect("the order's version"),
                    input,
                ),
                WorkAdmissionKey::new(key).expect("a key"),
            )
            .await,
    )
}

/// A marked accepting member that comes to read private is offered
/// nothing. The second mob's teller may offer to the launch mob's liaison,
/// and an apply marked the liaison's seat. The liaison then reads private to a
/// person, in that seat (by the read's test-only hook: that an adoption
/// makes it so is read, not run). From then on the host answers about the
/// liaison what it answers about a declared name no member holds: no seat an
/// order can be made for, and no apply that stands. The teller's offer
/// across commits, as to such a name; no pass of the carrier offers the
/// liaison an order; and every reader that is no administrator reads what it
/// reads where no member holds the name.
#[tokio::test]
async fn a_marked_accepting_member_that_comes_to_read_private_is_offered_nothing() {
    let followed = Followed::from_the_vault("disclose = [\"title\"]").await;
    let unplaced = Followed::with_the_liaison(Liaison::NotSeated, false).await;
    let host = &followed.desk.host;
    let launch = followed.accepting.0.clone();
    let marked = answered_about(host, &launch, "liaison").await;
    assert!(
        marked.0 && marked.1.starts_with("AppliedInThisLoad"),
        "the fixture: an apply marked the seat of the liaison, and the host answers so: {marked:?}"
    );

    reads_private_from_now_on(&launch, "liaison");
    assert!(
        seat_the_mob_gives(host, &launch, "liaison").await.is_some(),
        "the fixture: the liaison sits in its seat"
    );
    let mut wrong = Vec::new();
    let private = answered_about(host, &launch, "liaison").await;
    let nobody = answered_about(&unplaced.desk.host, &unplaced.accepting.0, "liaison").await;
    if private != nobody {
        wrong.push(format!(
            "the host's answers about the member: {private:?}\n  about a declared name no member \
             holds: {nobody:?}"
        ));
    }

    let sent = followed.sent("after-the-liaison-reads-private").await;
    let sent_to_nobody = unplaced.sent("after-the-liaison-reads-private").await;
    carried(host).await;
    carried(&unplaced.desk.host).await;
    let held = orders_of(host, &launch, "liaison").await;
    if !held.is_empty() {
        wrong.push(format!(
            "an order was offered to the member that reads private: {held:?}"
        ));
    }
    let read = read_by_others(&followed, &sent).await;
    let of_nobody = read_by_others(&unplaced, &sent_to_nobody).await;
    for place in differing(&read, &of_nobody) {
        wrong.push(format!(
            "the other readers do not read what they read where no member holds the name, at \
             {place}"
        ));
    }

    unplaced.shut_down().await;
    followed.shut_down().await;
    assert!(
        wrong.is_empty(),
        "a marked accepting member that reads private is a party of the pair:\n{}",
        wrong.join("\n")
    );
}

/// An order whose holder comes to read private ends once the holder's
/// seat ended, and not before. The clerk holds an item under an order a
/// person offered it and it accepted, and then reads private to a person,
/// in its seat (by the read's test-only hook: that an adoption makes it so
/// is read, not run). It is no party of an order from then on: its close
/// of the order is refused with Core's refusal for a party the host seats
/// no more, and writes nothing, while a colleague the mob seats for
/// everyone closes its own order by the same input. The order waits for
/// the end of the seat: while the clerk sits in it, the offerer's sever
/// and the host's own are refused, each in the answer the same sever of an
/// order a colleague the mob seats for everyone holds is refused in, and
/// nothing is written. Once the clerk is retired, the offerer's sever ends
/// the order.
#[tokio::test]
async fn an_order_whose_holder_comes_to_read_private_ends_once_the_holders_seat_ended() {
    let desk = desk().await;
    let host = &desk.host;
    let mob = desk.mob_id.clone();
    desk.seat("clerk").await;
    desk.seat("intake").await;
    let order = desk
        .order_accepted_by_member(MANAGER, "clerk", "held-by-the-clerk")
        .await;
    let ordinary = desk
        .order_accepted_by_member(MANAGER, "intake", "held-by-intake")
        .await;
    let closed = close_called_off_by(host, &mob, "intake", &ordinary, "intake-closes").await;
    assert!(
        closed.contains("Committed"),
        "the fixture: a holder the mob seats for everyone closes its order by this input: {closed}"
    );
    // An order a colleague the mob seats for everyone holds, in its seat.
    desk.seat("auditor").await;
    let of_a_colleague = desk
        .order_accepted_by_member(MANAGER, "auditor", "held-by-the-auditor")
        .await;

    reads_private_from_now_on(&mob, "clerk");
    assert!(
        seat_the_mob_gives(host, &mob, "clerk").await.is_some(),
        "the fixture: the clerk sits in its seat"
    );
    let mut wrong = Vec::new();
    let close = close_called_off_by(host, &mob, "clerk", &order, "clerk-closes").await;
    if close.starts_with("refused authority_not_live") {
        if desk.order_read_by(MANAGER, &order["id"]).await != order {
            wrong.push("the refused close wrote to the order".to_string());
        }
        // The order waits for the end of the seat: each early sever is
        // answered what the same sever of the colleague's order is. Core's
        // refusal names the order and its holder: the two orders' ids and
        // the two holders' own keys read as fixed words, and everything
        // else is compared as it was read.
        let about = |answer: &Value, of_the_order: &Value, holder: &str| {
            apart_from_the_order_named(answer, &of_the_order["id"])
                .replace(member_key(&mob, holder).id.as_str(), "<the holder>")
        };
        let by_the_offerer = desk
            .ask(MANAGER, SEVER, input_on(&order, "offerer-severs-early"))
            .await;
        let by_the_host = stdio(host, SEVER, input_on(&order, "host-severs-early")).await;
        let of_the_colleagues_by_the_offerer = desk
            .ask(
                MANAGER,
                SEVER,
                input_on(&of_a_colleague, "offerer-severs-a-colleagues"),
            )
            .await;
        let of_the_colleagues_by_the_host = stdio(
            host,
            SEVER,
            input_on(&of_a_colleague, "host-severs-a-colleagues"),
        )
        .await;
        for (who, early, of_the_colleagues) in [
            (
                "the offerer",
                &by_the_offerer,
                &of_the_colleagues_by_the_offerer,
            ),
            (
                "the host's own door",
                &by_the_host,
                &of_the_colleagues_by_the_host,
            ),
        ] {
            let as_for_a_colleague = about(early, &order, "clerk")
                == about(of_the_colleagues, &of_a_colleague, "auditor");
            if early["error"]["data"]["kind"] != "order_state_mismatch" || !as_for_a_colleague {
                wrong.push(format!(
                    "{who} severs an order whose holder sits in its seat, or is refused \
                     otherwise than for a holder the mob seats for everyone: {early}\n  the \
                     colleague's order: {of_the_colleagues}"
                ));
            }
        }
        if desk.order_read_by(MANAGER, &order["id"]).await != order {
            wrong.push("a refused sever wrote to the order".to_string());
        }

        desk.retired("clerk").await;
        for _ in 0..400 {
            if seat_the_mob_gives(host, &mob, "clerk").await.is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let severed = desk
            .ask(MANAGER, SEVER, input_on(&order, "offerer-severs"))
            .await;
        let state = desk.order_read_by(MANAGER, &order["id"]).await["state"].clone();
        // Whether a retirement's end is a sever or a lapse is Core's to
        // say (it may have released the item's claim first).
        if severed["result"]["outcome"] != "committed" || (state != "severed" && state != "lapsed")
        {
            wrong.push(format!(
                "the offerer's sever does not end the order once the holder's seat ended: \
                 {severed}; the order reads {state}"
            ));
        }
    } else {
        wrong.push(format!(
            "the close by the holder that reads private is not refused as that of a party the \
             host seats no more: {close}"
        ));
    }

    desk.host.shutdown().await;
    assert!(
        wrong.is_empty(),
        "an order whose holder reads private does not wait for the end of the holder's seat:\n{}",
        wrong.join("\n")
    );
}

/// A party whose name a member hidden from the caller holds reads under
/// the fixed reference. The launch mob's liaison has an offer open to the
/// second mob's teller, and a person who may view both mobs reads the liaison
/// by its name on the half (the fixture). The liaison is retired, and a
/// member private to another person is seated under its name: the console
/// tells that person of no member under the name. The same person then
/// reads the half's offering party under the one fixed reference, by
/// neither the name nor the key, as an offer to a member hidden from its
/// caller is answered as to nobody. An administrator, from whom no member
/// is hidden, still reads the name.
#[tokio::test]
async fn a_party_whose_name_a_hidden_member_holds_reads_under_the_fixed_reference() {
    let followed = Followed::from_the_desk("disclose = [\"title\"]").await;
    let sent = followed.sent("liaison-offers-across").await;
    let name = followed.offering.1.to_string();
    let key = followed.offerer_key();
    let page = followed.page_of(ROAMER, None, FOLLOWED).await;
    let listed = orders(&page);
    assert!(
        listed.len() == 1 && strings_of(&listed[0]).contains(&name),
        "the fixture: a viewer of both mobs reads the offering member by its name: {page}"
    );

    followed.desk.retired("liaison").await;
    followed.desk.seat_private("liaison").await;

    let mut wrong = Vec::new();
    let page = followed.page_of(ROAMER, None, FOLLOWED).await;
    let listed = orders(&page);
    if listed.len() != 1 || listed[0]["id"] != sent["id"] {
        wrong.push("the follower does not list the half".to_string());
    } else {
        let shown = strings_of(&listed[0]);
        if shown.contains(&name) {
            wrong.push(format!(
                "the follower reads a party by a name a member hidden from it holds ({name})"
            ));
        }
        if listed[0].to_string().contains(key.id.as_str()) {
            wrong.push("the follower reads that party by its key".to_string());
        }
        if !shown.iter().any(|text| text == UNNAMED_PARTY) {
            wrong.push(
                "the follower does not read that party under the fixed reference".to_string(),
            );
        }
    }
    let seen = followed.page_of(ROOT, None, FOLLOWED).await;
    let by_name = orders(&seen)
        .first()
        .is_some_and(|half| strings_of(half).contains(&name));
    if !by_name {
        wrong.push(format!(
            "an administrator does not read the party by its name: {seen}"
        ));
    }

    followed.shut_down().await;
    assert!(
        wrong.is_empty(),
        "a party whose name a hidden member holds is not read under the fixed reference:\n{}\n\
         {page}",
        wrong.join("\n")
    );
}

// The rows of who reads that a member is private to a person: a viewer
// reads a member's private state only where its view shows it the member.

/// The pair [`FOLLOWED`] from the launch mob's `liaison` to a `confidant` of
/// the second mob, declared and applied by the operator, on a host of its
/// own. The second mob seats a teller; and it seats the confidant, private
/// to a person who is none of the people of the rows, where
/// `seated_private` says so, and holds no member under that name
/// otherwise.
async fn to_the_second_mobs_confidant(seated_private: bool) -> Followed {
    let desk = desk_under(access_rules()).await;
    let vault = second_mob(&desk.host, definition("console-orders-vault")).await;
    desk.seat("liaison").await;
    seated(&desk.host, &vault, "teller", BTreeMap::new()).await;
    if seated_private {
        seated(&desk.host, &vault, "confidant", private_to_someone_else()).await;
    }
    let followed = Followed {
        offering: (desk.mob_id.clone(), "liaison"),
        accepting: (vault.clone(), "confidant"),
        desk,
        vault,
    };
    followed
        .apply(&pair_declared(
            1,
            (&followed.offering.0, followed.offering.1),
            (&followed.accepting.0, followed.accepting.1),
            "",
        ))
        .await;
    followed
}

/// The host's read of its exchange as `person` reads it on the console of
/// `followed`: the answer whole, in fixed words ([`in_fixed_words`]).
async fn the_exchange_as_read_by(followed: &Followed, person: &str) -> Value {
    let read = followed.desk.ask(person, EXCHANGES_GET, json!({})).await;
    in_fixed_words(followed, &Value::Null, &read)
}

/// The row of the declared member `member` in the list `list` (`members`
/// or `offerers`) of the answer `read` of the exchange's read.
fn row_of<'a>(read: &'a Value, list: &str, member: &str) -> &'a Value {
    read["result"][list]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["member"] == member))
        .unwrap_or_else(|| panic!("the read lists {member} among its {list}: {read}"))
}

/// What is wrong with the reads of the exchange on the console of
/// `followed`, whose mob seats `member` (a row of the list `list`) private
/// to a person who is none of the people of the rows, against the reads on
/// the console of `unplaced`: the same scene, where no member holds the
/// name.
///
/// A viewer reads a member's private state only where its view shows it
/// the member. The views of two people who hold `runtime.admin` and are no
/// administrators do not: each of their reads, whole and in fixed words,
/// is the read where no member holds the name. An administrator's view
/// shows it the member, and the host's own door is shown every member:
/// each reads the member not pinned with the reason `private_member`, and
/// the administrator's whole read differs from its read where no member
/// holds the name in that one place.
async fn not_as_the_view_shows(
    followed: &Followed,
    unplaced: &Followed,
    list: &str,
    member: &str,
) -> Vec<String> {
    let mut wrong = Vec::new();
    let of_nobody = the_exchange_as_read_by(unplaced, OPERATOR).await;
    let contrast = row_of(&of_nobody, list, member);
    assert_eq!(
        (contrast["standing"].clone(), contrast["reason"].clone()),
        (json!("not_pinned"), json!("no_live_seat")),
        "the fixture: a name no member holds reads not pinned, with no live seat: {contrast}"
    );
    let by_the_operator = the_exchange_as_read_by(followed, OPERATOR).await;
    let by_the_root = the_exchange_as_read_by(followed, ROOT).await;
    let by_the_operator_again = the_exchange_as_read_by(followed, OPERATOR).await;
    let by_the_steward = the_exchange_as_read_by(followed, STEWARD).await;
    for (who, read) in [
        ("the operator", &by_the_operator),
        ("the operator, in a second read", &by_the_operator_again),
        ("the steward", &by_the_steward),
    ] {
        for place in differing(read, &of_nobody) {
            wrong.push(format!(
                "{who}, whose view does not show it the member, does not read what it reads \
                 where no member holds the name, at {place}"
            ));
        }
    }

    let row = row_of(&by_the_root, list, member);
    if row["standing"] != "not_pinned"
        || row["reason"] != "private_member"
        || !row["seat"].is_null()
    {
        wrong.push(format!(
            "an administrator, whose view shows it the member, does not read it not pinned as \
             private to a person: {row}"
        ));
    }
    let of_nobody_by_the_root = the_exchange_as_read_by(unplaced, ROOT).await;
    let apart = differing(&by_the_root, &of_nobody_by_the_root);
    if apart.len() != 1 {
        wrong.push(format!(
            "an administrator's read does not differ from its read where no member holds the \
             name in the one reason: {apart:?}"
        ));
    }
    let by_the_host = declared_row(&followed.desk.host, list, member).await;
    if by_the_host["standing"] != "not_pinned" || by_the_host["reason"] != "private_member" {
        wrong.push(format!(
            "the host's own door does not read the member not pinned as private to a person: \
             {by_the_host}"
        ));
    }
    wrong
}

/// The host's read of its exchange tells that a member is private to a
/// person only where the view shows the member. A pair names a member
/// that is seated and private to a person who is none of the people of the
/// rows: the launch mob's liaison, as the pair's accepting member and as the
/// member that may offer under it, and a confidant of a second mob of the
/// host, as the pair's accepting member. A viewer reads a member's private
/// state only where its view shows it the member: a person who holds
/// `runtime.admin` and is no administrator reads, whole and value for
/// value, what it reads on a host where no member holds the name; an
/// administrator, and the host's own door, read `private_member`
/// ([`not_as_the_view_shows`]).
#[tokio::test]
async fn the_exchange_read_tells_a_members_private_state_only_where_the_view_shows_the_member() {
    let mut wrong = Vec::new();
    for (from_the_desk, list) in [(false, "members"), (true, "offerers")] {
        let followed = Followed::with_the_liaison(Liaison::Private, from_the_desk).await;
        let unplaced = Followed::with_the_liaison(Liaison::NotSeated, from_the_desk).await;
        for line in not_as_the_view_shows(&followed, &unplaced, list, "liaison").await {
            wrong.push(format!("the launch mob's liaison among the {list}: {line}"));
        }
        unplaced.shut_down().await;
        followed.shut_down().await;
    }
    let followed = to_the_second_mobs_confidant(true).await;
    let unplaced = to_the_second_mobs_confidant(false).await;
    for line in not_as_the_view_shows(&followed, &unplaced, "members", "confidant").await {
        wrong.push(format!("a second mob's confidant: {line}"));
    }
    unplaced.shut_down().await;
    followed.shut_down().await;
    assert!(
        wrong.is_empty(),
        "the exchange's read tells a member's private state otherwise than where the view shows \
         the member:\n{}",
        wrong.join("\n")
    );
}

/// What the order door of the launch mob of `desk` answers an offer with
/// the params `params`, asked as the console asks it for the signed-in
/// `person` under the access view `view`: the door's own answer, a result
/// or an error, in JSON.
async fn offered_under_the_view(
    desk: &Desk,
    person: &str,
    view: &crate::access::AccessView,
    params: &Value,
) -> Value {
    let resolved = desk
        .host
        .resolve_mob(Some(&desk.mob_id))
        .await
        .expect("the launch mob resolves");
    let service = resolved.workgraph_service();
    let admission = resolved.workgraph_admission();
    let facts = desk.host.work_order_host_facts(resolved.mob_handle());
    let answer = crate::rpc::work_order_methods::handle_work_order_method(
        service.as_ref(),
        &admission,
        Some(facts),
        Some(desk.host.work_order_host()),
        crate::rpc::workgraph_methods::WorkgraphSurface::Console {
            authenticated_principal: Some(person),
            person: None,
            access: Some(view),
        },
        OFFER,
        params,
    )
    .await;
    match answer {
        Ok(result) => json!({ "result": result }),
        Err(error) => json!({
            "error": { "code": error.code, "message": error.message, "data": error.data },
        }),
    }
}

/// The order door tells that a member is private to a person only where
/// the caller's view shows the member. The launch mob seats a confidant,
/// private to a person who is none of the people of the rows. A viewer
/// reads a member's private state only where its view shows it the member:
/// under a view built without the member, of an administrator and of a
/// person who is none, the door answers an offer to the confidant, whole
/// and value for value, what it answers the same offer to a name no member
/// holds, which is Core's one refusal about an acceptor, and nothing is
/// written. An administrator on the console, whose view shows it the
/// member, and the host's own door are refused by what the member is.
#[tokio::test]
async fn an_offer_tells_a_members_private_state_only_where_the_callers_view_shows_the_member() {
    let desk = desk().await;
    desk.seat_private("confidant").await;
    // The rows' rules over no member: a view of it shows none.
    let without_the_member = AccessController::new(access_rules()).expect("a controller");
    let mut wrong = Vec::new();
    for person in [ROOT, MANAGER] {
        let view = without_the_member.view_for_caller(Some(person), None);
        let item = desk.item_held_by(person, "an item the caller holds").await;
        let to_the_private = offered_under_the_view(
            &desk,
            person,
            &view,
            &offer_to("confidant", &item, "to-a-member"),
        )
        .await;
        let to_nobody = offered_under_the_view(
            &desk,
            person,
            &view,
            &offer_to("ghost", &item, "to-a-member"),
        )
        .await;
        assert_eq!(
            to_nobody["error"]["data"],
            json!({"kind": "authority_not_live"}),
            "the fixture: an offer to a name no member holds is Core's one refusal about an \
             acceptor: {to_nobody}"
        );
        for place in differing(&to_the_private, &to_nobody) {
            wrong.push(format!(
                "{person}, under a view built without the member, is answered an offer to the \
                 private member apart from an offer to a name no member holds, at {place}"
            ));
        }
        if !desk.offered_by(person).await.is_empty() {
            wrong.push(format!("a refused offer of {person} wrote an order"));
        }
    }

    let of_the_root = desk
        .item_held_by(ROOT, "an item the administrator holds")
        .await;
    let params = offer_to("confidant", &of_the_root, "root-offers");
    let on_the_console = desk.ask(ROOT, OFFER, params.clone()).await;
    let on_the_hosts_door = stdio(&desk.host, OFFER, params).await;
    for (who, refused) in [
        ("an administrator on the console", &on_the_console),
        ("the host's own door", &on_the_hosts_door),
    ] {
        let data = &refused["error"]["data"];
        if refused["error"]["code"] != json!(-32602)
            || data["kind"] != "private_member_workgraph_target"
            || data["member"] != "confidant"
        {
            wrong.push(format!(
                "{who} is shown the member and is not refused an offer to it by what it is: \
                 {refused}"
            ));
        }
    }

    desk.host.shutdown().await;
    assert!(
        wrong.is_empty(),
        "the order door tells a member's private state otherwise than where the caller's view \
         shows the member:\n{}",
        wrong.join("\n")
    );
}

/// The sign-in configuration of a console whose tokens each name a person
/// (`accounts: "personal"`): a person so signed in owns the members
/// private to them. The other consoles of the rows sign in under a shared
/// secret that states no accounts, and such tokens name no person.
fn sign_in_of_persons() -> crate::runtime::RuntimeDecisionState {
    crate::console_auth_config::parse_console_auth_config(&json!({
        "shared_secret": SIGNING_SECRET,
        "email_allowlist": PEOPLE,
        "accounts": "personal",
    }))
    .expect("console sign-in configuration")
}

/// [`desk`], whose console that takes changes signs in persons
/// ([`sign_in_of_persons`]).
async fn desk_of_persons() -> Desk {
    desk_of_persons_under(access_rules()).await
}

/// [`desk_of_persons`], of a host that enforces `rules`.
async fn desk_of_persons_under(rules: AccessControlConfig) -> Desk {
    let state = tempfile::tempdir().expect("a state directory");
    let definition = definition("console-orders");
    let workgraph = crate::workgraph_wiring::scoped_workgraph_service(
        Arc::new(MemoryWorkGraphStore::new()),
        definition.id.as_str(),
    );
    let mut host = launch_over(&state, definition, Arc::new(ItemWriter), workgraph).await;
    let mob_id = host.mob_handle().mob_id().clone();
    host.set_access_controller(AccessController::new(rules).expect("the controller"));
    let console = host.build_reference_app_router(sign_in_of_persons());
    let read_only_console = host.build_reference_app_router(sign_in(true));
    Desk {
        host,
        mob_id,
        console,
        read_only_console,
        _state: state,
    }
}

/// The owner of a private member is refused an offer to it by what the
/// member is. The steward signs in as a person, and the launch mob seats a
/// confidant that is private to the steward: the steward owns it, and its
/// view shows it the member. The steward's offer to the confidant, by its
/// name and by its owner key, is refused with the WorkGraph's refusal of
/// such a member, by its kind and with the member, and writes nothing.
/// Another person, from whom the confidant is hidden, is answered what the
/// same offer to a name no member holds is answered. The steward holds
/// `runtime.admin` too: on the host's read of its exchange it reads the
/// confidant, which a pair names, not pinned with the reason
/// `private_member`. The refusal is about the member: the refused key then
/// commits to a member the mob seats for everyone.
#[tokio::test]
async fn the_owner_of_a_private_member_is_refused_an_offer_to_it_by_what_the_member_is() {
    let desk = desk_of_persons().await;
    let whoami = desk.ask(STEWARD, "meta/console/whoami", json!({})).await;
    let scope = result(&whoami)["caller_scope"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert_eq!(
        scope,
        crate::http_console::person_private_owner_key("http://127.0.0.1/meta-gateway", STEWARD),
        "the fixture: the console signs the steward in as a person, who owns the members \
         private to them: {whoami}"
    );
    let private_to_the_steward =
        BTreeMap::from([(crate::access::PRIVATE_TO_LABEL.to_string(), scope)]);
    seated(
        &desk.host,
        &desk.mob_id,
        "confidant",
        private_to_the_steward,
    )
    .await;
    desk.seat("clerk").await;
    let applied = stdio(
        &desk.host,
        EXCHANGES_APPLY,
        json!({ "declaration": declaration(1, desk.mob_id.as_str(), "confidant") }),
    )
    .await;
    assert_eq!(result(&applied)["outcome"], "applied", "{applied}");

    let mut wrong = Vec::new();
    let held = desk.item_held_by(STEWARD, "an item the owner holds").await;
    let by_its_name = offer_to("confidant", &held, "owner-offers");
    let mut by_its_key = offer_to("ghost", &held, "owner-offers-by-key");
    by_its_key["acceptor"] = json!({
        "kind": "local",
        "key": member_key(&desk.mob_id, "confidant"),
    });
    for (spelled, params) in [
        ("by its name", by_its_name),
        ("by its owner key", by_its_key),
    ] {
        let refused = desk.ask(STEWARD, OFFER, params).await;
        let data = &refused["error"]["data"];
        if refused["error"]["code"] != json!(-32602)
            || data["kind"] != "private_member_workgraph_target"
            || data["member"] != "confidant"
        {
            wrong.push(format!(
                "the owner's offer to its private member, {spelled}, is not refused by what the \
                 member is: {refused}"
            ));
        }
    }

    let of_another = desk
        .item_held_by(MANAGER, "an item another person holds")
        .await;
    let to_the_private = desk
        .ask(
            MANAGER,
            OFFER,
            offer_to("confidant", &of_another, "another-offers"),
        )
        .await;
    let to_nobody = desk
        .ask(
            MANAGER,
            OFFER,
            offer_to("ghost", &of_another, "another-offers"),
        )
        .await;
    if to_the_private != to_nobody
        || to_nobody["error"]["data"] != json!({"kind": "authority_not_live"})
    {
        wrong.push(format!(
            "another person's offer to the member hidden from it: {to_the_private}\n  to a name \
             no member holds: {to_nobody}"
        ));
    }
    if !desk.offered_by(STEWARD).await.is_empty() || !desk.offered_by(MANAGER).await.is_empty() {
        wrong.push("a refused offer wrote an order".to_string());
    }

    let read = desk.ask(STEWARD, EXCHANGES_GET, json!({})).await;
    let row = row_of(&read, "members", "confidant");
    if row["standing"] != "not_pinned" || row["reason"] != "private_member" {
        wrong.push(format!(
            "the owner does not read its private member not pinned as private to a person on the \
             exchange's read: {row}"
        ));
    }

    let to_the_clerk = desk
        .ask(STEWARD, OFFER, offer_to("clerk", &held, "owner-offers"))
        .await;
    assert_eq!(
        result(&to_the_clerk)["outcome"],
        "committed",
        "the fixture: the refused key commits to a member the mob seats for everyone: \
         {to_the_clerk}"
    );
    desk.host.shutdown().await;
    assert!(
        wrong.is_empty(),
        "the owner of a private member is not answered by what the member is:\n{}",
        wrong.join("\n")
    );
}

// More rows of who reads that a member is private to a person: the
// exchange's read asked under a view handed to it, the order door of a
// second mob, and a holder's hand-over in a second mob.

/// What the exchange's read answers on the host of `followed`, asked as a
/// console asks it under the access view `view`: the read's own answer, a
/// result or an error, whole and in fixed words ([`in_fixed_words`]).
async fn the_exchange_read_under_the_view(
    followed: &Followed,
    view: &crate::access::AccessView,
) -> Value {
    let answer = crate::rpc::work_order_exchange_methods::handle_exchange_method_for(
        followed.desk.host.work_order_host(),
        false,
        Some(view),
        EXCHANGES_GET,
        &json!({}),
    )
    .await;
    let answer = match answer {
        Ok(result) => json!({ "result": result }),
        Err(error) => json!({
            "error": { "code": error.code, "message": error.message, "data": error.data },
        }),
    };
    in_fixed_words(followed, &Value::Null, &answer)
}

/// The exchange's read, asked under a view built without the member, tells
/// nothing of a member's private state. A pair names the launch mob's
/// liaison, seated and private to a person who is none of the people of the
/// rows, as its accepting member and as the member that may offer under
/// it. A viewer reads a member's private state only where its view shows
/// it the member: under a view built without the member, of an
/// administrator and of a person who holds `runtime.admin`, the read
/// answers, whole and value for value, what it answers on a host where no
/// member holds the name. Under the view of an administrator that the
/// host's own controller gives, which holds the member and shows it, the
/// read answers `private_member`.
#[tokio::test]
async fn the_exchange_read_under_a_view_built_without_the_member_tells_no_private_state() {
    let mut wrong = Vec::new();
    for (from_the_desk, list) in [(false, "members"), (true, "offerers")] {
        let followed = Followed::with_the_liaison(Liaison::Private, from_the_desk).await;
        let unplaced = Followed::with_the_liaison(Liaison::NotSeated, from_the_desk).await;
        // The rows' rules over no member: a view of it shows none.
        let without_the_member = AccessController::new(access_rules()).expect("a controller");
        for person in [ROOT, OPERATOR] {
            let view = without_the_member.view_for_caller(Some(person), None);
            let read = the_exchange_read_under_the_view(&followed, &view).await;
            let of_nobody = the_exchange_read_under_the_view(&unplaced, &view).await;
            let contrast = row_of(&of_nobody, list, "liaison");
            assert_eq!(
                (contrast["standing"].clone(), contrast["reason"].clone()),
                (json!("not_pinned"), json!("no_live_seat")),
                "the fixture: a name no member holds reads not pinned, with no live seat: \
                 {contrast}"
            );
            for place in differing(&read, &of_nobody) {
                wrong.push(format!(
                    "the liaison among the {list}: {person}, under a view built without the member, \
                     does not read what it reads where no member holds the name, at {place}"
                ));
            }
        }

        // The view of an administrator that the host's own controller
        // gives: it holds the member and shows it.
        let on_the_console = followed.desk.ask(ROOT, EXCHANGES_GET, json!({})).await;
        assert_eq!(
            row_of(&on_the_console, list, "liaison")["reason"],
            "private_member",
            "the fixture: the console shows an administrator the member: {on_the_console}"
        );
        let shown = followed
            .desk
            .host
            .access_controller()
            .expect("the host's controller")
            .view_for_caller(Some(ROOT), None);
        let read = the_exchange_read_under_the_view(&followed, &shown).await;
        let row = row_of(&read, list, "liaison");
        if row["standing"] != "not_pinned" || row["reason"] != "private_member" {
            wrong.push(format!(
                "the liaison among the {list}: under a view that holds and shows the member the read \
                 does not answer it not pinned as private to a person: {row}"
            ));
        }
        unplaced.shut_down().await;
        followed.shut_down().await;
    }
    assert!(
        wrong.is_empty(),
        "the exchange's read under a handed view tells a member's private state otherwise than \
         where the view shows the member:\n{}",
        wrong.join("\n")
    );
}

/// The mob of the launch of `followed` cannot answer for its `liaison` from
/// now on (`answers` false), or answers again: the fixture is checked by
/// the one read of whether a member is private to a person.
async fn the_launch_mob_answers_for_the_liaison(followed: &Followed, answers: bool) {
    let mob = followed.desk.host.mob_handle();
    crate::workgraph_admission::fail_the_read_of_a_member_in_tests(&mob, "liaison", !answers);
    let read = crate::workgraph_admission::member_private_to_a_person(&mob, "liaison").await;
    assert_eq!(
        read.is_ok(),
        answers,
        "the fixture: whether the launch mob answers for the liaison: {read:?}"
    );
}

/// The exchange's read, asked under a view built without the member, tells
/// nothing of a read that failed. A pair names the launch mob's liaison,
/// seated and private to a person who is none of the people of the rows,
/// and the liaison's mob cannot answer for it at the read. A viewer reads a
/// member's private state only where its view shows it the member: under a
/// view built without the member, of an administrator and of a person who
/// holds `runtime.admin`, the read answers, whole and value for value,
/// what it answers on a host where no member holds the name.
#[tokio::test]
async fn the_exchange_read_under_a_view_built_without_the_member_tells_nothing_of_a_failed_read() {
    let mut wrong = Vec::new();
    for (from_the_desk, list) in [(false, "members"), (true, "offerers")] {
        let followed = Followed::with_the_liaison(Liaison::Private, from_the_desk).await;
        let unplaced = Followed::with_the_liaison(Liaison::NotSeated, from_the_desk).await;
        the_launch_mob_answers_for_the_liaison(&followed, false).await;
        the_launch_mob_answers_for_the_liaison(&unplaced, false).await;
        // The rows' rules over no member: a view of it shows none.
        let without_the_member = AccessController::new(access_rules()).expect("a controller");
        for person in [ROOT, OPERATOR] {
            let view = without_the_member.view_for_caller(Some(person), None);
            let read = the_exchange_read_under_the_view(&followed, &view).await;
            let of_nobody = the_exchange_read_under_the_view(&unplaced, &view).await;
            let contrast = row_of(&of_nobody, list, "liaison");
            assert_eq!(
                (contrast["standing"].clone(), contrast["reason"].clone()),
                (json!("not_pinned"), json!("no_live_seat")),
                "the fixture: a name no member holds reads not pinned, with no live seat: \
                 {contrast}"
            );
            for place in differing(&read, &of_nobody) {
                wrong.push(format!(
                    "the liaison among the {list}: {person}, under a view built without the member, \
                     does not read what it reads where no member holds the name, at {place}"
                ));
            }
        }
        the_launch_mob_answers_for_the_liaison(&followed, true).await;
        the_launch_mob_answers_for_the_liaison(&unplaced, true).await;
        unplaced.shut_down().await;
        followed.shut_down().await;
    }
    assert!(
        wrong.is_empty(),
        "the exchange's read under a handed view tells of a read that failed otherwise than where \
         the view shows the member:\n{}",
        wrong.join("\n")
    );
}

/// What is wrong where the exchange's reads `read` and `of_nobody`, each
/// whole and in fixed words, are not the same in the scene `scene` of the
/// list `list`.
fn not_the_same(scene: &str, list: &str, read: &Value, of_nobody: &Value) -> Vec<String> {
    if read == of_nobody {
        return Vec::new();
    }
    differing(read, of_nobody)
        .into_iter()
        .map(|place| {
            format!("the liaison among the {list}, {scene}: the two reads differ at {place}")
        })
        .collect()
}

/// The kind of the state of each pair of the exchange of `followed`, as the
/// host's own door reads it.
async fn pair_states(followed: &Followed) -> Vec<Value> {
    let read = stdio(&followed.desk.host, EXCHANGES_GET, json!({})).await;
    result(&read)["pairs"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|pair| pair["state"]["kind"].clone())
        .collect()
}

/// A member this caller is not shown. The exchange's read answers the
/// caller the same, whole and value for value, as on a host where no member
/// holds the name, in each of four scenes: the pair applied; the member's
/// mob unable to answer for it at the read; the pair's row withdrawn; the
/// withdrawn row settled. While the table stands as it was applied, the
/// caller's read is also the same before and after the member's mob stops
/// answering for it.
#[tokio::test]
async fn the_exchange_read_of_a_caller_not_shown_a_member_is_the_same_whatever_becomes_of_it() {
    let mut wrong = Vec::new();
    for (from_the_desk, list) in [(false, "members"), (true, "offerers")] {
        let followed = Followed::with_the_liaison(Liaison::Private, from_the_desk).await;
        let unplaced = Followed::with_the_liaison(Liaison::NotSeated, from_the_desk).await;
        let controller = AccessController::new(access_rules()).expect("a controller");
        let view = controller.view_for_caller(Some(OPERATOR), None);

        // The pair applied.
        let applied = the_exchange_read_under_the_view(&followed, &view).await;
        let of_nobody = the_exchange_read_under_the_view(&unplaced, &view).await;
        wrong.extend(not_the_same("the pair applied", list, &applied, &of_nobody));

        // The member's mob cannot answer for it at the read.
        the_launch_mob_answers_for_the_liaison(&followed, false).await;
        the_launch_mob_answers_for_the_liaison(&unplaced, false).await;
        let unread = the_exchange_read_under_the_view(&followed, &view).await;
        let of_nobody = the_exchange_read_under_the_view(&unplaced, &view).await;
        the_launch_mob_answers_for_the_liaison(&followed, true).await;
        the_launch_mob_answers_for_the_liaison(&unplaced, true).await;
        wrong.extend(not_the_same(
            "its mob unable to answer for it",
            list,
            &unread,
            &of_nobody,
        ));
        wrong.extend(not_the_same(
            "before and after its mob stops answering for it",
            list,
            &applied,
            &unread,
        ));

        // The pair's row withdrawn. The carrier is held, so that the row
        // stands withdrawn at the read.
        for host in [&followed, &unplaced] {
            host.desk.host.work_order_host().hold_the_carrier(true);
            host.apply("[work_order_exchange]\nrevision = 2\n").await;
            assert_eq!(
                pair_states(host).await,
                vec![json!("withdrawn")],
                "the fixture: the pair's row stands withdrawn"
            );
        }
        let withdrawn = the_exchange_read_under_the_view(&followed, &view).await;
        let of_nobody = the_exchange_read_under_the_view(&unplaced, &view).await;
        wrong.extend(not_the_same(
            "the pair's row withdrawn",
            list,
            &withdrawn,
            &of_nobody,
        ));

        // The withdrawn row settled: no order stands under it on either
        // host, and the carrier's next passes settle it.
        for host in [&followed, &unplaced] {
            host.desk.host.work_order_host().hold_the_carrier(false);
            carried(&host.desk.host).await;
            assert_eq!(
                pair_states(host).await,
                Vec::<Value>::new(),
                "the fixture: the withdrawn row is settled"
            );
        }
        let settled = the_exchange_read_under_the_view(&followed, &view).await;
        let of_nobody = the_exchange_read_under_the_view(&unplaced, &view).await;
        wrong.extend(not_the_same(
            "the withdrawn row settled",
            list,
            &settled,
            &of_nobody,
        ));

        unplaced.shut_down().await;
        followed.shut_down().await;
    }
    assert!(
        wrong.is_empty(),
        "the exchange's read of a caller that is not shown a member:\n{}",
        wrong.join("\n")
    );
}

/// Under a view that shows the member, the exchange's read says that the
/// member's seat could not be read. The pair and the liaison are those of the
/// row above, and the liaison's mob cannot answer for it at the read. A
/// viewer reads a member's private state only where its view shows it the
/// member: under the view of an administrator that the host's own
/// controller gives, which holds the member and shows it, the read answers
/// the liaison as not known, with the reason that its seat is not known and
/// with no seat, and once the mob answers it reads the liaison private to a
/// person again. No member of either read stands as pending.
#[tokio::test]
async fn the_exchange_read_under_a_view_that_shows_the_member_says_its_seat_could_not_be_read() {
    let mut wrong = Vec::new();
    for (from_the_desk, list) in [(false, "members"), (true, "offerers")] {
        let followed = Followed::with_the_liaison(Liaison::Private, from_the_desk).await;
        // The view of an administrator that the host's own controller
        // gives, taken as the row above takes it: after an administrator
        // read the exchange on the console. The fixture is checked on the
        // view itself: it holds the member and does not hide it.
        let on_the_console = followed.desk.ask(ROOT, EXCHANGES_GET, json!({})).await;
        assert_eq!(
            row_of(&on_the_console, list, "liaison")["reason"],
            "private_member",
            "the fixture: the console shows an administrator the member: {on_the_console}"
        );
        let shown = followed
            .desk
            .host
            .access_controller()
            .expect("the host's controller")
            .view_for_caller(Some(ROOT), None);
        let of_the_launch_mob = shown.in_mob(&followed.desk.mob_id);
        assert!(
            of_the_launch_mob.knows_own_agent("liaison")
                && !of_the_launch_mob.hides_agent("liaison"),
            "the fixture: the view the row took holds the member and shows it"
        );

        the_launch_mob_answers_for_the_liaison(&followed, false).await;
        let unread = the_exchange_read_under_the_view(&followed, &shown).await;
        the_launch_mob_answers_for_the_liaison(&followed, true).await;
        let read = the_exchange_read_under_the_view(&followed, &shown).await;
        for (when, read, standing, reason) in [
            (
                "while its mob cannot answer",
                &unread,
                "not_known",
                "seat_not_known",
            ),
            (
                "once its mob answers",
                &read,
                "not_pinned",
                "private_member",
            ),
        ] {
            let row = row_of(read, list, "liaison");
            if row["standing"] != standing || row["reason"] != reason || !row["seat"].is_null() {
                wrong.push(format!(
                    "the liaison among the {list}, {when}: under a view that holds and shows the \
                     member the read does not answer it {standing} with the reason {reason} and \
                     no seat: {row}"
                ));
            }
            for of in ["members", "offerers"] {
                for other in read["result"][of].as_array().into_iter().flatten() {
                    if other["standing"] == "pending" || other["reason"] == "apply_pending" {
                        wrong.push(format!(
                            "the {of} of the read, {when}: a member stands as pending: {other}"
                        ));
                    }
                }
            }
        }
        followed.shut_down().await;
    }
    assert!(
        wrong.is_empty(),
        "the exchange's read under a view that shows the member:\n{}",
        wrong.join("\n")
    );
}

/// While an apply is inside its record's write, an offer is answered alike
/// for a member hidden from the caller and for a name no member holds. The
/// launch mob seats a confidant that is private to the steward, and an
/// apply that newly names the confidant and the name "ghost", which no
/// member holds, is inside its write (a real apply of the exchange, held
/// inside its record's write). Another person, from whom the confidant is hidden,
/// offers to each under one key: the two answers are the same, whole, so
/// the answer tells nothing of which name a member holds. Once an
/// operator's apply that names both has answered, the two offers are
/// answered alike again, with Core's one refusal about an acceptor.
/// Nothing is written.
#[tokio::test]
async fn an_offer_while_an_apply_writes_its_record_is_alike_for_a_hidden_member_and_a_free_name() {
    let desk = desk_of_persons().await;
    let mob = desk.mob_id.as_str();
    let whoami = desk.ask(STEWARD, "meta/console/whoami", json!({})).await;
    let scope = result(&whoami)["caller_scope"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert_eq!(
        scope,
        crate::http_console::person_private_owner_key("http://127.0.0.1/meta-gateway", STEWARD),
        "the fixture: the console signs the steward in as a person, who owns the members \
         private to them: {whoami}"
    );
    let private_to_the_steward =
        BTreeMap::from([(crate::access::PRIVATE_TO_LABEL.to_string(), scope)]);
    seated(
        &desk.host,
        &desk.mob_id,
        "confidant",
        private_to_the_steward,
    )
    .await;
    let exchange = desk
        .host
        .work_order_host()
        .exchange()
        .await
        .expect("the exchange");
    let held = desk
        .item_held_by(MANAGER, "an item another person holds")
        .await;
    let offer = |name: &str| offer_to(name, &held, "another-offers");

    // A real apply of the declaration that names both, held inside its
    // record's write. The carrier is held, so that no pass has the
    // exchange apply that declaration again before the operator does.
    desk.host.work_order_host().hold_the_carrier(true);
    let declared = format!(
        "{}\n[[work_order_exchange.pair]]\nid = \"desk-to-ghost\"\nofferer_mob = \"front-desk\"\n\
         offerer_members = [\"liaison\"]\nacceptor_mob = \"{mob}\"\nacceptor_member = \"ghost\"\n",
        declaration(1, mob, "confidant")
    );
    let writing = crate::work_order_exchange::ApplyHeldInItsWrite::begun(
        &exchange,
        crate::work_order_exchange::ExchangeDeclaration::from_toml(&declared)
            .expect("a declaration"),
    )
    .await
    .expect("the apply reaches its record's write");
    let hidden_at_the_write = desk.ask(MANAGER, OFFER, offer("confidant")).await;
    let nobody_at_the_write = desk.ask(MANAGER, OFFER, offer("ghost")).await;

    // That write ends with an outcome that is not known and wrote nothing.
    // The operator's apply names both: it reads the record.
    let ended = writing.ended().await;
    assert!(
        matches!(
            ended,
            Some(Err(
                crate::work_order_exchange::ExchangeApplyError::OutcomeNotKnown { .. }
            ))
        ),
        "the held apply ended as {ended:?}"
    );
    let applied = stdio(
        &desk.host,
        EXCHANGES_APPLY,
        json!({ "declaration": declared }),
    )
    .await;
    assert_eq!(result(&applied)["outcome"], "applied", "{applied}");
    let hidden_applied = desk.ask(MANAGER, OFFER, offer("confidant")).await;
    let nobody_applied = desk.ask(MANAGER, OFFER, offer("ghost")).await;

    let mut wrong = Vec::new();
    if hidden_at_the_write != nobody_at_the_write || nobody_at_the_write.get("error").is_none() {
        wrong.push(format!(
            "while the apply writes, the offer to the member hidden from the caller: \
             {hidden_at_the_write}\n  to a name no member holds: {nobody_at_the_write}"
        ));
    }
    if hidden_applied != nobody_applied
        || nobody_applied["error"]["data"] != json!({"kind": "authority_not_live"})
    {
        wrong.push(format!(
            "once the apply has answered, the offer to the member hidden from the caller: \
             {hidden_applied}\n  to a name no member holds: {nobody_applied}"
        ));
    }
    if !desk.offered_by(MANAGER).await.is_empty() {
        wrong.push("a refused offer wrote an order".to_string());
    }
    desk.host.shutdown().await;
    assert!(
        wrong.is_empty(),
        "an offer made while an apply writes its record is not answered alike for every name:\n{}",
        wrong.join("\n")
    );
}

/// What the host's own read of its exchange says the carrier left not
/// carried under the pair of `followed`, each entry without its order's
/// id: the id differs from one host of a row to the next.
async fn left_not_carried(followed: &Followed) -> Vec<Value> {
    let read = stdio(&followed.desk.host, EXCHANGES_GET, json!({})).await;
    result(&read)["pairs"][0]["not_carried"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|mut fact| {
            if let Some(fact) = fact.as_object_mut() {
                fact.remove("order_id");
            }
            fact
        })
        .collect()
}

/// An offer across that is not carried reads alike whatever the accepting
/// name is: a member private to a person, a declared name no member
/// holds, and a seated member no apply reached in this load. The second
/// mob's teller offers to the launch mob's liaison in each of the three. The
/// host's own read says the same of each: the order is not carried, Core
/// refused it, with Core's one refusal about an acceptor. A person who
/// reads the exchange on the console came with an access view and is told
/// nothing of it, whatever the person's roles: the read is the one from
/// before the offer. A person who follows the pair reads of each that the
/// order is not yet carried, and no cause; a person who follows nothing is
/// told nothing of it. And between the member private to a person and the
/// name no member holds, every reader that is no administrator reads the
/// same, whole.
#[tokio::test]
async fn an_offer_not_carried_reads_alike_whatever_the_accepting_name_is() {
    let private = Followed::with_the_liaison(Liaison::Private, false).await;
    let unplaced = Followed::with_the_liaison(Liaison::NotSeated, false).await;
    let unapplied = Followed::from_the_vault("disclose = [\"title\"]").await;
    // The launch mob is loaded again: no apply stands for its liaison.
    unapplied
        .desk
        .host
        .work_order_host()
        .exchange()
        .await
        .expect("the exchange")
        .mob_loaded(unapplied.desk.mob_id.as_str());

    let mut wrong = Vec::new();
    let mut halves = Vec::new();
    for (which, scene) in [
        ("a member private to a person", &private),
        ("a declared name no member holds", &unplaced),
        ("a seated member no apply reached", &unapplied),
    ] {
        // What a person with `runtime.admin` reads of the exchange on the
        // console, before any offer.
        let mut before = Vec::new();
        for person in [ROOT, OPERATOR] {
            before.push(scene.desk.ask(person, EXCHANGES_GET, json!({})).await);
        }
        // Before any offer the host's own read holds no `not_carried`.
        let own = stdio(&scene.desk.host, EXCHANGES_GET, json!({})).await;
        if own.to_string().contains("not_carried") {
            wrong.push(format!(
                "{which}: before any offer the host's own read holds `not_carried`: {own}"
            ));
        }
        let sent = scene.sent("offer-not-carried").await;
        carried(&scene.desk.host).await;
        // A caller that came with an access view is not told what is not
        // carried, whatever its roles: its read of the exchange is the
        // read it had before the offer.
        for (person, before) in [ROOT, OPERATOR].into_iter().zip(before) {
            let after = scene.desk.ask(person, EXCHANGES_GET, json!({})).await;
            if after != before || after.to_string().contains("not_carried") {
                wrong.push(format!(
                    "{which}: {person} reads the exchange on the console otherwise than before \
                     the offer, or is told what is not carried: {after}"
                ));
            }
        }
        let door = scene.offering_door();
        let left = left_not_carried(scene).await;
        if left
            != vec![json!({
                "direction": "offer",
                "cause": "refused",
                "order_refusal": "authority_not_live",
            })]
        {
            wrong.push(format!(
                "{which}: the operator's read of what is not carried: {left:?}"
            ));
        }
        let page = scene.page_of(ROAMER, door, FOLLOWED).await;
        let read = scene.read_of(ROAMER, door, &sent["id"], FOLLOWED).await;
        if result(&page)["not_yet_carried"] != json!([sent["id"]])
            || result(&read)["not_yet_carried"] != json!(true)
        {
            wrong.push(format!(
                "{which}: a follower is not told that the order is not yet carried: {page}\n  \
                 {read}"
            ));
        }
        let unfollowed = scene.page_of(NOBODY, door, FOLLOWED).await;
        for told in [&page, &read, &unfollowed] {
            let text = told.to_string();
            if text.contains("\"cause\"")
                || text.contains("\"order_refusal\"")
                || text.contains("authority_not_")
            {
                wrong.push(format!("{which}: a reader is told a cause: {told}"));
            }
        }
        if unfollowed.to_string().contains("not_yet_carried") {
            wrong.push(format!(
                "{which}: a person who follows nothing is told of an order not carried: \
                 {unfollowed}"
            ));
        }
        halves.push(sent);
    }

    let of_the_private = read_by_others(&private, &halves[0]).await;
    let of_nobody = read_by_others(&unplaced, &halves[1]).await;
    for place in differing(&of_the_private, &of_nobody) {
        wrong.push(format!(
            "the other readers do not read of the member private to a person what they read \
             where no member holds the name, at {place}"
        ));
    }

    unapplied.shut_down().await;
    unplaced.shut_down().await;
    private.shut_down().await;
    assert!(
        wrong.is_empty(),
        "an offer that is not carried does not read alike for every accepting name:\n{}",
        wrong.join("\n")
    );
}

/// An operator who does not follow a pair reads nothing more of an order
/// by naming the pair. The launch mob's liaison offers across to a member of
/// the second mob that no apply reached in this load, so the host's
/// carrier leaves the offer not carried. A person who holds `runtime.admin`
/// and `workgraph.view` by rules that name no mob may not address the
/// second mob: an operator of the host, who reads one order by its id
/// whole, and no follower of the pair. That person's read of the sending
/// half by its id at the launch mob's door is one answer with the pair
/// named and without it: it holds `carried` as `not_yet`, which an operator
/// reads of an order as its offerer does, and no `not_yet_carried`, which
/// a console caller is told only where the door marked it as an observer
/// of the pair.
/// The same person's list under the pair is the empty list. A person who
/// follows the pair reads `not_yet_carried` on the list under the pair and
/// on the read of the order with the pair.
#[tokio::test]
async fn an_operator_who_does_not_follow_a_pair_reads_no_not_yet_carried_by_naming_it() {
    let followed = Followed::from_the_desk("disclose = [\"title\"]").await;
    // The second mob is loaded again: no apply stands for its teller, so
    // the carrier's offer to it is refused and the sending half waits.
    followed
        .desk
        .host
        .work_order_host()
        .exchange()
        .await
        .expect("the exchange")
        .mob_loaded(followed.vault.as_str());
    let sent = followed.sent("liaison-offers-across").await;
    carried(&followed.desk.host).await;
    assert!(
        !left_not_carried(&followed).await.is_empty(),
        "the fixture: the host's own read of the exchange says the offer is not carried"
    );

    let mut wrong = Vec::new();
    // An operator who may not address the second mob.
    let plain = followed
        .desk
        .ask(STEWARD, GET, json!({ "order_id": sent["id"] }))
        .await;
    let named = followed.read_of(STEWARD, None, &sent["id"], FOLLOWED).await;
    if plain["result"]["id"] != sent["id"] || plain["result"]["carried"] != json!("not_yet") {
        wrong.push(format!(
            "the operator's read by id is not the order, with its offer not yet carried: {plain}"
        ));
    }
    if named != plain {
        wrong.push(format!(
            "the operator's read by id with the pair named is not its read without the pair: \
             {named}\n  without the pair: {plain}"
        ));
    }
    if named.to_string().contains("not_yet_carried") {
        wrong.push(format!(
            "an operator who does not follow the pair is told `not_yet_carried` by naming it: \
             {named}"
        ));
    }
    let page = followed.page_of(STEWARD, None, FOLLOWED).await;
    if page["result"] != no_orders() {
        wrong.push(format!(
            "an operator who does not follow the pair lists something under it: {page}"
        ));
    }

    // A person who follows the pair.
    let page = followed.page_of(ROAMER, None, FOLLOWED).await;
    let read = followed.read_of(ROAMER, None, &sent["id"], FOLLOWED).await;
    if page["result"]["not_yet_carried"] != json!([sent["id"]])
        || read["result"]["not_yet_carried"] != json!(true)
    {
        wrong.push(format!(
            "a follower is not told that the order is not yet carried: {page}\n  {read}"
        ));
    }

    followed.shut_down().await;
    assert!(
        wrong.is_empty(),
        "what a read that names a pair says of an order not yet carried:\n{}",
        wrong.join("\n")
    );
}

/// What a holder states on its completed closure reaches a follower of
/// the pair and an operator of the host, each in its own form. The launch
/// mob's liaison offers across. The second mob's teller accepts, adds
/// evidence to the item and closes the order completed, with a result text
/// and a reason that states a note, and the closure comes back to the
/// liaison's half. A person who follows the pair and is no operator reads
/// that half with the pair named, by its id and on the list under the
/// pair, as the other side is told it: closed, completed, the holder's
/// result text whole, the holder's note on the closing step, no evidence
/// at all, and the offering member as the pair names it, by no key and no
/// seat of its own. A person who is an operator of the host and does not
/// follow the pair reads the order by its id whole, with the pair named as
/// without it: the result text, the note, the offering member by its own
/// key, and the evidence as the liaison's half holds it, which is one digest
/// of what the other mob holds. Neither reads the evidence's id or its
/// content, which stay in the other mob. The teller and the liaison act
/// through their mobs' services in the seats they hold; every read of the
/// two persons goes through the console.
#[tokio::test]
async fn a_completed_closure_across_reads_reduced_to_a_follower_and_whole_to_an_operator() {
    const RESULT: &str = "counted twice; both counts agree with the ledger";
    const NOTE: &str = "the second count is the one that stands";
    const EVIDENCE: &str = "the vault holds what the ledger says";
    let followed = Followed::from_the_desk("disclose = [\"title\"]").await;
    let host = &followed.desk.host;
    let sent = followed.sent("liaison-offers-across").await;
    let liaison = followed.offerer_key();
    let seat_of_the_liaison = sent["offerer"]["seat"]["mob_incarnation"]
        .as_str()
        .expect("the fixture: the liaison's own read of its half holds the liaison's seat")
        .to_string();
    let received = followed.received().await;
    let teller = as_member_of(host, &followed.vault, "teller").await;

    // The teller accepts, and the accept comes back to the liaison's half.
    let accepted = teller
        .order_input(
            WorkOrderInputRequest::new(
                received.id.clone(),
                received.version,
                WorkOrderInput::accept(),
            ),
            WorkAdmissionKey::new("teller-accepts").expect("a key"),
        )
        .await
        .expect("the teller accepts");
    assert!(
        matches!(accepted, meerkat::WorkOrderOutcome::Committed { .. }),
        "{accepted:?}"
    );
    carried(host).await;
    assert_eq!(
        followed.own_half(&sent["id"]).await.state,
        meerkat::WorkOrderState::Accepted,
        "the fixture: the accept came back to the liaison's half"
    );

    // The teller adds evidence to the item its accept created, and closes
    // the order completed with a result text and a note.
    let held = teller
        .get_order(&received.id)
        .await
        .expect("the teller reads the half it holds");
    let meerkat::WorkOrderSubject::Item { item_id, .. } = &held.subject else {
        panic!("the accepted receiving half names the item it created: {held:?}");
    };
    let item = stdio(
        host,
        "meta/workgraph/get",
        naming(json!({ "id": item_id }), Some(&followed.vault)),
    )
    .await;
    let evidence: meerkat::WorkEvidenceRef =
        serde_json::from_value(json!({ "kind": "report", "id": "count-1", "summary": EVIDENCE }))
            .expect("the evidence");
    teller
        .add_evidence(meerkat::AddEvidenceRequest {
            id: item_id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: result(&item)["item"]["revision"]
                .as_u64()
                .expect("the item's revision"),
            evidence,
        })
        .await
        .expect("the teller adds evidence to the item");
    let closed = teller
        .order_input(
            WorkOrderInputRequest::new(
                held.id.clone(),
                held.version,
                WorkOrderInput::close_with(
                    meerkat::WorkOrderCloseOutcome::Completed,
                    vec![meerkat::WorkOrderEvidenceRef::item("count-1")],
                    Some(meerkat::WorkOrderReason::default().with_note(NOTE)),
                    Some(RESULT.to_string()),
                ),
            ),
            WorkAdmissionKey::new("teller-closes").expect("a key"),
        )
        .await
        .expect("the teller closes the order completed");
    assert!(
        matches!(closed, meerkat::WorkOrderOutcome::Committed { .. }),
        "{closed:?}"
    );
    carried(host).await;
    assert_eq!(
        followed.own_half(&sent["id"]).await.state,
        meerkat::WorkOrderState::Closed,
        "the fixture: the closure came back to the liaison's half"
    );

    // The note of the step an order took last, as a read shows it.
    let last_note = |order: &Value| {
        order["decisions"]
            .as_array()
            .and_then(|steps| steps.last())
            .map_or(Value::Null, |step| step["reason"]["note"].clone())
    };
    let mut wrong = Vec::new();

    // A person who follows the pair and is no operator.
    let read = followed.read_of(ROAMER, None, &sent["id"], FOLLOWED).await;
    let shown = &read["result"];
    let text = shown.to_string();
    if shown["id"] != sent["id"]
        || shown["state"] != "closed"
        || shown["closure"]["outcome"] != "completed"
    {
        wrong.push(format!(
            "a follower does not read the order closed, completed: {read}"
        ));
    }
    if shown["closure"]["result"] != RESULT {
        wrong.push(format!(
            "a follower does not read the holder's result text, whole: {read}"
        ));
    }
    if last_note(shown) != NOTE {
        wrong.push(format!(
            "a follower does not read the holder's note on the closing step: {read}"
        ));
    }
    if shown["closure"].get("evidence").is_some()
        || text.contains("counterpart_digest")
        || text.contains("sha256:")
        || text.contains("count-1")
        || text.contains(EVIDENCE)
    {
        wrong.push(format!("a follower reads evidence of the closure: {read}"));
    }
    if shown["offerer"]["kind"] != "counterpart"
        || shown["offerer"].get("key").is_some()
        || shown["offerer"].get("seat").is_some()
        || text.contains(liaison.id.as_str())
        || text.contains(&seat_of_the_liaison)
    {
        wrong.push(format!(
            "a follower reads the offering member by a key or a seat of its own: {read}"
        ));
    }
    let page = followed.page_of(ROAMER, None, FOLLOWED).await;
    if page["result"]["orders"] != json!([shown]) {
        wrong.push(format!(
            "a follower's list under the pair does not hold the same read of the order: {page}"
        ));
    }

    // A person who is an operator of the host and does not follow the pair.
    let plain = followed
        .desk
        .ask(STEWARD, GET, json!({ "order_id": sent["id"] }))
        .await;
    let whole = &plain["result"];
    let text = whole.to_string();
    if whole["id"] != sent["id"]
        || whole["state"] != "closed"
        || whole["closure"]["outcome"] != "completed"
    {
        wrong.push(format!(
            "an operator does not read the order closed, completed: {plain}"
        ));
    }
    if whole["closure"]["result"] != RESULT {
        wrong.push(format!(
            "an operator does not read the holder's result text, whole: {plain}"
        ));
    }
    if last_note(whole) != NOTE {
        wrong.push(format!(
            "an operator does not read the holder's note on the closing step: {plain}"
        ));
    }
    let digests = whole["closure"]["evidence"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if digests.len() != 1
        || digests[0]["kind"] != "counterpart_digest"
        || !digests[0]["digest"]
            .as_str()
            .is_some_and(|digest| digest.starts_with("sha256:"))
    {
        wrong.push(format!(
            "an operator does not read the one digest of the evidence the half holds: {plain}"
        ));
    }
    if text.contains("count-1") || text.contains(EVIDENCE) {
        wrong.push(format!(
            "an operator reads the evidence's id or its content: {plain}"
        ));
    }
    if whole["offerer"]["kind"] != "local" || !text.contains(liaison.id.as_str()) {
        wrong.push(format!(
            "an operator does not read the offering member by its own key: {plain}"
        ));
    }
    let named = followed.read_of(STEWARD, None, &sent["id"], FOLLOWED).await;
    if named != plain {
        wrong.push(format!(
            "the operator's read by id with the pair named is not its read without the pair: \
             {named}\n  without the pair: {plain}"
        ));
    }
    let page = followed.page_of(STEWARD, None, FOLLOWED).await;
    if page["result"] != no_orders() {
        wrong.push(format!(
            "an operator who does not follow the pair lists something under it: {page}"
        ));
    }

    followed.shut_down().await;
    assert!(
        wrong.is_empty(),
        "what a follower and an operator read of a completed closure across:\n{}",
        wrong.join("\n")
    );
}

/// An offer to a member private to a person at the door of a second mob of
/// the host is answered as at the launch mob's door. The second mob seats
/// a teller, and a confidant that is private to a person who may address
/// that mob (the roamer, signed in as a person). A viewer reads a member's
/// private state only where its view shows it the member: the member's
/// owner and an administrator are refused an offer to it at that mob's
/// door with the WorkGraph's refusal of such a member, by its kind and
/// with the member; a person who may address that mob and from whom the
/// member is hidden is answered what the same offer to a name no member
/// holds is answered there, which is Core's one refusal about an acceptor.
/// Nothing is written. The refusals are about the member: each refused key
/// then commits to the teller.
#[tokio::test]
async fn an_offer_to_a_private_member_of_a_second_mob_is_answered_as_at_the_launch_mobs_door() {
    let mut rules = access_rules();
    rules.rules.push(
        serde_json::from_value(json!({
            "id": "colleagues-abroad",
            "subjects": [COLLEAGUE],
            "actions": ["agent.view"],
            "mobs": ["*"],
        }))
        .expect("the rule that gives a colleague the address of every mob"),
    );
    let desk = desk_of_persons_under(rules).await;
    let vault = second_mob(&desk.host, definition("console-orders-vault")).await;
    let there = |params: Value| naming(params, Some(&vault));
    let whoami = desk.ask(ROAMER, "meta/console/whoami", json!({})).await;
    let scope = result(&whoami)["caller_scope"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert_eq!(
        scope,
        crate::http_console::person_private_owner_key("http://127.0.0.1/meta-gateway", ROAMER),
        "the fixture: the console signs the roamer in as a person, who owns the members private \
         to them: {whoami}"
    );
    let private_to_the_roamer =
        BTreeMap::from([(crate::access::PRIVATE_TO_LABEL.to_string(), scope)]);
    seated(&desk.host, &vault, "confidant", private_to_the_roamer).await;
    seated(&desk.host, &vault, "teller", BTreeMap::new()).await;

    let mut wrong = Vec::new();
    let mut refused_keys = Vec::new();
    for (who, person, key) in [
        ("the member's owner", ROAMER, "owner-offers"),
        ("an administrator", ROOT, "root-offers"),
    ] {
        let item = desk
            .item_held_in(person, Some(&vault), &format!("an item for {key}"))
            .await;
        let refused = desk
            .ask(person, OFFER, there(offer_to("confidant", &item, key)))
            .await;
        let data = &refused["error"]["data"];
        if refused["error"]["code"] != json!(-32602)
            || data["kind"] != "private_member_workgraph_target"
            || data["member"] != "confidant"
        {
            wrong.push(format!(
                "{who} is shown the member at the second mob's door and is not refused an offer \
                 to it by what it is: {refused}"
            ));
        }
        refused_keys.push((person, item, key));
    }

    let of_a_colleague = desk
        .item_held_in(COLLEAGUE, Some(&vault), "an item a colleague holds there")
        .await;
    let to_the_private = desk
        .ask(
            COLLEAGUE,
            OFFER,
            there(offer_to("confidant", &of_a_colleague, "colleague-offers")),
        )
        .await;
    let to_nobody = desk
        .ask(
            COLLEAGUE,
            OFFER,
            there(offer_to("ghost", &of_a_colleague, "colleague-offers")),
        )
        .await;
    if to_the_private != to_nobody
        || to_nobody["error"]["data"] != json!({"kind": "authority_not_live"})
    {
        wrong.push(format!(
            "a person the member is hidden from, at the second mob's door: {to_the_private}\n  to \
             a name no member holds: {to_nobody}"
        ));
    }
    refused_keys.push((COLLEAGUE, of_a_colleague, "colleague-offers"));

    for (person, _, _) in &refused_keys {
        let offered = desk
            .ask(person, PENDING, there(json!({ "role": "offerer" })))
            .await;
        if !orders(&offered).is_empty() {
            wrong.push(format!("a refused offer of {person} wrote an order"));
        }
    }
    for (person, item, key) in &refused_keys {
        let to_the_teller = desk
            .ask(person, OFFER, there(offer_to("teller", item, key)))
            .await;
        assert_eq!(
            result(&to_the_teller)["outcome"],
            "committed",
            "the fixture: the refused key of {person} commits to a member the mob seats for \
             everyone: {to_the_teller}"
        );
    }

    shut_down(&desk.host, &[&vault]).await;
    assert!(
        wrong.is_empty(),
        "an offer to a private member of a second mob is not answered as at the launch mob's \
         door:\n{}",
        wrong.join("\n")
    );
}

/// A holder's hand-over to a colleague private to a person in a second mob
/// of the host is answered as a hand-over to a name no member holds. In a
/// second mob the clerk holds an item under an order of the liaison's that it
/// accepted, and hands it on as a holder does: by its own offer of the
/// item to a colleague. To a colleague that is private to a person the
/// answer is Core's one refusal about an acceptor, the answer of the same
/// hand-over to a name no member holds, and nothing is offered to that
/// colleague. The refusal is about the acceptor: the clerk then hands the
/// item on to a colleague the mob seats for everyone.
#[tokio::test]
async fn a_holders_hand_over_to_a_private_colleague_of_a_second_mob_is_answered_as_to_nobody() {
    let desk = desk().await;
    let host = &desk.host;
    let vault = second_mob(host, definition("console-orders-vault")).await;
    for member in ["liaison", "clerk", "intake"] {
        seated(host, &vault, member, BTreeMap::new()).await;
    }
    seated(host, &vault, "confidant", private_to_someone_else()).await;
    let key = |text: &str| WorkAdmissionKey::new(text).expect("a key");

    // The clerk holds the item under the liaison's order.
    let item = item_held_by_the_member(host, &vault, "liaison", "an item that is handed on").await;
    let liaison = as_member_of(host, &vault, "liaison").await;
    let offered = liaison
        .offer_order(
            OfferWorkOrderRequest::transfer(
                WorkOrderDesignation::local(member_key(&vault, "clerk")),
                item.0.clone(),
                item.1,
            ),
            key("liaison-hands-on"),
        )
        .await
        .expect("the liaison's offer to the clerk is admitted");
    let order_id = offered
        .receipt()
        .expect("the offer commits")
        .order_id
        .clone();
    let order = liaison
        .get_order(&order_id)
        .await
        .expect("the liaison reads its order");
    let clerk = as_member_of(host, &vault, "clerk").await;
    let accepted = clerk
        .order_input(
            WorkOrderInputRequest::new(order_id, order.version, WorkOrderInput::accept()),
            key("clerk-takes"),
        )
        .await
        .expect("the clerk accepts");
    assert!(
        matches!(accepted, meerkat::WorkOrderOutcome::Committed { .. }),
        "{accepted:?}"
    );
    let resolved = host
        .resolve_mob(Some(&vault))
        .await
        .expect("the mob of the host resolves");
    let held = resolved
        .workgraph_service()
        .expect("the mob's WorkGraph")
        .get(None, None, item.0.clone())
        .await
        .expect("the item the clerk holds");

    let hand_over_to = |to: &str| {
        OfferWorkOrderRequest::transfer(
            WorkOrderDesignation::local(member_key(&vault, to)),
            item.0.clone(),
            held.revision,
        )
    };
    let to_the_private = answered(
        clerk
            .offer_order(hand_over_to("confidant"), key("on-to-the-private-member"))
            .await,
    );
    let to_nobody = answered(
        clerk
            .offer_order(hand_over_to("ghost"), key("on-to-nobody"))
            .await,
    );
    assert!(
        to_nobody.starts_with("refused authority_not_live"),
        "the fixture: a hand-over to a name no member holds is Core's one refusal about an \
         acceptor: {to_nobody}"
    );
    let mut wrong = Vec::new();
    if to_the_private == to_nobody {
        let offered = orders_of(host, &vault, "confidant").await;
        if !offered.is_empty() {
            wrong.push(format!(
                "a refused hand-over offered the private member an order: {offered:?}"
            ));
        }
        let to_a_colleague = clerk
            .offer_order(hand_over_to("intake"), key("on-to-a-colleague"))
            .await;
        assert!(
            matches!(
                to_a_colleague,
                Ok(meerkat::WorkOrderOutcome::Committed { .. })
            ),
            "the fixture: the clerk hands the item on to a colleague the mob seats for everyone: \
             {to_a_colleague:?}"
        );
    } else {
        wrong.push(format!(
            "the hand-over to the private member: {to_the_private}\n  to a name no member holds: \
             {to_nobody}"
        ));
    }
    shut_down(host, &[&vault]).await;
    assert!(
        wrong.is_empty(),
        "a holder's hand-over to a member private to a person of a second mob is not answered as \
         to nobody:\n{}",
        wrong.join("\n")
    );
}

// The rows of an operator's list of every order of its mob.
//
// `orders/list` takes `all: true`. An operator of the host (a caller with
// `runtime.admin`; every caller where the host enforces no access control;
// the host's own door) is then listed every order of the door's mob: the
// orders it reads one by one by their ids, each as that read gives it. Who
// may read which order does not change: any other caller is refused the
// list with the console's own access refusal, lists its own orders without
// the word, and reads another's order by its id as an id no order has. The
// list writes nothing: a read-only console and a candidate launch serve
// it.

/// The feature a door names, in `meta/capabilities`, to a caller it serves
/// the list that says `all`.
const ALL_ORDERS_FEATURE: &str = "work_orders.all.v1";

/// `orders` in the order of their ids. A list is newest first, and two
/// orders of one row can be made within one tick of the store's clock.
fn by_id(mut orders: Vec<Value>) -> Vec<Value> {
    orders.sort_by_key(|order| order["id"].as_str().unwrap_or_default().to_string());
    orders
}

/// The ids of `orders`.
fn ids_of(orders: &[Value]) -> Vec<Value> {
    orders.iter().map(|order| order["id"].clone()).collect()
}

/// The orders `person` lists on the desk's console with `all` and the
/// members of `filter` beside it, in the order of their ids.
async fn all_listed_to(desk: &Desk, person: &str, filter: Value) -> Vec<Value> {
    let mut params = filter;
    params["all"] = json!(true);
    by_id(orders(&desk.ask(person, LIST, params).await))
}

/// An operator lists every order of its mob, where the list says `all`:
/// the order between two members, the order a member took and ended, and
/// the order a person offered a member. Each is the order as the operator
/// reads it by its id, which it could before: who offered it, who took it,
/// how it stands and how it ended, and no key of a party's input. An
/// operator the rules name and an administrator are served alike, on the
/// console that takes changes and on the read-only one, and so is the
/// host's own door. A filter narrows the list, and a page's cursor
/// continues it.
#[tokio::test]
async fn an_operator_lists_every_order_of_its_mob_as_it_reads_each_by_its_id() {
    let desk = desk().await;
    desk.seat("liaison").await;
    desk.seat("clerk").await;
    let held = desk
        .order_between_members("liaison", "clerk", "liaison-hands-on")
        .await;
    let ended = desk
        .order_between_members("liaison", "clerk", "liaison-hands-on-again")
        .await;
    let called_off = close_called_off_by(
        &desk.host,
        &desk.mob_id,
        "clerk",
        &ended,
        "clerk-calls-it-off",
    )
    .await;
    assert!(
        called_off.starts_with("not refused: Ok(Committed"),
        "the fixture: the clerk closes the second order: {called_off}"
    );
    let of_a_person = desk
        .order_offered_by(MANAGER, "clerk", "manager-offers")
        .await;
    let made = [&held["id"], &ended["id"], &of_a_person["id"]];

    for operator in [STEWARD, ROOT] {
        // Each order as the operator reads it by its id: no new read.
        let mut one_by_one = Vec::new();
        for id in made {
            one_by_one.push(desk.order_read_by(operator, id).await);
        }
        let one_by_one = by_id(one_by_one);
        for order in &one_by_one {
            assert_eq!(
                order,
                &without_input_identities(order),
                "{operator} is shown no key of a party's input"
            );
        }
        assert_eq!(
            all_listed_to(&desk, operator, json!({})).await,
            one_by_one,
            "{operator} lists every order of the mob, each as it reads it by its id"
        );
        let on_the_read_only_console = ask(
            &desk.read_only_console,
            operator,
            LIST,
            json!({ "all": true }),
        )
        .await;
        assert_eq!(
            by_id(orders(&on_the_read_only_console)),
            one_by_one,
            "{operator} lists every order on the read-only console"
        );
    }

    // What the list holds of each order: who offered it, who took it, how
    // it stands and how it ended.
    let listed = all_listed_to(&desk, ROOT, json!({})).await;
    let of = |id: &Value| {
        listed
            .iter()
            .find(|order| &order["id"] == id)
            .unwrap_or_else(|| panic!("the list holds the order {id}: {listed:?}"))
    };
    for id in [&held["id"], &ended["id"]] {
        assert_eq!(
            of(id)["offerer"]["key"],
            json!(member_key(&desk.mob_id, "liaison")),
            "the list holds who offered the order"
        );
        assert_eq!(
            of(id)["acceptor"]["key"],
            json!(member_key(&desk.mob_id, "clerk")),
            "the list holds who took the order"
        );
    }
    assert_eq!(of(&held["id"])["state"], "accepted");
    assert_eq!(
        of(&ended["id"])["closure"]["outcome"],
        "cancelled",
        "the list holds how the order ended"
    );
    assert_eq!(
        of(&of_a_person["id"])["offerer"]["key"],
        principal_of(MANAGER)
    );
    assert_eq!(of(&of_a_person["id"])["state"], "offered");

    // The host's own door is an operator's: it lists each order as it
    // reads it by its id there.
    let at_the_hosts_door = stdio(&desk.host, LIST, json!({ "all": true })).await;
    assert_eq!(
        ids_of(&by_id(orders(&at_the_hosts_door))),
        ids_of(&listed),
        "the host's own door lists every order of its mob"
    );
    let mut read_at_the_hosts_door = Vec::new();
    for id in made {
        let read = stdio(&desk.host, GET, json!({ "order_id": id })).await;
        read_at_the_hosts_door.push(result(&read).clone());
    }
    assert_eq!(
        by_id(orders(&at_the_hosts_door)),
        by_id(read_at_the_hosts_door),
        "the host's own door lists each order as it reads it by its id"
    );
    // The mark alone lists nothing: the host's list without the word is
    // its own orders, as before, and it is a party of none.
    for params in [json!({}), json!({ "all": false })] {
        let plain = stdio(&desk.host, LIST, params.clone()).await;
        assert_eq!(
            result(&plain),
            &json!({"orders": [], "next_cursor": null}),
            "{params}: the host's own list without the word holds no order of others"
        );
    }

    assert_eq!(
        ids_of(&all_listed_to(&desk, ROOT, json!({ "states": ["accepted"] })).await),
        vec![held["id"].clone()],
        "a filter narrows the list"
    );
    let first = desk
        .ask(ROOT, LIST, json!({ "all": true, "limit": 2 }))
        .await;
    let cursor = result(&first)["next_cursor"].clone();
    assert!(
        cursor.is_string(),
        "a page of two orders of three names the next page: {first}"
    );
    let second = desk
        .ask(
            ROOT,
            LIST,
            json!({ "all": true, "limit": 2, "cursor": cursor }),
        )
        .await;
    assert_eq!(result(&second)["next_cursor"], Value::Null, "{second}");
    let mut pages = orders(&first);
    assert_eq!(pages.len(), 2, "two orders on the first page: {pages:?}");
    pages.extend(orders(&second));
    assert_eq!(
        ids_of(&by_id(pages)),
        ids_of(&listed),
        "the two pages hold the three orders, each once"
    );
    desk.host.shutdown().await;
}

/// A person who is no operator lists and reads what it could before, and
/// no more: its own orders, and an order of two members as an id no order
/// has. The list that says `all` is refused it with the console's own
/// access refusal, in the bytes the read of the host's exchange is refused
/// it in, on the console that takes changes and on the read-only one, and
/// in the same bytes whether the mob holds orders or none. The
/// right to view every member of every mob gives no list of their orders.
/// A caller without `workgraph.view` is refused the list as every order
/// read, an operator the rules name included.
#[tokio::test]
async fn a_person_who_is_no_operator_is_refused_the_list_of_every_order() {
    let desk = desk().await;
    // Asked while the mob holds no order: the refusal is compared below
    // with the one given while it holds two.
    let with_no_order = desk.ask(MANAGER, LIST, json!({ "all": true })).await;
    desk.seat("liaison").await;
    desk.seat("clerk").await;
    let between = desk
        .order_between_members("liaison", "clerk", "liaison-hands-on")
        .await;
    let own = desk
        .order_offered_by(MANAGER, "clerk", "manager-offers")
        .await;
    let absent = absent_order();

    let mut wrong = Vec::new();
    // The refusal tells nothing of what the mob holds: the same bytes
    // with orders as without.
    let with_orders = desk.ask(MANAGER, LIST, json!({ "all": true })).await;
    if with_orders != with_no_order || !refuses_the_access(&with_orders, "runtime.admin") {
        wrong.push(format!(
            "the manager is refused the list otherwise while the mob holds orders: {with_orders}\n  \
             while it held none: {with_no_order}"
        ));
    }
    // As before: its own orders, and nothing of the members' order.
    let listed = orders(&desk.ask(MANAGER, LIST, json!({})).await);
    if listed != vec![own.clone()] {
        wrong.push(format!(
            "the manager's list without the word is not its own orders: {:?}",
            ids_of(&listed)
        ));
    }
    let read = desk
        .ask(MANAGER, GET, json!({ "order_id": between["id"] }))
        .await;
    let of_no_order = desk.ask(MANAGER, GET, json!({ "order_id": absent })).await;
    if !no_such_order(&read, &between["id"])
        || apart_from_the_order_named(&read, &between["id"])
            != apart_from_the_order_named(&of_no_order, &absent)
    {
        wrong.push(format!(
            "the manager reads the members' order otherwise than an id no order has: {read}"
        ));
    }

    for person in [MANAGER, COLLEAGUE, VIEWER, ROAMER] {
        for (console, named_console) in [
            (&desk.console, "the console"),
            (&desk.read_only_console, "the read-only console"),
        ] {
            let refused = ask(console, person, LIST, json!({ "all": true })).await;
            let of_the_exchange = ask(console, person, EXCHANGES_GET, json!({})).await;
            if !refuses_the_access(&refused, "runtime.admin")
                || refused["error"] != of_the_exchange["error"]
            {
                wrong.push(format!(
                    "{named_console} does not refuse {person} the list of every order as it \
                     refuses it the exchange's read: {refused}\n  the exchange's read: \
                     {of_the_exchange}"
                ));
            }
        }
    }
    for person in [NOBODY, OPERATOR] {
        let refused = desk.ask(person, LIST, json!({ "all": true })).await;
        if !refuses_the_access(&refused, "workgraph.view") {
            wrong.push(format!(
                "{person}, without workgraph.view, is not refused the list by the access rules: \
                 {refused}"
            ));
        }
    }
    desk.host.shutdown().await;
    assert!(
        wrong.is_empty(),
        "a caller that is no operator lists or reads more than its own orders, or is refused \
         otherwise than by the console's access refusal:\n{}",
        wrong.join("\n")
    );
}

/// On a console whose host enforces no access control every signed-in
/// caller is an operator, as it is for the read of one order by its id: a
/// list that says `all` holds the order of two members. A host that was
/// given no access controller and a host whose rules are not enforced are
/// served alike.
#[tokio::test]
async fn a_console_that_enforces_no_access_lists_every_order_to_every_signed_in_caller() {
    for (rules, named_host) in [
        (None, "a host with no access controller"),
        (
            Some(rules_not_enforced()),
            "a host whose rules are not enforced",
        ),
    ] {
        let desk = desk_with(rules).await;
        desk.seat("liaison").await;
        desk.seat("clerk").await;
        let order = desk
            .order_between_members("liaison", "clerk", "liaison-hands-on")
            .await;
        for person in [MANAGER, VIEWER] {
            let by_its_id = desk.order_read_by(person, &order["id"]).await;
            assert_eq!(
                all_listed_to(&desk, person, json!({})).await,
                vec![by_its_id],
                "{named_host}: {person} lists the order as it reads it by its id"
            );
        }
        desk.host.shutdown().await;
    }
}

/// `all` is a boolean of the list. `false` reads as its absence: the
/// caller's own orders, for an operator too. Any other value is invalid
/// params, and so is the word beside a pair (`exchange`), which names
/// another read. A list that says it and asks for the caller's own part
/// (`mine`) is the caller's own. The pending list and the read by id do
/// not take the word.
#[tokio::test]
async fn all_is_a_boolean_of_the_list_and_of_no_other_read() {
    let desk = desk().await;
    desk.seat("liaison").await;
    desk.seat("clerk").await;
    let order = desk
        .order_between_members("liaison", "clerk", "liaison-hands-on")
        .await;
    let id = &order["id"];
    let no_orders = json!({"orders": [], "next_cursor": null});

    for params in [
        json!({ "all": false }),
        json!({ "all": null }),
        json!({ "all": true, "mine": "offerer" }),
    ] {
        let listed = desk.ask(ROOT, LIST, params.clone()).await;
        assert_eq!(
            result(&listed),
            &no_orders,
            "{params}: the list is the operator's own orders"
        );
    }
    // A caller that is no operator is not refused a list that does not ask
    // for every order.
    let own = desk.ask(MANAGER, LIST, json!({ "all": false })).await;
    assert_eq!(result(&own), &no_orders, "{own}");

    for (method, params) in [
        (LIST, json!({ "all": "yes" })),
        (LIST, json!({ "all": 1 })),
        (LIST, json!({ "all": true, "exchange": NO_SUCH_PAIR })),
        (PENDING, json!({ "all": true })),
        (GET, json!({ "order_id": id, "all": true })),
    ] {
        let refused = desk.ask(ROOT, method, params.clone()).await;
        assert_eq!(
            error(&refused)["code"],
            json!(-32602),
            "{method} {params}: {refused}"
        );
    }
    desk.host.shutdown().await;
}

/// A caller is an operator at each call, and a cursor grants nothing. An
/// operator the rules name reads a first page of every order; the rule
/// that made it an operator is then removed. Its next page, asked with the
/// cursor of the first, is refused as the list is refused any caller that
/// is no operator. The same cursor without the word continues the caller's
/// own list, which holds no order of another's.
#[tokio::test]
async fn a_caller_that_is_an_operator_no_more_is_refused_the_next_page() {
    let state = tempfile::tempdir().expect("a state directory");
    let definition = definition("console-orders");
    let workgraph = crate::workgraph_wiring::scoped_workgraph_service(
        Arc::new(MemoryWorkGraphStore::new()),
        definition.id.as_str(),
    );
    let mut host = launch_over(&state, definition, Arc::new(ItemWriter), workgraph).await;
    let mob_id = host.mob_handle().mob_id().clone();
    let rules = AccessController::new(access_rules()).expect("the controller");
    host.set_access_controller(rules.clone());
    let console = host.build_reference_app_router(sign_in(false));
    let read_only_console = host.build_reference_app_router(sign_in(true));
    let desk = Desk {
        host,
        mob_id,
        console,
        read_only_console,
        _state: state,
    };
    desk.seat("liaison").await;
    desk.seat("clerk").await;
    for key in ["liaison-hands-on", "liaison-hands-on-again"] {
        desk.order_between_members("liaison", "clerk", key).await;
    }

    let first = desk
        .ask(STEWARD, LIST, json!({ "all": true, "limit": 1 }))
        .await;
    assert_eq!(orders(&first).len(), 1, "{first}");
    let cursor = result(&first)["next_cursor"].clone();
    assert!(cursor.is_string(), "the first page names the next: {first}");

    rules
        .delete_rule("operators")
        .expect("the rule that names the operators is removed");
    let next = desk
        .ask(
            STEWARD,
            LIST,
            json!({ "all": true, "limit": 1, "cursor": cursor }),
        )
        .await;
    assert!(
        refuses_the_access(&next, "runtime.admin"),
        "the next page is judged by what the caller is at that call: {next}"
    );
    let own = desk
        .ask(STEWARD, LIST, json!({ "limit": 1, "cursor": cursor }))
        .await;
    assert_eq!(
        result(&own),
        &json!({"orders": [], "next_cursor": null}),
        "a cursor of the list of every order continues only the caller's own list"
    );
    desk.host.shutdown().await;
}

/// The orders of a second mob of the host are listed at that mob's door:
/// an administrator, who may address every mob, lists the order of two of
/// its members there, and not at the launch mob's door. A person who may
/// address the second mob and is no operator is refused the list there as
/// at the launch mob's door, and a person no rule lets address the mob is
/// refused the mob itself.
#[tokio::test]
async fn the_orders_of_a_second_mob_are_listed_to_an_operator_at_its_door() {
    let desk = desk().await;
    let host = &desk.host;
    let second = second_mob(host, definition("console-orders-listed")).await;
    for member in ["liaison", "clerk"] {
        seated(host, &second, member, BTreeMap::new()).await;
    }
    let item = item_held_by_the_member(host, &second, "liaison", "an item that is handed on").await;
    let offered = as_member_of(host, &second, "liaison")
        .await
        .offer_order(
            OfferWorkOrderRequest::transfer(
                WorkOrderDesignation::local(member_key(&second, "clerk")),
                item.0,
                item.1,
            ),
            WorkAdmissionKey::new("liaison-hands-on").expect("a key"),
        )
        .await
        .expect("the liaison's offer to the clerk is admitted");
    let id = json!(offered.receipt().expect("the offer commits").order_id);
    let there = |params: Value| naming(params, Some(&second));

    let listed = desk.ask(ROOT, LIST, there(json!({ "all": true }))).await;
    assert_eq!(
        ids_of(&orders(&listed)),
        vec![id.clone()],
        "the administrator lists the order at the second mob's door"
    );
    assert_eq!(
        orders(&listed)[0]["acceptor"]["key"],
        json!(member_key(&second, "clerk")),
        "{listed}"
    );
    let at_the_launch_mob = desk.ask(ROOT, LIST, json!({ "all": true })).await;
    assert!(
        orders(&at_the_launch_mob).is_empty(),
        "an order of the second mob is no order of the launch mob: {at_the_launch_mob}"
    );
    let refused = desk.ask(ROAMER, LIST, there(json!({ "all": true }))).await;
    assert!(
        refuses_the_access(&refused, "runtime.admin"),
        "a person who may address the mob and is no operator: {refused}"
    );
    let unaddressed = desk.ask(MANAGER, LIST, there(json!({ "all": true }))).await;
    assert!(
        refuses_the_mob(&unaddressed, second.as_str()),
        "{unaddressed}"
    );
    shut_down(host, &[&second]).await;
}

/// `meta/capabilities` names the feature of the list that says `all` to a
/// caller the list is served: one that may read orders and is an operator.
/// It is named on the console that takes changes and on the read-only one,
/// and to no other caller. A candidate launch serves the list: it writes
/// nothing.
#[tokio::test]
async fn the_console_names_the_feature_of_the_list_of_every_order_to_an_operator() {
    let desk = desk().await;
    let mut wrong = Vec::new();
    for (person, served) in [
        (NOBODY, false),
        (VIEWER, false),
        (MANAGER, false),
        (ROAMER, false),
        (OPERATOR, false),
        (STEWARD, true),
        (ROOT, true),
    ] {
        for (console, named_console) in [
            (&desk.console, "the console"),
            (&desk.read_only_console, "the read-only console"),
        ] {
            let features = named(console, person, "feature_capabilities").await;
            let times = features
                .iter()
                .filter(|name| *name == ALL_ORDERS_FEATURE)
                .count();
            if times != usize::from(served) {
                wrong.push(format!(
                    "{named_console} names {person} {ALL_ORDERS_FEATURE} {times} times, expected \
                     {}",
                    usize::from(served)
                ));
            }
        }
    }
    desk.host.shutdown().await;

    assert!(
        !crate::rpc::candidate_launch_refuses(LIST, &json!({ "all": true }), None),
        "a candidate serves the list that says all"
    );
    let state = tempfile::tempdir().expect("a state directory");
    let (host, console) = candidate_console(&state).await;
    let listed = ask(&console, STEWARD, LIST, json!({ "all": true })).await;
    if listed.get("result") != Some(&json!({"orders": [], "next_cursor": null})) {
        wrong.push(format!(
            "a candidate launch does not serve the list that says all: {listed}"
        ));
    }
    let refused = ask(&console, MANAGER, LIST, json!({ "all": true })).await;
    if !refuses_the_access(&refused, "runtime.admin") {
        wrong.push(format!(
            "a candidate launch does not refuse the list to a caller that is no operator: \
             {refused}"
        ));
    }
    host.shutdown().await;
    assert!(
        wrong.is_empty(),
        "the feature is named to other callers than those the list is served, or a candidate \
         does not serve it:\n{}",
        wrong.join("\n")
    );
}

/// What the WorkGraph store of a row keeps, as the store itself answers and
/// no door does: the record of each order of `ids`, the items of the graph,
/// and the last entry of the item ledger. A read that writes anything of an
/// order or of an item changes it.
async fn store_as_kept(
    store: &MemoryWorkGraphStore,
    graph: &WorkGraphService,
    ids: &[Value],
) -> Value {
    use meerkat::WorkGraphStore as _;

    let realm = graph.default_realm_id().to_string();
    let namespace = graph.default_namespace().clone();
    let mut kept = Vec::new();
    for id in ids {
        let id: meerkat::WorkOrderId = serde_json::from_value(id.clone()).expect("the order's id");
        let order = store
            .get_order(&realm, &namespace, &id)
            .await
            .expect("the store reads the order")
            .expect("the store keeps the order");
        kept.push(serde_json::to_value(&order).expect("the order's record in JSON"));
    }
    let items = store
        .list_items(meerkat::WorkItemFilter {
            realm_id: Some(realm.clone()),
            namespace: Some(namespace.clone()),
            include_terminal: true,
            ..Default::default()
        })
        .await
        .expect("the store lists its items");
    let last_item_event = store
        .latest_event_seq(meerkat::WorkGraphEventFilter {
            realm_id: Some(realm),
            namespace: Some(namespace),
            ..Default::default()
        })
        .await
        .expect("the store reads its item ledger");
    json!({
        "orders": kept,
        "items": serde_json::to_value(&items).expect("the items in JSON"),
        "last_item_event": last_item_event,
    })
}

/// The list of every order is a read: a read-only console and a candidate
/// launch serve it, and nothing is written for it. What the WorkGraph store
/// keeps (each order's record, the items, the last entry of the item
/// ledger) is the same before the list and after it: asked whole and page
/// by page by an operator, and refused a caller that is no operator. The
/// candidate is a launch of the same mob beside the graph its earlier
/// launch wrote, which is how a host starts one.
#[tokio::test]
async fn the_list_of_every_order_writes_nothing_on_a_read_only_console_or_a_candidate_launch() {
    let state = tempfile::tempdir().expect("a state directory");
    let mob = definition("console-orders");
    let store = Arc::new(MemoryWorkGraphStore::new());
    let graph = crate::workgraph_wiring::scoped_workgraph_service(store.clone(), mob.id.as_str());
    let mut host = launch_over(&state, mob, Arc::new(ItemWriter), graph.clone()).await;
    let mob_id = host.mob_handle().mob_id().clone();
    host.set_access_controller(AccessController::new(access_rules()).expect("the controller"));
    let console = host.build_reference_app_router(sign_in(false));
    let read_only_console = host.build_reference_app_router(sign_in(true));
    let desk = Desk {
        host,
        mob_id,
        console,
        read_only_console,
        _state: state,
    };
    desk.seat("liaison").await;
    desk.seat("clerk").await;
    let between = desk
        .order_between_members("liaison", "clerk", "liaison-hands-on")
        .await;
    let of_a_person = desk
        .order_offered_by(MANAGER, "clerk", "manager-offers")
        .await;
    let made = [between["id"].clone(), of_a_person["id"].clone()];
    let expected = ids_of(&by_id(vec![between, of_a_person]));
    let listed_ids = |answer: &Value| ids_of(&by_id(orders(answer)));

    // The read-only console, while the mob runs.
    let before = store_as_kept(&store, &graph, &made).await;
    for operator in [STEWARD, ROOT] {
        let whole = ask(
            &desk.read_only_console,
            operator,
            LIST,
            json!({ "all": true }),
        )
        .await;
        assert_eq!(
            listed_ids(&whole),
            expected,
            "{operator} lists every order on the read-only console: {whole}"
        );
        let first = ask(
            &desk.read_only_console,
            operator,
            LIST,
            json!({ "all": true, "limit": 1 }),
        )
        .await;
        let cursor = result(&first)["next_cursor"].clone();
        assert!(cursor.is_string(), "a page of one names the next: {first}");
        let second = ask(
            &desk.read_only_console,
            operator,
            LIST,
            json!({ "all": true, "limit": 1, "cursor": cursor }),
        )
        .await;
        assert_eq!(orders(&second).len(), 1, "{second}");
    }
    let refused = ask(
        &desk.read_only_console,
        MANAGER,
        LIST,
        json!({ "all": true }),
    )
    .await;
    assert!(refuses_the_access(&refused, "runtime.admin"), "{refused}");
    assert_eq!(
        store_as_kept(&store, &graph, &made).await,
        before,
        "the list of every order wrote something through the read-only console"
    );
    desk.host.shutdown().await;

    // A candidate launch of the same mob, beside the graph that launch
    // wrote. What the store keeps is read again once the candidate stands:
    // the row is about the list, not about what a launch does.
    let candidate_state = tempfile::tempdir().expect("a state directory");
    let (candidate, console) = candidate_console_over(
        &candidate_state,
        definition("console-orders"),
        graph.clone(),
    )
    .await;
    let before = store_as_kept(&store, &graph, &made).await;
    let listed = ask(&console, STEWARD, LIST, json!({ "all": true })).await;
    assert_eq!(
        listed_ids(&listed),
        expected,
        "a candidate launch lists every order of its mob: {listed}"
    );
    let refused = ask(&console, MANAGER, LIST, json!({ "all": true })).await;
    assert!(refuses_the_access(&refused, "runtime.admin"), "{refused}");
    assert_eq!(
        store_as_kept(&store, &graph, &made).await,
        before,
        "the list of every order wrote something on a candidate launch"
    );
    candidate.shutdown().await;
}
