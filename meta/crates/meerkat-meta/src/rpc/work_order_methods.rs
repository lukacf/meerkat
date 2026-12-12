//! `meta/workgraph/orders/*`: Meta's doors on Core's work order service.
//!
//! - `orders/offer` offers a work order as the caller, exactly once under
//!   `operation_key`.
//! - `orders/withdraw` withdraws an order the caller offered.
//! - `orders/accept` and `orders/decline` decide an order offered to the
//!   caller; `orders/close` closes an order the caller holds.
//! - `orders/sever` ends an accepted order whose holder is gone or holds
//!   the item no longer. Core admits it from the order's offerer and from an
//!   operator of the host, and only where the host answers, and holds
//!   across the commit, that it knows the seat the order pinned has ended
//!   (or the holder's claim on the item is gone).
//! - `orders/get` reads one order the caller is a party of; `orders/list`
//!   lists the caller's orders through Core's filter; `orders/pending` is
//!   the list of the caller's orders that are still offered.
//! - `orders/list` with `all: true` lists every order of the door's mob to
//!   an operator of the host, each as `orders/get` reads it for that
//!   caller.
//! - A caller that may view both mobs of a pair of the host's exchange
//!   follows the orders between them. At the door of the pair's OFFERING
//!   mob, `orders/list` with a filter that names the pair in `exchange`
//!   and selects by nothing else lists the orders that mob sent under the
//!   pair, and `orders/get` with the pair in `exchange` reads one of them:
//!   each reduced to what the other side of the pair is told. An order is
//!   read where it was sent: the accepting mob's door shows a follower
//!   nothing of what that mob received.
//! - `orders/pairs` lists the pairs of the host's exchange in force that
//!   name this door's mob and that the caller follows: each with its id,
//!   the host's label for it, its two mobs and the side this mob is on. A
//!   caller that follows none reads an empty list, as on a host that
//!   declared no pair.
//!
//! Every other act is the caller's own: Core admits an accept, a decline
//! and a close only from the order's acceptor, and a withdrawal only from
//! its offerer. A door caller is a principal (the host, or the person signed in
//! to the console), so these doors serve the orders a principal is a party
//! of. A mob member decides and closes its own orders through its tools,
//! bound to its seat; no door speaks for a member.
//!
//! What this door adds to Core's service, and nothing more:
//!
//! - **The actor.** The caller is bound on the service by this door, never
//!   named by a request field: the host door acts as the host principal,
//!   the console as the authenticated principal. A console caller with no
//!   principal is bound to nobody and Core refuses it (`actor_required`).
//! - **The operator mark.** The host door's own principal carries it, and a
//!   console caller where the host enforces no access control or whose
//!   access view allows `runtime.admin`. It counts for an order the
//!   caller is no party of: the read of one by its id, the list of every
//!   order of the mob (which is that read made for each of them), and
//!   the sever of one whose holder is gone. Any other caller that is no
//!   party of an order is told of it what it is told of an order that
//!   does not exist, and is refused the list of every order with the
//!   console's own refusal of `runtime.admin`, before any order is read.
//!   The door sets the mark itself, from the surface a request came in
//!   on and that surface's own access view: no request field and no
//!   name a caller supplies stands in for it.
//! - **The follower's mark.** For a read that names a pair the door asks,
//!   itself and for that one request, whether its caller may view both
//!   mobs of the pair: for each of the two, that it is the launch mob or a
//!   mob the caller may address, and that the caller holds
//!   `workgraph.view`, which is what that mob's own order reads require.
//!   Where the caller may, and the pair is in force with this door's mob
//!   as its offering mob, the door marks the caller on the bound service
//!   as an observer of the pair, at the generation and under the
//!   disclosure rule of the declaration in force. In every other case it
//!   marks nothing, and a console caller is answered exactly as for a
//!   pair that does not exist. Nothing of the mark is kept after the
//!   request. Of a sending half a read that names a pair holds, the door
//!   says that the host's carrier has not carried its offer to the other
//!   side (`not_yet_carried`), and nothing of why: to a caller that
//!   follows the pair, that is one the door marked as an observer of it,
//!   and to the host door's own principal, which follows every pair; to
//!   no other caller.
//! - **A name the caller may not see.** A party of the offering mob is
//!   named to a follower only where the caller's view does not hide a
//!   member under that name: otherwise it reads under the one fixed
//!   reference, as a party the host names to the other side by nothing
//!   does. An administrator and the host's own door are hidden nothing.
//! - **Local offers only.** An offer to the counterpart of an exchange is
//!   refused here: no order crosses mobs through these doors yet.
//! - **The host's answers.** The door installs the answers Core asks about
//!   the acceptor of a new offer: the member's seat from the mob's roster,
//!   and how the member stands under the host's exchange declaration.
//! - **A member by name.** `acceptor: {kind: "member", member}` is lowered
//!   to the member's owner key of this mob. The door does not look the
//!   member up: a name no member holds is answered by Core, with its one
//!   refusal about an acceptor.
//! - **An agent key that holds a name alone.** Core's local designation
//!   with an agent key that has no mob before its id names the member of
//!   this door's mob that the id names: it is written as that member's key
//!   before the door's own checks and before Core reads it
//!   ([`acceptor_by_member_id`]).
//! - **One answer about the acceptor.** Core answers every failure on the
//!   acceptor's side of a new offer with one refusal,
//!   `authority_not_live`. A member hidden from the caller is offered as a
//!   name no member holds, so Core answers the request exactly as it
//!   answers that name, whatever else is wrong with it: for such a caller
//!   the door composes no answer of its own, never says more than Core's
//!   refusal, and a refused offer writes and notifies nothing.
//! - **A member private to a person is no party.** An offer to a member
//!   of this mob that is private to a person is refused with the
//!   WorkGraph's refusal of such a member
//!   (`private_member_workgraph_target`): it is built without WorkGraph
//!   tools and could decide nothing. A viewer reads a member's private
//!   state only where its view shows it the member: such a caller reads
//!   this refusal, the member's owner and the host's own door among them,
//!   and every other caller is answered what an offer to a name no member
//!   holds is answered.

use meerkat::{
    OfferWorkOrderRequest, WorkActor, WorkAdmissionKey, WorkCounterpartPartyRef, WorkExchangeId,
    WorkGraphService, WorkOrderDesignation, WorkOrderDisclosure, WorkOrderError, WorkOrderFilter,
    WorkOrderHostFacts, WorkOrderId, WorkOrderInput, WorkOrderInputRequest, WorkOrderObservation,
    WorkOrderRefusal, WorkOrderRole, WorkOrderState, WorkOwnerKey,
};
use serde_json::{Map, Value, json};

use super::workgraph_methods::{WorkgraphSurface, console_trusted_principal};
use super::*;
use crate::unified_runtime::work_order_exchange_host::{WorkOrderHost, named_to_the_other_side};
use crate::work_order_exchange::DisclosedField;
use crate::workgraph_admission::{WorkGraphAdmission, WorkGraphAdmissionError};

/// Reads (console action `workgraph.view`).
pub(crate) const WORK_ORDER_READ_METHODS: &[&str] = &[
    "meta/workgraph/orders/get",
    "meta/workgraph/orders/list",
    "meta/workgraph/orders/pending",
    "meta/workgraph/orders/pairs",
];

/// Mutations (console action `workgraph.manage` and the read-only switch).
pub(crate) const WORK_ORDER_MUTATE_METHODS: &[&str] = &[
    "meta/workgraph/orders/offer",
    "meta/workgraph/orders/withdraw",
    "meta/workgraph/orders/accept",
    "meta/workgraph/orders/decline",
    "meta/workgraph/orders/close",
    "meta/workgraph/orders/sever",
];

/// `meta/capabilities.feature_capabilities` name of a door that serves work
/// orders for its mob to its caller: the mob has a WorkGraph, the launch
/// bound its host's part, and the caller may read its orders. A client
/// checks for this before it shows work orders.
pub const WORK_ORDERS_FEATURE: &str = "work_orders.v1";

/// `meta/capabilities.feature_capabilities` name of a door that lists every
/// order of its mob to its caller: `orders/list` takes `all: true`. Named
/// beside [`WORK_ORDERS_FEATURE`], and only to an operator of the host
/// ([`console_operator`]; the host door's own caller is one). A client
/// checks for this before it asks for that list.
pub const WORK_ORDERS_ALL_FEATURE: &str = "work_orders.all.v1";

/// A work order refusal of Core's, relayed: `data.kind` is the refusal's own
/// code, and the message its own text. One number for every refusal.
pub const WORK_ORDER_REFUSED_CODE: i64 = -32061;

/// The host principal the host stdin door acts as: that surface carries no
/// wire principal.
const HOST_DOOR_PRINCIPAL: &str = "host";

/// Whether `method` is one of the order doors.
pub(crate) fn is_work_order_method(method: &str) -> bool {
    method.starts_with("meta/workgraph/orders/")
}

fn invalid_params(message: impl std::fmt::Display) -> JsonRpcError {
    JsonRpcError {
        code: -32602,
        message: format!("Invalid params: {message}"),
        data: None,
    }
}

fn method_not_found() -> JsonRpcError {
    JsonRpcError {
        code: -32601,
        message: "Method not found".to_string(),
        data: None,
    }
}

/// A refusal of Core's on the wire: its own code as `data.kind`, its own
/// fields beside it, its own text as the message. The door adds nothing, so
/// two refusals of one code are the same bytes whatever refused.
fn refusal_to_rpc(refusal: &WorkOrderRefusal) -> JsonRpcError {
    let mut data = match serde_json::to_value(refusal) {
        Ok(Value::Object(object)) => object,
        _ => Map::new(),
    };
    data.remove("code");
    data.insert("kind".to_string(), json!(refusal.code()));
    JsonRpcError {
        code: WORK_ORDER_REFUSED_CODE,
        message: refusal.to_string(),
        data: Some(Value::Object(data)),
    }
}

fn order_error_to_rpc(error: WorkOrderError) -> JsonRpcError {
    match error {
        WorkOrderError::Refused(refusal) => refusal_to_rpc(&refusal),
        other => {
            let detail = other.to_string();
            JsonRpcError {
                code: WORKGRAPH_ERROR_CODE,
                message: detail.clone(),
                data: Some(json!({ "kind": "workgraph_error", "detail": detail })),
            }
        }
    }
}

fn to_result_value<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

fn params_object(params: &Value) -> Result<Map<String, Value>, JsonRpcError> {
    let object = match params {
        Value::Null => Map::new(),
        Value::Object(object) => object.clone(),
        _ => return Err(invalid_params("params must be a JSON object")),
    };
    // The service is realm-scoped at construction; a caller-supplied realm
    // would address another realm's rows in the shared store file.
    if object.contains_key("realm_id") {
        return Err(invalid_params(
            "realm_id is not accepted; work orders are scoped to this runtime's realm",
        ));
    }
    Ok(object)
}

fn operation_key(object: &mut Map<String, Value>) -> Result<WorkAdmissionKey, JsonRpcError> {
    let key = object
        .remove("operation_key")
        .and_then(|value| value.as_str().map(str::trim).map(str::to_string))
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid_params("operation_key is required: a non-empty string"))?;
    WorkAdmissionKey::new(key)
        .map_err(|error| invalid_params(format!("operation_key is invalid: {error}")))
}

/// The same authenticated principal is used for item membership and the
/// order actor. Neither binding comes from the request.
fn door_principal(surface: &WorkgraphSurface<'_>) -> Option<WorkOwnerKey> {
    match surface {
        WorkgraphSurface::HostStdin => WorkOwnerKey::principal(HOST_DOOR_PRINCIPAL).ok(),
        WorkgraphSurface::Console {
            authenticated_principal,
            ..
        } => console_trusted_principal(*authenticated_principal),
    }
}

/// Whether the door's caller acts for the host itself on work orders it is
/// no party of: the host door's own principal, and a console caller that
/// holds `runtime.admin` (every console caller where the host enforces no
/// access control). No other caller is an operator, whatever else it may
/// do on the WorkGraph.
fn door_operator(surface: &WorkgraphSurface<'_>) -> bool {
    match surface {
        WorkgraphSurface::HostStdin => true,
        WorkgraphSurface::Console { access, .. } => console_operator(*access),
    }
}

/// Whether a console caller with this access view is an operator of the
/// host on work orders: the host enforces no access control, or the view
/// allows `runtime.admin`. A caller the console has no view of is none.
/// The console's `meta/capabilities` asks this too, so that it names
/// [`WORK_ORDERS_ALL_FEATURE`] to exactly the callers the door serves that
/// list.
pub(crate) fn console_operator(access: Option<&crate::access::AccessView>) -> bool {
    access.is_some_and(|view| !view.enforced() || view.allows(crate::access::ACTION_RUNTIME_ADMIN))
}

/// The service a door caller acts through: bound to the caller, asking the
/// host's answers, and carrying the host's operator mark where the caller
/// is an operator ([`door_operator`]). A door no host's part stands behind
/// hands no answers, and Core then admits no input that stands on one.
async fn bound_service(
    service: &WorkGraphService,
    surface: &WorkgraphSurface<'_>,
    facts: Option<Arc<dyn WorkOrderHostFacts>>,
) -> Result<WorkGraphService, WorkOrderError> {
    let principal = door_principal(surface).ok_or(WorkOrderRefusal::ActorRequired)?;
    let actor = WorkActor::host_principal(principal.clone())?;
    let service = service.for_caller(principal).await?.bound_to(actor);
    let service = match facts {
        Some(facts) => service.with_order_host_facts(facts),
        None => service,
    };
    // An order operator is not an item audience. Set the order mark only
    // after binding both the item reader and the order actor.
    Ok(if door_operator(surface) {
        service.as_order_operator()
    } else {
        service
    })
}

/// The reference a party of the offering mob reads under, to a follower,
/// where the host names that party to the other side by nothing (a
/// principal that acted on a sending half) or the caller's own view hides
/// a member under the party's name: it says that the party is of the
/// offering side and nothing of who.
const A_PARTY_OF_THE_OFFERING_SIDE: &str = "a party of the offering side";

/// Whether the door's caller follows the work orders between the mobs
/// `offering` and `accepting` of this host: whether it may view both.
///
/// A caller may view a mob where that mob's own order reads are served to
/// it: the mob is the launch mob, which a door serves to every caller it
/// lets in, or a mob the caller may address; and the caller holds
/// `workgraph.view`, asked on its view of that mob. An administrator, and
/// every caller where the host enforces no access control, may view every
/// mob and so follows every pair. The door asks the caller's access view
/// itself: a console caller it has no view of follows nothing. The host
/// door's own principal follows every pair.
///
/// This is the one place the entitlement is decided.
fn follows(
    surface: &WorkgraphSurface<'_>,
    launch_mob: &meerkat_mob::MobId,
    offering: &meerkat_mob::MobId,
    accepting: &meerkat_mob::MobId,
) -> bool {
    match surface {
        WorkgraphSurface::HostStdin => true,
        WorkgraphSurface::Console { access: None, .. } => false,
        WorkgraphSurface::Console {
            access: Some(view), ..
        } => [offering, accepting].into_iter().all(|mob| {
            (mob == launch_mob || view.may_address_other_mob(mob))
                && view
                    .in_mob(mob)
                    .allows(crate::access::ACTION_WORKGRAPH_VIEW)
        }),
    }
}

/// The mark of an observer for one request at the door of the mob
/// `mob_id` that names the pair `pair`: Core's observation of that pair
/// at the generation and under the disclosure rule of the row in force,
/// in which a member of the offering mob reads under the name the host's
/// carrier writes for it to the other side.
///
/// `None`, and nothing said, wherever the caller follows nothing here: a
/// door no host's part stands behind, a text that is no pair's id, an
/// exchange that cannot be read, no row in force under that id, a row
/// whose offering mob is another mob than this door's, and a caller that
/// may not view both mobs of the row ([`follows`]).
async fn observation_of(
    host: Option<&WorkOrderHost>,
    surface: &WorkgraphSurface<'_>,
    mob_id: &meerkat_mob::MobId,
    pair: &str,
) -> Option<WorkOrderObservation> {
    let host = host?;
    let exchange = WorkExchangeId::new(pair).ok()?;
    let row = host
        .exchange()
        .await
        .ok()?
        .carried_rows()
        .into_iter()
        .find(|row| row.pair == pair && row.offerer_mob == mob_id.as_str())?;
    let offering = meerkat_mob::MobId::from(row.offerer_mob.as_str());
    let accepting = meerkat_mob::MobId::from(row.acceptor_mob.as_str());
    if !follows(surface, host.launch_mob_id(), &offering, &accepting) {
        return None;
    }
    let mut disclosure = WorkOrderDisclosure::none();
    if row.disclose.contains(&DisclosedField::Title) {
        disclosure = disclosure.with_title();
    }
    if row.disclose.contains(&DisclosedField::Description) {
        disclosure = disclosure.with_description();
    }
    if row.disclose.contains(&DisclosedField::Terms) {
        disclosure = disclosure.with_terms();
    }
    let this_side = WorkCounterpartPartyRef::new(A_PARTY_OF_THE_OFFERING_SIDE).ok()?;
    // A party is named exactly where the carrier names it to the other
    // side, by the carrier's own function: a member of the offering mob
    // the row admits, by its name there. Every other party reads under
    // the one fixed reference; and so does a party under whose name the
    // caller's own view of this door's mob hides a member, as an offer to
    // such a member is answered as to nobody ([`hidden_from_caller`]).
    let named = row.clone();
    let view = match surface {
        WorkgraphSurface::Console {
            access: Some(view), ..
        } => Some((*view).clone()),
        _ => None,
    };
    Some(
        WorkOrderObservation::new(exchange, row.generation, disclosure, this_side)
            .with_party_names(move |key| {
                named_to_the_other_side(key, &named)
                    .filter(|name| view.as_ref().is_none_or(|view| !view.hides_agent(name)))
                    .and_then(|name| WorkCounterpartPartyRef::new(name).ok())
            }),
    )
}

/// `service` for one request that names the pair `pair`, and whether the
/// caller is told, beside Core's answer, that a sending half is not yet
/// carried. The service is marked for the caller as an observer of the
/// pair where the caller follows it at this door ([`observation_of`]),
/// and is as it came in every other case. The mark is set after the
/// binding and lives as long as this one request's service value.
///
/// A caller is told where it follows the pair the request names: a caller
/// the door marked here as an observer of it, and the host door's own
/// principal, which follows every pair, whether or not the door marked
/// it. No other caller is told. Both reads that name a pair stand on this
/// one answer.
async fn following(
    service: WorkGraphService,
    host: Option<&WorkOrderHost>,
    surface: &WorkgraphSurface<'_>,
    mob_id: &meerkat_mob::MobId,
    pair: &str,
) -> (WorkGraphService, bool) {
    match observation_of(host, surface, mob_id, pair).await {
        Some(observation) => (service.observing_orders(observation), true),
        None => (service, matches!(surface, WorkgraphSurface::HostStdin)),
    }
}

/// The acceptor `acceptor` with its member named by member id, where it is
/// Core's local designation of an owner by an agent key that names a
/// member. `None` where nothing changes: an acceptor that is no such
/// designation (a principal's key, the other side of an exchange, one this
/// function cannot read), and one whose key holds the member id already.
///
/// Two spellings of such a key are read:
///
/// - **A mob member's key**, `mob/<mob>/agent/<member>`. Its member part is
///   read as a member's name or as a member id
///   ([`crate::member_comms_id::work_order_acceptor_member_id`]) and the key
///   is written again with the member id, in the mob the key names.
/// - **An agent key that holds a name alone**, with no mob before it: what
///   a member writes as the owner of an item it claims as itself. It names
///   the member of this surface's mob (`mob`) that its id names, read in
///   the same way, and is written as that member's key. An id that forms no
///   member key (it holds a slash) names no member and is left as written,
///   and so is every such key on a surface that states no mob.
///
/// A member is seated under a member id, and acts by the key that holds
/// it. Core pins the acceptor of an order under the key the offer named,
/// and tells an order's parties by that key. An offer whose key held a
/// name that is no member id named no member, and was answered
/// `authority_not_live`. An offer to an agent key that held a name alone
/// was admitted and named nobody: Core takes a key that has not the mob's
/// agent form for an owner outside any mob, asks the host nothing about
/// it, and stores the order under it with no seat, and no caller can act
/// as that party. The order door and a member's own offer tool both ask
/// this before Core reads the acceptor, so the order is stored under the
/// key the member acts by.
///
/// It reads the acceptor's own words and the mob of the surface it was
/// given on, and nothing else: no roster, no caller. What may be offered to
/// the member the key then names is decided after it, by the same checks as
/// for a key that held the member id.
pub(crate) fn acceptor_by_member_id(
    mob: Option<&meerkat_mob::MobId>,
    acceptor: &Value,
) -> Option<Value> {
    let designation = serde_json::from_value::<WorkOrderDesignation>(acceptor.clone()).ok()?;
    let WorkOrderDesignation::Local { key, .. } = &designation else {
        return None;
    };
    let key = match key.as_mob_agent() {
        Some(owner) => {
            let member =
                crate::member_comms_id::work_order_acceptor_member_id(owner.agent_identity);
            if member == owner.agent_identity {
                return None;
            }
            WorkOwnerKey::mob_agent(owner.mob_id, member.as_ref()).ok()?
        }
        // No member's name holds a slash (an identity's name may not, and
        // no member id does), and the name rule would spell one: such an id
        // names no member.
        None if key.kind == meerkat::WorkOwnerKind::Agent && !key.id.contains('/') => {
            let member = crate::member_comms_id::work_order_acceptor_member_id(&key.id);
            WorkOwnerKey::mob_agent(mob?.as_str(), member.as_ref()).ok()?
        }
        None => return None,
    };
    serde_json::to_value(WorkOrderDesignation::local(key)).ok()
}

/// Name the acceptor of the offer `object` by member id, in place
/// ([`acceptor_by_member_id`]): the member form lowered by
/// [`lower_member_acceptor`] and Core's own designation alike, the latter
/// with an agent key that holds a name alone read in this door's mob
/// `mob_id`.
fn name_the_acceptor_by_member_id(mob_id: &meerkat_mob::MobId, object: &mut Map<String, Value>) {
    let named = object
        .get("acceptor")
        .and_then(|acceptor| acceptor_by_member_id(Some(mob_id), acceptor));
    if let Some(acceptor) = named {
        object.insert("acceptor".to_string(), acceptor);
    }
}

/// Lower `acceptor: {kind: "member", member}` to an owner key of this mob
/// that holds `member` as it was written, in place: a member's name or a
/// member id, which [`name_the_acceptor_by_member_id`] reads next. Any
/// other form is Core's own and is left as it is. A `member` that holds a
/// slash forms no owner key and is refused as invalid params: no member's
/// name holds one (an identity's name may not, and no member id does).
fn lower_member_acceptor(
    mob_id: &meerkat_mob::MobId,
    object: &mut Map<String, Value>,
) -> Result<(), JsonRpcError> {
    let Some(acceptor) = object.get("acceptor").and_then(Value::as_object) else {
        return Ok(());
    };
    if acceptor.get("kind").and_then(Value::as_str) != Some("member") {
        return Ok(());
    }
    let member = acceptor
        .get("member")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid_params("acceptor.member must be a non-empty string"))?
        .to_string();
    if acceptor.len() != 2 {
        return Err(invalid_params(
            "acceptor of kind member takes member and nothing else",
        ));
    }
    let key = meerkat_mob::lower_agent_identity_owner_key(
        mob_id,
        &meerkat_mob::AgentIdentity::from(member.as_str()),
    )
    .map_err(invalid_params)?;
    object.insert(
        "acceptor".to_string(),
        to_result_value(&WorkOrderDesignation::local(key)),
    );
    Ok(())
}

/// Offer to a member the caller may not see as an offer to a name no member
/// holds: the acceptor's key, in whichever form the request named it (by
/// member name, lowered above, or as Core's own designation), is exchanged
/// for the key of a fresh name of this mob.
///
/// The door answers nothing itself. Core then answers this request exactly
/// as it answers that name: its one refusal about an acceptor where the
/// request would otherwise commit, and whatever it refuses first (an item
/// the caller does not hold, another revision, a used key) where it would
/// not. So no answer, and no pair of answers, tells the caller that the
/// member exists. An acceptor this door cannot read is left as it is, for
/// Core to refuse.
fn offer_an_unseen_member_as_nobody(
    mob_id: &meerkat_mob::MobId,
    surface: &WorkgraphSurface<'_>,
    object: &mut Map<String, Value>,
) {
    let Some(designation) = object
        .get("acceptor")
        .and_then(|acceptor| serde_json::from_value::<WorkOrderDesignation>(acceptor.clone()).ok())
    else {
        return;
    };
    let WorkOrderDesignation::Local { key, .. } = &designation else {
        return;
    };
    let Some(member) = key
        .as_mob_agent()
        .filter(|owner| owner.mob_id == mob_id.as_str())
        .map(|owner| owner.agent_identity.to_string())
    else {
        return;
    };
    if !hidden_from_caller(surface, &member) {
        return;
    }
    let mut nonce = uuid::Uuid::new_v4().simple().to_string();
    nonce.truncate(16);
    let nobody = meerkat_mob::AgentIdentity::from(format!("{member}-{nonce}").as_str());
    if let Ok(key) = meerkat_mob::lower_agent_identity_owner_key(mob_id, &nobody) {
        object.insert(
            "acceptor".to_string(),
            to_result_value(&WorkOrderDesignation::local(key)),
        );
    }
}

/// The ids, among the orders `orders` of a list that names the pair
/// `pair`, of the sending halves whose offer the host's carrier has not
/// carried to the other side. A caller that follows the pair is told that
/// much of an order it reads, and nothing of why ([`following`] says who
/// is told): the cause is on the exchange's read, at the host's own door.
fn not_yet_carried_among(host: Option<&WorkOrderHost>, pair: &str, orders: &Value) -> Vec<Value> {
    let Some(host) = host else {
        return Vec::new();
    };
    let waiting = host.offers_not_carried(pair);
    orders
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|order| order.get("id"))
        .filter(|id| {
            id.as_str()
                .is_some_and(|id| waiting.iter().any(|waits| waits == id))
        })
        .cloned()
        .collect()
}

/// Whether the caller may not see `member`: on the console, a member the
/// caller's access view hides.
fn hidden_from_caller(surface: &WorkgraphSurface<'_>, member: &str) -> bool {
    matches!(
        surface,
        WorkgraphSurface::Console { access: Some(view), .. } if view.hides_agent(member)
    )
}

/// The access view the door's caller came with: none on the host's own
/// door. The console's request route hands this door a view of every
/// caller.
fn caller_view<'a>(surface: &WorkgraphSurface<'a>) -> Option<&'a crate::access::AccessView> {
    match surface {
        WorkgraphSurface::HostStdin => None,
        WorkgraphSurface::Console { access, .. } => *access,
    }
}

/// Whether a caller is shown the member `member` of the mob `view` is its
/// view of: a viewer reads a member's private state only where its view
/// shows it the member. A view shows a member where it holds an agent of
/// exactly its own mob under the name
/// ([`crate::access::AccessView::knows_own_agent`], which never answers
/// for the member of a nested mob that the name spells) and does not hide
/// that agent ([`crate::access::AccessView::hides_agent`]). A caller that
/// came with no view is shown every member: the host's own door comes
/// with none, and the console's request route hands these doors a view of
/// every caller.
///
/// This is the one place the question is decided, for the order door and
/// for the host's read of its exchange.
pub(super) fn shown_the_member(view: Option<&crate::access::AccessView>, member: &str) -> bool {
    view.is_none_or(|view| view.knows_own_agent(member) && !view.hides_agent(member))
}

/// Refuse an offer to a member of this door's mob that is private to a
/// person: such a member is no party of an order, as it is no target of
/// other WorkGraph work, and the admission's own refusal says so
/// ([`WorkGraphAdmission::refuse_private_member_target`]). The answer is
/// the WorkGraph's for such a member, by its kind. A viewer reads a
/// member's private state only where its view shows it the member
/// ([`shown_the_member`]): for every other caller the door answers
/// nothing, and Core answers the request as it answers a name no member
/// holds, by what the host answers it about such a member. An acceptor
/// this door cannot read, and one that is no member of this mob, are left
/// for Core.
async fn refuse_a_private_acceptor(
    admission: &WorkGraphAdmission,
    surface: &WorkgraphSurface<'_>,
    object: &Map<String, Value>,
) -> Result<(), JsonRpcError> {
    let Some(WorkOrderDesignation::Local { key, .. }) = object
        .get("acceptor")
        .and_then(|acceptor| serde_json::from_value::<WorkOrderDesignation>(acceptor.clone()).ok())
    else {
        return Ok(());
    };
    let target = meerkat::GoalAttentionTarget::Owner { owner_key: key };
    match admission.refuse_private_member_target(&target).await {
        Ok(()) => Ok(()),
        Err(WorkGraphAdmissionError::PrivateMember { member }) => {
            if !shown_the_member(caller_view(surface), &member) {
                return Ok(());
            }
            Err(JsonRpcError {
                code: -32602,
                message: format!(
                    "Invalid params: member '{member}' is private to a person and is built \
                     without WorkGraph tools, so no work order may be offered to it"
                ),
                data: Some(json!({
                    "kind": super::workgraph_methods::PRIVATE_MEMBER_WORKGRAPH_TARGET_KIND,
                    "member": member,
                })),
            })
        }
        Err(other) => Err(super::workgraph_methods::admission_error_to_rpc(other)),
    }
}

/// Handle one of the order doors on the mob `admission` serves. `host` is
/// the host's part of work orders, where a launch bound one: the door asks
/// it which pair a read names and whether its caller follows that pair.
pub(crate) async fn handle_work_order_method(
    service: Option<&WorkGraphService>,
    admission: &WorkGraphAdmission,
    facts: Option<Arc<dyn WorkOrderHostFacts>>,
    host: Option<&WorkOrderHost>,
    surface: WorkgraphSurface<'_>,
    method: &str,
    params: &Value,
) -> Result<Value, JsonRpcError> {
    if !WORK_ORDER_READ_METHODS.contains(&method) && !WORK_ORDER_MUTATE_METHODS.contains(&method) {
        return Err(method_not_found());
    }
    let Some(service) = service else {
        return Err(super::workgraph_methods::workgraph_unavailable_error());
    };
    let mob_id = admission.mob_handle().definition().id.clone();
    let mut object = params_object(params)?;
    if method == "meta/workgraph/orders/pairs" {
        if let Some(unknown) = object.keys().next() {
            return Err(invalid_params(format!("unknown field `{unknown}`")));
        }
        return Ok(followed_pairs(host, &surface, &mob_id).await);
    }
    let service = bound_service(service, &surface, facts)
        .await
        .map_err(order_error_to_rpc)?;
    match method {
        "meta/workgraph/orders/offer" => {
            let key = operation_key(&mut object)?;
            // The other side's order is set by host code that admits a
            // counterpart's offer, never by a door caller.
            if object.contains_key("counterpart_order") {
                return Err(invalid_params("counterpart_order is not accepted"));
            }
            lower_member_acceptor(&mob_id, &mut object)?;
            // Before the door's own checks of the acceptor: they read the
            // member the key names, as Core does.
            name_the_acceptor_by_member_id(&mob_id, &mut object);
            offer_an_unseen_member_as_nobody(&mob_id, &surface, &mut object);
            refuse_a_private_acceptor(admission, &surface, &object).await?;
            let request: OfferWorkOrderRequest = serde_json::from_value(Value::Object(object))
                .map_err(|error| invalid_params(format!("the offer is invalid: {error}")))?;
            // The paired path is not served: an order offered to the
            // counterpart of an exchange would be delivered by nothing.
            // Decided on the designation as it parsed, in whatever form
            // the request spelled it (an object, or the sequence form the
            // same type also reads).
            if !request.acceptor.is_local() {
                return Err(invalid_params(
                    "acceptor of kind counterpart is not accepted: no order crosses mobs through this door",
                ));
            }
            let outcome = service
                .offer_order(request, key)
                .await
                .map_err(order_error_to_rpc)?;
            Ok(to_result_value(&outcome))
        }
        // One input of the caller's on an order that exists. The method
        // names the input's kind; what the request holds beside the key,
        // the order and the version that was read is the input's own
        // members, as Core spells them, and Core refuses any other.
        "meta/workgraph/orders/withdraw"
        | "meta/workgraph/orders/accept"
        | "meta/workgraph/orders/decline"
        | "meta/workgraph/orders/close"
        | "meta/workgraph/orders/sever" => {
            let key = operation_key(&mut object)?;
            let order_id: WorkOrderId = serde_json::from_value(
                object
                    .remove("order_id")
                    .ok_or_else(|| invalid_params("order_id is required"))?,
            )
            .map_err(|error| invalid_params(format!("order_id is invalid: {error}")))?;
            let expected_version = object
                .remove("expected_version")
                .and_then(|value| value.as_u64())
                .ok_or_else(|| {
                    invalid_params("expected_version is required: the order version that was read")
                })?;
            if object.contains_key("kind") {
                return Err(invalid_params(
                    "kind is not accepted: the method names the input",
                ));
            }
            let kind = method.rsplit('/').next().unwrap_or_default();
            object.insert("kind".to_string(), json!(kind));
            let input: WorkOrderInput = serde_json::from_value(Value::Object(object))
                .map_err(|error| invalid_params(format!("the {kind} is invalid: {error}")))?;
            let request = WorkOrderInputRequest::new(order_id, expected_version, input);
            let outcome = service
                .order_input(request, key)
                .await
                .map_err(order_error_to_rpc)?;
            Ok(to_result_value(&outcome))
        }
        "meta/workgraph/orders/get" => {
            let order_id: WorkOrderId = serde_json::from_value(
                object
                    .remove("order_id")
                    .ok_or_else(|| invalid_params("order_id is required"))?,
            )
            .map_err(|error| invalid_params(format!("order_id is invalid: {error}")))?;
            // The pair whose orders the caller follows, where the request
            // names one.
            let followed = match object.remove("exchange") {
                None | Some(Value::Null) => None,
                Some(Value::String(pair)) => Some(pair),
                Some(_) => {
                    return Err(invalid_params("exchange must be a string: a pair's id"));
                }
            };
            if let Some(unknown) = object.keys().next() {
                return Err(invalid_params(format!("unknown field `{unknown}`")));
            }
            let (service, told) = match followed.as_deref() {
                Some(pair) => following(service, host, &surface, &mob_id, pair).await,
                None => (service, false),
            };
            let order = service
                .get_order(&order_id)
                .await
                .map_err(order_error_to_rpc)?;
            let mut read = to_result_value(&order);
            // To a caller that follows the pair the read names (one the
            // door marked as an observer of it, and the host door's own
            // principal), the read says of a sending half the host's
            // carrier has not carried to the other side that it is not yet
            // carried, and nothing of why. No other caller is told: a
            // console operator who does not follow the pair reads the
            // order as without the pair.
            if told
                && let (Some(pair), Some(host)) = (followed.as_deref(), host)
                && host
                    .offers_not_carried(pair)
                    .iter()
                    .any(|waits| waits == order_id.as_str())
                && let Some(read) = read.as_object_mut()
            {
                read.insert("not_yet_carried".to_string(), json!(true));
            }
            Ok(read)
        }
        "meta/workgraph/orders/list" | "meta/workgraph/orders/pending" => {
            // `all` is the list's own word for every order of the mob. It
            // is no member of Core's filter: the pending list, which is
            // the caller's own by its meaning, refuses it as any unknown
            // field.
            let every = method == "meta/workgraph/orders/list"
                && match object.remove("all") {
                    None | Some(Value::Null) => false,
                    Some(Value::Bool(all)) => all,
                    Some(_) => return Err(invalid_params("all must be a boolean")),
                };
            let mut filter: WorkOrderFilter = if method == "meta/workgraph/orders/pending" {
                // What is still offered, in the part the caller names:
                // `acceptor` (offered to the caller) or `offerer` (offered by
                // it, the default for a door caller, which accepts nothing).
                let role = match object.remove("role").as_ref().and_then(Value::as_str) {
                    None | Some("offerer") => WorkOrderRole::Offerer,
                    Some("acceptor") => WorkOrderRole::Acceptor,
                    Some(other) => {
                        return Err(invalid_params(format!(
                            "role '{other}' is unsupported (allowed: offerer, acceptor)"
                        )));
                    }
                };
                let mut filter: WorkOrderFilter = serde_json::from_value(Value::Object(object))
                    .map_err(|error| invalid_params(format!("the filter is invalid: {error}")))?;
                filter.mine = Some(role);
                filter.states = [WorkOrderState::Offered].into_iter().collect();
                filter
            } else {
                serde_json::from_value(Value::Object(object))
                    .map_err(|error| invalid_params(format!("the filter is invalid: {error}")))?
            };
            filter.realm_id = None;
            if every {
                // The caller that reads any one order by its id is the one
                // that is listed them: an operator of the host. Any other
                // caller is refused the grant an operator holds, in the
                // console's own words for a refused grant, before an order
                // is read. The mark is judged at this request, so a cursor
                // of an earlier page grants nothing.
                if !door_operator(&surface) {
                    return Err(crate::http_console::member_access_denied(
                        crate::access::ACTION_RUNTIME_ADMIN,
                        None,
                    ));
                }
                // A pair's orders are followed, reduced, by a list that
                // names the pair and nothing else.
                if filter.exchange.is_some() {
                    return Err(invalid_params(
                        "all is not accepted with exchange: a pair is followed without it",
                    ));
                }
            }
            // A list that names a pair is the follower's page where the
            // caller follows that pair at this door. Core serves a filter
            // that selects by anything else as without the mark, and the
            // pending list asks for the caller's own part.
            let pair_named = (method == "meta/workgraph/orders/list")
                .then_some(filter.exchange.as_ref())
                .flatten()
                .map(|exchange| exchange.as_str().to_string());
            let (service, told) = match filter.exchange.as_ref() {
                Some(exchange) if method == "meta/workgraph/orders/list" => {
                    following(service, host, &surface, &mob_id, exchange.as_str()).await
                }
                _ => (service, false),
            };
            // Every order of the mob is Core's page for an operator the
            // host marked, which the door did above where its caller is
            // one; the caller's own orders otherwise.
            let page = if every {
                service.operator_orders_page(filter).await
            } else {
                service.orders_page(filter).await
            };
            let (orders, next_cursor) = page.map_err(order_error_to_rpc)?;
            let orders = to_result_value(&orders);
            // To a caller that follows the pair the list names (one the
            // door marked as an observer of it, and the host door's own
            // principal), the list names, beside its orders, those among
            // them the host's carrier has not carried to the other side
            // (`not_yet_carried`), and nothing of why. The member is left
            // out where there is none, and for every other caller.
            let not_yet_carried = pair_named
                .as_deref()
                .filter(|_| told)
                .map(|pair| not_yet_carried_among(host, pair, &orders))
                .unwrap_or_default();
            let mut answer = json!({ "orders": orders, "next_cursor": next_cursor });
            if !not_yet_carried.is_empty()
                && let Some(answer) = answer.as_object_mut()
            {
                answer.insert("not_yet_carried".to_string(), Value::Array(not_yet_carried));
            }
            Ok(answer)
        }
        _ => Err(method_not_found()),
    }
}

/// Listing exchange declarations asks only whether the caller follows each
/// pair. It does not read an item or act on an order as a party.
async fn followed_pairs(
    host: Option<&WorkOrderHost>,
    surface: &WorkgraphSurface<'_>,
    mob_id: &meerkat_mob::MobId,
) -> Value {
    let mut pairs = Vec::new();
    if let Some(host) = host {
        let rows = host
            .exchange()
            .await
            .map(|exchange| exchange.carried_rows())
            .unwrap_or_default();
        for row in rows {
            let side = if row.offerer_mob == mob_id.as_str() {
                "offerer"
            } else if row.acceptor_mob == mob_id.as_str() {
                "acceptor"
            } else {
                continue;
            };
            let offering = meerkat_mob::MobId::from(row.offerer_mob.as_str());
            let accepting = meerkat_mob::MobId::from(row.acceptor_mob.as_str());
            if follows(surface, host.launch_mob_id(), &offering, &accepting) {
                pairs.push(json!({
                    "pair": row.pair,
                    "label": row.label,
                    "offerer_mob": row.offerer_mob,
                    "acceptor_mob": row.acceptor_mob,
                    "side": side,
                }));
            }
        }
    }
    json!({ "pairs": pairs })
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use crate::work_order_exchange::{CarriedOfferers, CarriedRow};

    #[test]
    fn a_used_offer_key_without_a_receipt_stays_a_plain_workgraph_error() {
        let error = WorkOrderError::from(meerkat::WorkGraphError::Conflict(
            "work order admission key `offer-1` is already used".to_string(),
        ));
        let detail = error.to_string();
        let rpc = order_error_to_rpc(error);

        assert_eq!(rpc.code, WORKGRAPH_ERROR_CODE);
        assert_eq!(rpc.message, detail);
        assert_eq!(
            rpc.data,
            Some(json!({ "kind": "workgraph_error", "detail": detail }))
        );
    }

    #[tokio::test]
    async fn item_membership_and_order_actor_come_from_the_same_door_principal() {
        use meerkat::{WorkGraphAudienceGrant, WorkGraphAudienceMembership, WorkGraphError};

        struct Membership(WorkOwnerKey);

        #[async_trait::async_trait]
        impl WorkGraphAudienceMembership for Membership {
            async fn grant_for(
                &self,
                caller: &WorkOwnerKey,
            ) -> Result<WorkGraphAudienceGrant, WorkGraphError> {
                Ok(if caller == &self.0 {
                    WorkGraphAudienceGrant::host()
                } else {
                    WorkGraphAudienceGrant::outside_every_audience()
                })
            }
        }

        let reader = WorkOwnerKey::principal("reader").expect("reader principal");
        let graph = crate::workgraph_wiring::ephemeral_workgraph_service("desk")
            .with_audience_membership(Arc::new(Membership(reader.clone())));
        let console = |authenticated_principal| WorkgraphSurface::Console {
            authenticated_principal,
            person: None,
            access: None,
        };
        let signed_in = bound_service(&graph, &console(Some("reader")), None)
            .await
            .expect("a signed-in reader");
        assert_eq!(
            signed_in.bound_actor().and_then(WorkActor::owner_key),
            Some(&reader)
        );
        assert_eq!(signed_in.audience_grant(), &WorkGraphAudienceGrant::host());

        let host = bound_service(&signed_in, &WorkgraphSurface::HostStdin, None)
            .await
            .expect("the host principal");
        assert_eq!(
            host.bound_actor().and_then(WorkActor::owner_key),
            door_principal(&WorkgraphSurface::HostStdin).as_ref()
        );
        assert_eq!(
            host.audience_grant(),
            &WorkGraphAudienceGrant::outside_every_audience()
        );
        assert!(matches!(
            bound_service(&signed_in, &console(None), None).await,
            Err(WorkOrderError::Refused(WorkOrderRefusal::ActorRequired))
        ));
    }

    /// A console caller the door has no access view of follows no pair,
    /// whichever of the pair's mobs is the launch mob: the entitlement is
    /// asked on the caller's view, and a view that cannot be asked is
    /// nobody's. The host door's own principal follows every pair.
    ///
    /// No row sets one mob's `workgraph.view` against another's: the
    /// action names no resource, so the rules give or refuse it for the
    /// whole host, and a rule's `mobs` never decides it. What tells two
    /// mobs apart for a caller is the address of each, which the rows of
    /// the console's request door show.
    #[test]
    fn a_console_caller_the_door_has_no_access_view_of_follows_no_pair() {
        let launch = meerkat_mob::MobId::from("launch");
        let other = meerkat_mob::MobId::from("other");
        let console = WorkgraphSurface::Console {
            authenticated_principal: Some("someone@example.test"),
            person: None,
            access: None,
        };
        for (offering, accepting) in [(&launch, &other), (&other, &launch)] {
            assert!(
                !follows(&console, &launch, offering, accepting),
                "a console caller with no access view follows the pair from {offering} to \
                 {accepting}"
            );
            assert!(
                follows(&WorkgraphSurface::HostStdin, &launch, offering, accepting),
                "the host door's principal does not follow the pair from {offering} to \
                 {accepting}"
            );
        }
    }

    /// A row from the mob `desk` that lets `offerers` offer to `teller` of
    /// the mob `vault`.
    fn a_row(offerers: CarriedOfferers) -> CarriedRow {
        CarriedRow {
            pair: "desk-to-vault".to_string(),
            label: None,
            generation: 1,
            offerer_mob: "desk".to_string(),
            offerers,
            acceptor_mob: "vault".to_string(),
            acceptor: "teller".to_string(),
            disclose: std::collections::BTreeSet::new(),
        }
    }

    /// The key of the member `name` of the mob `mob`.
    fn member(mob: &str, name: &str) -> WorkOwnerKey {
        meerkat_mob::lower_agent_identity_owner_key(
            &meerkat_mob::MobId::from(mob),
            &meerkat_mob::AgentIdentity::from(name),
        )
        .expect("a member's key")
    }

    /// A party goes under a name on the other side of a pair, and so to a
    /// caller who follows the pair, only as a member of the offering mob
    /// that the row admits, by its name there. A member of that mob the
    /// row does not admit, a member of another mob that holds an admitted
    /// name, and a principal go under none: each reads under the one fixed
    /// reference. A row of every member admits every member of the
    /// offering mob, and no party of another mob.
    #[test]
    fn a_party_is_named_to_the_other_side_only_as_a_member_the_row_admits() {
        let named = a_row(CarriedOfferers::Named(vec!["liaison".to_string()]));
        let every = a_row(CarriedOfferers::EveryMember);
        let host = WorkOwnerKey::principal("host").expect("a principal's key");

        assert_eq!(
            named_to_the_other_side(&member("desk", "liaison"), &named).as_deref(),
            Some("liaison"),
            "a member the row admits goes under its name in its mob"
        );
        assert_eq!(
            named_to_the_other_side(&member("desk", "clerk"), &named),
            None,
            "a member of the offering mob the row does not admit goes under a name"
        );
        assert_eq!(
            named_to_the_other_side(&member("vault", "liaison"), &named),
            None,
            "a member of another mob that holds an admitted name goes under a name"
        );
        assert_eq!(
            named_to_the_other_side(&host, &named),
            None,
            "a principal goes under a name"
        );

        assert_eq!(
            named_to_the_other_side(&member("desk", "clerk"), &every).as_deref(),
            Some("clerk"),
            "under a row of every member, a member of the offering mob goes under its name"
        );
        assert_eq!(
            named_to_the_other_side(&member("vault", "clerk"), &every),
            None,
            "under a row of every member, a member of another mob goes under a name"
        );
        assert_eq!(
            named_to_the_other_side(&host, &every),
            None,
            "under a row of every member, a principal goes under a name"
        );
    }
}
