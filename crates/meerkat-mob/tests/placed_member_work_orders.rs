//! Work order tools of a member placed on another host.
//!
//! A placed member's host forwards four work order tools to the controlling
//! host as requests on the member upcall lane. These rows drive that lane
//! from outside: the controlling mob is a real one with a WorkGraph service,
//! the member host is the scripted peer, and the member is the probe
//! endpoint the scripted host named as member `b2`. A request is written in
//! its wire form (JSON) and sent under the member's own key, so the rows
//! read what the controlling host answers and what its work graph holds.
//!
//! Two host choices stand between a mob and these tools, and each has one
//! function here, so that a row states which of them it made:
//!
//! - [`declare_placed_work_order_tools`]: the controlling host declares the
//!   profiles whose placed members get the tools.
//! - [`member_host_that_serves_work_orders`]: the member host declares that
//!   it serves them.

#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::sync::Arc;
use std::time::Duration;

use meerkat::WorkOrderHostFacts as _;
use meerkat_core::comms::TrustedPeerDescriptor;
use meerkat_mob::runtime::bridge_protocol::{
    BridgeRejectionCause, BridgeReply, MemberOperatorOp, MemberOperatorOutcome,
};
use serde_json::{Value, json};
use support::{
    MemberOperatorRequesterResidency, REAL_COMMS_TEST_LOCK, create_controlling_mob_with_builder,
    member_identity_of, placed_spawn_spec, raw_member_operator_command_at,
    spawn_peer_comms_endpoint, spawn_scripted_host_peer, spawn_scripted_member_turn_responder,
};

const REPLY_TIMEOUT: Duration = Duration::from_secs(30);
const PROFILE: &str = "worker";
const PLACED: &str = "b2";
const OFFERER: &str = "lead";

/// The controlling host declares that members of [`PROFILE`] get the work
/// order tools where they are placed on another host.
fn declare_placed_work_order_tools(builder: meerkat_mob::MobBuilder) -> meerkat_mob::MobBuilder {
    builder.with_placed_member_work_order_tools([PROFILE])
}

/// A scripted member host that declares it serves work order tools: its
/// bind reply and its status replies carry the member work orders
/// capability, which MobMachine records for the host and requires of a
/// placed spawn whose profile was declared.
async fn member_host_that_serves_work_orders(name: &str) -> support::ScriptedHostPeer {
    let scripted = spawn_scripted_host_peer(name).await;
    scripted.declare_member_work_orders();
    scripted
}

/// The host's WorkGraph service, as a host hands it to its mobs.
fn host_workgraph() -> meerkat::WorkGraphService {
    meerkat::WorkGraphService::with_scope(
        Arc::new(meerkat::MemoryWorkGraphStore::new()),
        "orders-host-realm",
        meerkat::WorkNamespace::new("orders").expect("namespace"),
    )
}

fn input_key(text: &str) -> meerkat::WorkAdmissionKey {
    meerkat::WorkAdmissionKey::new(text).expect("input key")
}

/// What the rows hold of one controlling mob with one placed member.
struct Orders {
    scripted: support::ScriptedHostPeer,
    controlling: support::ControllingMob,
    workgraph: meerkat::WorkGraphService,
    host_id: String,
    /// The probe endpoint that IS member `b2` (roster-recorded key).
    member: Arc<support::PeerCommsEndpoint>,
    supervisor: TrustedPeerDescriptor,
    /// The member's current residency, as its requests are signed.
    residency: Residency,
}

/// The residency a member request is signed under: one incarnation of the
/// member on its host.
#[derive(Clone)]
struct Residency {
    generation: u64,
    fence_token: u64,
    host_binding_generation: u64,
    member_session_id: String,
}

/// Which of the two host choices a row made.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Declared {
    /// The controlling host declared the profile and the member host
    /// serves the tools.
    Both,
    /// Neither: a deployment that configures nothing.
    Nothing,
}

fn configured(
    workgraph: meerkat::WorkGraphService,
    declared: Declared,
) -> impl FnOnce(meerkat_mob::MobBuilder) -> meerkat_mob::MobBuilder {
    move |builder| {
        let builder = builder.with_workgraph_service(Some(workgraph));
        match declared {
            Declared::Both => declare_placed_work_order_tools(builder),
            Declared::Nothing => builder,
        }
    }
}

async fn orders(label: &str, declared: Declared) -> Orders {
    let workgraph = host_workgraph();
    let controlling =
        create_controlling_mob_with_builder(label, configured(workgraph.clone(), declared)).await;
    let scripted = match declared {
        Declared::Both => member_host_that_serves_work_orders(&format!("{label}-host")).await,
        Declared::Nothing => spawn_scripted_host_peer(&format!("{label}-host")).await,
    };
    let report = controlling.bind_scripted(&scripted).await;

    let member =
        Arc::new(spawn_peer_comms_endpoint(&format!("{label}-member-{PLACED}"), true, None).await);
    scripted.script_member_identity(PLACED, member_identity_of(&member));
    controlling
        .handle
        .spawn_spec(placed_spawn_spec(PROFILE, PLACED, &report.host_id))
        .await
        .expect("the placed spawn commits");

    let supervisor = controlling
        .handle
        .routable_supervisor_peer()
        .await
        .expect("routable supervisor bridge peer");
    member.trust(supervisor.clone()).await;

    let mut orders = Orders {
        scripted,
        controlling,
        workgraph,
        host_id: report.host_id,
        member,
        supervisor,
        residency: Residency {
            generation: 0,
            fence_token: 0,
            host_binding_generation: 0,
            member_session_id: String::new(),
        },
    };
    orders.residency = orders.current_residency().await;
    orders
}

impl Orders {
    /// The member's residency as its host's latest materialization of it
    /// and the mob's status state it.
    async fn current_residency(&self) -> Residency {
        let binding = self
            .scripted
            .received_materialize_payloads()
            .into_iter()
            .rev()
            .find(|payload| payload.spec.agent_identity == PLACED)
            .expect("the member's materialization carries its residency");
        let member_session_id = self
            .controlling
            .handle
            .member_status(&meerkat_mob::AgentIdentity::from(PLACED))
            .await
            .expect("the placed member's status")
            .current_session_id
            .expect("the placed member has a member session")
            .to_string();
        Residency {
            generation: binding.generation,
            fence_token: binding.fence_token,
            host_binding_generation: binding.binding_generation,
            member_session_id,
        }
    }

    /// One member request in its wire form, signed residency as the member
    /// host stamps it, carrying `op` exactly as written.
    fn request_as(
        &self,
        agent_identity: &str,
        residency: &Residency,
        request_id: &str,
        op: Value,
    ) -> Value {
        let mut command = serde_json::to_value(raw_member_operator_command_at(
            MemberOperatorRequesterResidency {
                agent_identity,
                generation: residency.generation,
                fence_token: residency.fence_token,
                host_id: &self.host_id,
                host_binding_generation: residency.host_binding_generation,
                member_session_id: &residency.member_session_id,
            },
            request_id,
            MemberOperatorOp::ListMembers,
        ))
        .expect("the request encodes");
        command["op"] = op;
        command
    }

    /// Send `op` as the placed member and read the controlling host's reply.
    async fn ask(&self, request_id: &str, op: Value) -> BridgeReply {
        self.member
            .send_bridge_params_raw(
                &self.supervisor,
                self.request_as(PLACED, &self.residency, request_id, op),
                REPLY_TIMEOUT,
            )
            .await
            .expect("the controlling host answers")
    }

    /// Restart the controlling host with `declared`, answering the placed
    /// member's part of the shutdown on its endpoint.
    async fn restart_controlling_host(mut self, declared: Declared) -> Self {
        let responder = spawn_scripted_member_turn_responder(Arc::clone(&self.member));
        self.controlling = self
            .controlling
            .restart_with_builder(configured(self.workgraph.clone(), declared))
            .await;
        responder.shutdown_and_join().await;
        self.supervisor = self
            .controlling
            .handle
            .routable_supervisor_peer()
            .await
            .expect("the restarted supervisor's peer");
        self.member.trust(self.supervisor.clone()).await;
        self
    }

    /// The spec the member host was last sent for `member`, as written.
    fn spec_written_for(&self, member: &str) -> Value {
        let spec = self
            .scripted
            .received_materialize_payloads()
            .into_iter()
            .rev()
            .find(|payload| payload.spec.agent_identity == member)
            .unwrap_or_else(|| panic!("the materialization of {member}"))
            .spec;
        serde_json::to_value(&spec).expect("the spec encodes")
    }

    fn mob_id(&self) -> &meerkat_mob::MobId {
        &self.controlling.mob_id
    }

    fn owner_key(&self, member: &str) -> meerkat::WorkOwnerKey {
        meerkat_mob::lower_agent_identity_owner_key(
            self.mob_id(),
            &meerkat_mob::AgentIdentity::from(member),
        )
        .expect("a mob member's owner key")
    }

    /// The seat the mob gives `member` now, if it gives one.
    async fn seat_of(&self, member: &str) -> Option<meerkat::WorkMemberSeat> {
        match self
            .controlling
            .handle
            .work_order_host_facts()
            .member_seat(&self.owner_key(member))
            .await
        {
            meerkat::WorkMemberSeatFact::Seated(seat) => Some(seat),
            _ => None,
        }
    }

    /// Spawn a local member and answer the mob's WorkGraph service bound to
    /// it in its seat, with the mob's own answers: what the mob runtime
    /// gives a member it builds.
    async fn local_member_service(&self, member: &str) -> meerkat::WorkGraphService {
        let mut spec = meerkat_mob::SpawnMemberSpec::new(PROFILE, member);
        spec.runtime_mode = Some(meerkat_mob::MobRuntimeMode::TurnDriven);
        self.controlling
            .handle
            .spawn_spec(spec)
            .await
            .expect("the local member spawns");
        let seat = self
            .seat_of(member)
            .await
            .expect("a local member has a seat");
        let actor = meerkat::WorkActor::mob_member(self.owner_key(member), seat)
            .expect("the local member's actor");
        meerkat_mob::mob_scoped_workgraph_service(&self.workgraph, self.mob_id())
            .expect("the mob's scope")
            .expect("the mob has a WorkGraph service")
            .bound_to(actor)
            .with_order_host_facts(Arc::new(self.controlling.handle.work_order_host_facts()))
    }

    /// How many request rows the member upcall ledger holds for this mob.
    async fn ledger_rows(&self) -> usize {
        self.controlling
            .storage_metadata
            .list_member_operator_requests(self.mob_id())
            .await
            .expect("the ledger lists")
            .len()
    }
}

fn assign_to(acceptor: &meerkat::WorkOwnerKey, title: &str) -> meerkat::OfferWorkOrderRequest {
    meerkat::OfferWorkOrderRequest::assign(
        meerkat::WorkOrderDesignation::local(acceptor.clone()),
        meerkat::ProposedWorkItem::new(title),
    )
}

fn committed(
    step: &str,
    outcome: Result<meerkat::WorkOrderOutcome, meerkat::WorkOrderError>,
) -> meerkat::WorkOrderReceipt {
    match outcome {
        Ok(meerkat::WorkOrderOutcome::Committed { receipt, .. }) => receipt,
        other => panic!("{step}: expected a committed step, got {other:?}"),
    }
}

/// The tool outcome envelope of a completed member reply.
fn tool_outcome(what: &str, reply: &BridgeReply) -> Value {
    let BridgeReply::MemberOperatorReply(operator) = reply else {
        panic!("{what}: expected a member reply, got {reply:?}");
    };
    let MemberOperatorOutcome::Completed { result } = &operator.outcome else {
        panic!(
            "{what}: expected a completed reply, got {:?}",
            operator.outcome
        );
    };
    serde_json::from_str(result.as_str()).expect("the outcome envelope is JSON")
}

/// The tool's own answer of a completed member reply that succeeded.
fn answer(what: &str, reply: &BridgeReply) -> Value {
    let outcome = tool_outcome(what, reply);
    assert_eq!(outcome["kind"], json!("ok"), "{what}: {outcome}");
    assert_eq!(outcome["is_error"], json!(false), "{what}: {outcome}");
    serde_json::from_str(outcome["content"].as_str().expect("the tool's text"))
        .expect("the tool answers JSON")
}

/// The order service's refusal code of a completed member reply whose tool
/// call was refused.
fn refusal_code(what: &str, reply: &BridgeReply) -> String {
    let outcome = tool_outcome(what, reply);
    assert_eq!(outcome["kind"], json!("tool_error"), "{what}: {outcome}");
    outcome["data"]["refusal"]["code"]
        .as_str()
        .unwrap_or_else(|| panic!("{what}: the refusal carries its code: {outcome}"))
        .to_string()
}

/// The cause and text of a reply that rejected the request itself.
fn rejection(what: &str, reply: &BridgeReply) -> (BridgeRejectionCause, String) {
    match reply {
        BridgeReply::MemberOperatorReply(operator) => match &operator.outcome {
            MemberOperatorOutcome::Rejected { cause, reason } => (cause.clone(), reason.clone()),
            other => panic!("{what}: expected a rejected request, got {other:?}"),
        },
        BridgeReply::Rejected { cause, reason } => (cause.clone(), reason.clone()),
        other => panic!("{what}: expected a rejection, got {other:?}"),
    }
}

fn pending() -> Value {
    json!({"op": "work_order_pending"})
}

fn get(order: &meerkat::WorkOrderId) -> Value {
    json!({"op": "work_order_get", "order_id": order})
}

fn accept(order: &meerkat::WorkOrderId, version: u64, key: &str) -> Value {
    json!({
        "op": "work_order_accept",
        "order_id": order,
        "expected_version": version,
        "input_key": key,
    })
}

fn decline(order: &meerkat::WorkOrderId, version: u64, key: &str) -> Value {
    json!({
        "op": "work_order_decline",
        "order_id": order,
        "expected_version": version,
        "reason": {"code": "unspecified", "note": "no capacity this week"},
        "input_key": key,
    })
}

/// The ids of the orders a `workgraph_order_pending` answer lists.
fn listed(pending_answer: &Value) -> Vec<String> {
    pending_answer["rows"]
        .as_array()
        .unwrap_or_else(|| panic!("a pending answer lists rows: {pending_answer}"))
        .iter()
        .map(|row| {
            row["id"]
                .as_str()
                .expect("a row names its order")
                .to_string()
        })
        .collect()
}

/// The order as the offerer reads it.
async fn read_by(
    service: &meerkat::WorkGraphService,
    order: &meerkat::WorkOrderId,
) -> meerkat::WorkOrderRead {
    service
        .get_order(order)
        .await
        .expect("the offerer reads its order")
}

// ===========================================================================
// Offer to accept
// ===========================================================================

/// A member placed on another host is offered work by a colleague, finds
/// the offer among its pending orders, reads it and accepts it. The order
/// is then accepted by the member itself: its own owner key, in the seat
/// the mob placed it in. No request named any of that.
#[tokio::test(flavor = "multi_thread")]
async fn a_placed_member_reads_and_accepts_an_offer_as_itself() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let orders = orders("orders-accept", Declared::Both).await;
    let lead = orders.local_member_service(OFFERER).await;
    let placed_key = orders.owner_key(PLACED);

    let seat = orders
        .seat_of(PLACED)
        .await
        .expect("a placed member with the work order tools has a seat");
    assert_eq!(seat.member_generation, orders.residency.generation);

    let offered = committed(
        "the colleague's offer to the placed member",
        lead.offer_order(
            assign_to(&placed_key, "review the report"),
            input_key("offer-1"),
        )
        .await,
    );

    let listed_now = listed(&answer(
        "pending",
        &orders.ask("req-pending-1", pending()).await,
    ));
    assert_eq!(listed_now, vec![offered.order_id.to_string()]);

    let read = answer(
        "get",
        &orders.ask("req-get-1", get(&offered.order_id)).await,
    );
    assert_eq!(read["order"]["id"], json!(offered.order_id));
    assert_eq!(read["order"]["state"], json!("offered"));

    let accepted = answer(
        "accept",
        &orders
            .ask(
                "req-accept-1",
                accept(&offered.order_id, offered.order_version, "accept-1"),
            )
            .await,
    );
    assert_eq!(accepted["outcome"], json!("committed"), "{accepted}");

    let order = read_by(&lead, &offered.order_id).await;
    assert_eq!(order.state, meerkat::WorkOrderState::Accepted);
    assert_eq!(
        order.acceptor,
        meerkat::WorkOrderParty::mob_member(placed_key, seat).expect("the member's party"),
        "the acceptor is the placed member in its own seat"
    );
    assert!(
        listed(&answer(
            "pending",
            &orders.ask("req-pending-2", pending()).await
        ))
        .is_empty(),
        "an accepted order is pending no more"
    );
    assert_eq!(
        orders.ledger_rows().await,
        0,
        "a work order request spends no row of the member's operator ledger"
    );

    orders.scripted.shutdown();
}

/// A decline, with its reason, as the placed member.
#[tokio::test(flavor = "multi_thread")]
async fn a_placed_member_declines_an_offer_with_its_reason() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let orders = orders("orders-decline", Declared::Both).await;
    let lead = orders.local_member_service(OFFERER).await;
    let offered = committed(
        "the offer",
        lead.offer_order(
            assign_to(&orders.owner_key(PLACED), "review the appendix"),
            input_key("offer-1"),
        )
        .await,
    );

    let declined = answer(
        "decline",
        &orders
            .ask(
                "req-decline-1",
                decline(&offered.order_id, offered.order_version, "decline-1"),
            )
            .await,
    );
    assert_eq!(declined["outcome"], json!("committed"), "{declined}");
    let order = read_by(&lead, &offered.order_id).await;
    assert_eq!(order.state, meerkat::WorkOrderState::Declined);
    assert_eq!(orders.ledger_rows().await, 0);

    orders.scripted.shutdown();
}

// ===========================================================================
// Repeats
// ===========================================================================

/// The member's own key makes its accept exactly once. A second request
/// with the same key (a new request id, as after a lost reply) and the same
/// request id sent twice are each answered the first receipt as a replay,
/// and the order is written once.
#[tokio::test(flavor = "multi_thread")]
async fn the_same_input_key_replays_the_first_receipt() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let orders = orders("orders-replay", Declared::Both).await;
    let lead = orders.local_member_service(OFFERER).await;
    let offered = committed(
        "the offer",
        lead.offer_order(
            assign_to(&orders.owner_key(PLACED), "review the report"),
            input_key("offer-1"),
        )
        .await,
    );
    let op = accept(&offered.order_id, offered.order_version, "accept-1");

    let first = answer("the accept", &orders.ask("req-accept-1", op.clone()).await);
    assert_eq!(first["outcome"], json!("committed"), "{first}");
    let version_after = read_by(&lead, &offered.order_id).await.version;

    let under_a_new_request = answer(
        "the same key under a new request id",
        &orders.ask("req-accept-2", op.clone()).await,
    );
    assert_eq!(under_a_new_request["outcome"], json!("replayed"));
    assert_eq!(under_a_new_request["receipt"], first["receipt"]);

    let same_request_again = answer(
        "the same request id sent again",
        &orders.ask("req-accept-1", op).await,
    );
    assert_eq!(same_request_again["outcome"], json!("replayed"));
    assert_eq!(same_request_again["receipt"], first["receipt"]);

    assert_eq!(
        read_by(&lead, &offered.order_id).await.version,
        version_after,
        "a repeat writes nothing"
    );
    assert_eq!(orders.ledger_rows().await, 0);

    orders.scripted.shutdown();
}

/// After the controlling host restarted, the member's requests are served
/// as before: its pending offer is still listed, its accept commits, and a
/// repeat of an accept made before the restart reads the first receipt.
#[tokio::test(flavor = "multi_thread")]
async fn a_placed_member_accepts_after_the_controlling_host_restarted() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let orders = orders("orders-restart", Declared::Both).await;
    let lead = orders.local_member_service(OFFERER).await;
    let placed_key = orders.owner_key(PLACED);
    let before = committed(
        "the first offer",
        lead.offer_order(
            assign_to(&placed_key, "review the report"),
            input_key("offer-1"),
        )
        .await,
    );
    let after = committed(
        "the second offer",
        lead.offer_order(
            assign_to(&placed_key, "review the appendix"),
            input_key("offer-2"),
        )
        .await,
    );
    let first_accept = accept(&before.order_id, before.order_version, "accept-1");
    let accepted_before = answer(
        "the accept before the restart",
        &orders.ask("req-accept-1", first_accept.clone()).await,
    );
    assert_eq!(accepted_before["outcome"], json!("committed"));

    let orders = orders.restart_controlling_host(Declared::Both).await;

    let seat = orders
        .seat_of(PLACED)
        .await
        .expect("the placed member keeps its seat across the restart");
    assert_eq!(
        listed(&answer(
            "pending",
            &orders.ask("req-pending-1", pending()).await
        )),
        vec![after.order_id.to_string()]
    );
    let repeated = answer(
        "the accept of before, repeated",
        &orders.ask("req-accept-1b", first_accept).await,
    );
    assert_eq!(repeated["outcome"], json!("replayed"));
    assert_eq!(repeated["receipt"], accepted_before["receipt"]);

    let accepted_after = answer(
        "the accept after the restart",
        &orders
            .ask(
                "req-accept-2",
                accept(&after.order_id, after.order_version, "accept-2"),
            )
            .await,
    );
    assert_eq!(accepted_after["outcome"], json!("committed"));
    let lead_again = meerkat_mob::mob_scoped_workgraph_service(&orders.workgraph, orders.mob_id())
        .expect("the mob's scope")
        .expect("the mob has a WorkGraph service")
        .bound_to(
            meerkat::WorkActor::mob_member(
                orders.owner_key(OFFERER),
                orders.seat_of(OFFERER).await.expect("the offerer's seat"),
            )
            .expect("the offerer's actor"),
        )
        .with_order_host_facts(Arc::new(orders.controlling.handle.work_order_host_facts()));
    let order = read_by(&lead_again, &after.order_id).await;
    assert_eq!(order.state, meerkat::WorkOrderState::Accepted);
    assert_eq!(
        order.acceptor,
        meerkat::WorkOrderParty::mob_member(placed_key, seat).expect("the member's party")
    );

    orders.scripted.shutdown();
}

/// A member that was spawned again is another incarnation of itself. A
/// request under its earlier generation is refused before any order is
/// read. Its accept key of before is another caller's key now: the same
/// key under the new generation replays nothing and is refused, and the
/// order stays as the first accept left it.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_spawned_again_does_not_act_as_its_earlier_generation() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let mut orders = orders("orders-respawn", Declared::Both).await;
    let lead = orders.local_member_service(OFFERER).await;
    let placed_key = orders.owner_key(PLACED);
    let offered = committed(
        "the offer",
        lead.offer_order(
            assign_to(&placed_key, "review the report"),
            input_key("offer-1"),
        )
        .await,
    );
    let op = accept(&offered.order_id, offered.order_version, "accept-1");
    let accepted = answer("the accept", &orders.ask("req-accept-1", op.clone()).await);
    assert_eq!(accepted["outcome"], json!("committed"), "{accepted}");
    let earlier = orders.residency.clone();
    let earlier_seat = orders
        .seat_of(PLACED)
        .await
        .expect("the member's seat before it is spawned again");

    let responder = spawn_scripted_member_turn_responder(Arc::clone(&orders.member));
    orders
        .controlling
        .handle
        .respawn(meerkat_mob::AgentIdentity::from(PLACED), None)
        .await
        .expect("the placed member is spawned again");
    responder.shutdown_and_join().await;
    orders.residency = orders.current_residency().await;
    assert!(
        orders.residency.generation > earlier.generation,
        "a respawn gives the member a later generation"
    );
    let seat = orders
        .seat_of(PLACED)
        .await
        .expect("the member spawned again has a seat");
    assert_eq!(seat.member_generation, orders.residency.generation);
    let before = read_by(&lead, &offered.order_id).await;

    let reply = orders
        .member
        .send_bridge_params_raw(
            &orders.supervisor,
            orders.request_as(PLACED, &earlier, "req-earlier", op.clone()),
            REPLY_TIMEOUT,
        )
        .await
        .expect("a typed rejection");
    let (cause, reason) = rejection("the earlier generation", &reply);
    assert_eq!(cause, BridgeRejectionCause::StaleFence, "{reason}");

    let outcome = tool_outcome(
        "the same key under the new generation",
        &orders.ask("req-accept-2", op).await,
    );
    assert_eq!(
        outcome["kind"],
        json!("tool_error"),
        "another caller's key replays nothing: {outcome}"
    );
    let after = read_by(&lead, &offered.order_id).await;
    assert_eq!(
        after.version, before.version,
        "the refused retry wrote nothing"
    );
    assert_eq!(after.state, before.state);
    assert_eq!(
        after.acceptor,
        meerkat::WorkOrderParty::mob_member(placed_key, earlier_seat).expect("the member's party"),
        "the order is still the earlier seat's"
    );
    assert_eq!(orders.ledger_rows().await, 0);

    orders.scripted.shutdown();
}

/// What a placed member was given is on its spawn's record. After the
/// controlling host restarted without the declaration, a member placed
/// before keeps its tools and its seat, and a member placed afterwards is
/// given none.
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_without_the_declaration_keeps_what_a_placed_member_was_given() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let orders = orders("orders-kept", Declared::Both).await;
    let lead = orders.local_member_service(OFFERER).await;
    let offered = committed(
        "the offer",
        lead.offer_order(
            assign_to(&orders.owner_key(PLACED), "review the report"),
            input_key("offer-1"),
        )
        .await,
    );

    let orders = orders.restart_controlling_host(Declared::Nothing).await;

    assert!(
        orders.seat_of(PLACED).await.is_some(),
        "a member placed with the tools keeps its seat"
    );
    assert_eq!(
        listed(&answer(
            "pending",
            &orders.ask("req-pending", pending()).await
        )),
        vec![offered.order_id.to_string()]
    );
    let accepted = answer(
        "the accept",
        &orders
            .ask(
                "req-accept",
                accept(&offered.order_id, offered.order_version, "accept-1"),
            )
            .await,
    );
    assert_eq!(accepted["outcome"], json!("committed"), "{accepted}");

    let other = Arc::new(spawn_peer_comms_endpoint("orders-kept-member-b3", true, None).await);
    orders
        .scripted
        .script_member_identity("b3", member_identity_of(&other));
    orders
        .scripted
        .bind_member_endpoint("b3", Arc::clone(&other));
    orders
        .controlling
        .spawn_placed(PROFILE, "b3", &orders.host_id)
        .await
        .expect("a member placed after the restart commits");
    let written = orders.spec_written_for("b3");
    assert!(
        written["overlay"].get("work_orders").is_none(),
        "a member placed without the declaration is given nothing: {written}"
    );
    assert!(orders.seat_of("b3").await.is_none());

    orders.scripted.shutdown();
}

// ===========================================================================
// Refused, with nothing written
// ===========================================================================

/// What a refused request must leave as it was: the order at its version,
/// still offered, and no ledger row.
async fn assert_untouched(
    orders: &Orders,
    lead: &meerkat::WorkGraphService,
    offered: &meerkat::WorkOrderReceipt,
    what: &str,
) {
    let order = read_by(lead, &offered.order_id).await;
    assert_eq!(order.state, meerkat::WorkOrderState::Offered, "{what}");
    assert_eq!(order.version, offered.order_version, "{what}");
    assert_eq!(orders.ledger_rows().await, 0, "{what}");
}

/// The requests the controlling host refuses before any order is read: a
/// request in the name of a member the signer is not, and every request
/// once the member's host is revoked. (A request under an earlier
/// generation is in
/// `a_member_spawned_again_does_not_act_as_its_earlier_generation`.)
#[tokio::test(flavor = "multi_thread")]
async fn a_request_the_member_did_not_make_as_itself_is_refused_with_nothing_written() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let orders = orders("orders-refused", Declared::Both).await;
    let lead = orders.local_member_service(OFFERER).await;
    let offered = committed(
        "the offer",
        lead.offer_order(
            assign_to(&orders.owner_key(PLACED), "review the report"),
            input_key("offer-1"),
        )
        .await,
    );
    let op = accept(&offered.order_id, offered.order_version, "accept-1");
    // The control: the tools are on for this member.
    answer(
        "the control read",
        &orders.ask("req-control", pending()).await,
    );

    // A key that is not the member's: a second placed member's identity,
    // claimed by the first member's key.
    let other = Arc::new(spawn_peer_comms_endpoint("orders-refused-member-b3", true, None).await);
    orders
        .scripted
        .script_member_identity("b3", member_identity_of(&other));
    orders
        .scripted
        .bind_member_endpoint("b3", Arc::clone(&other));
    orders
        .controlling
        .spawn_placed(PROFILE, "b3", &orders.host_id)
        .await
        .expect("the second placed member commits");
    let reply = orders
        .member
        .send_bridge_params_raw(
            &orders.supervisor,
            orders.request_as("b3", &orders.residency, "req-b3", op.clone()),
            REPLY_TIMEOUT,
        )
        .await
        .expect("a typed rejection");
    let (cause, reason) = rejection("another member's name", &reply);
    assert_eq!(cause, BridgeRejectionCause::SenderMismatch, "{reason}");
    assert_untouched(&orders, &lead, &offered, "another member's name").await;

    // A revoked host: every request of its members, a read included.
    let responder = spawn_scripted_member_turn_responder(Arc::clone(&orders.member));
    let other_responder = spawn_scripted_member_turn_responder(other);
    orders
        .controlling
        .handle
        .revoke_host(&orders.host_id)
        .await
        .expect("revoke the member's host");
    responder.shutdown_and_join().await;
    other_responder.shutdown_and_join().await;
    for (request_id, op) in [("req-revoked-accept", op), ("req-revoked-read", pending())] {
        let (cause, reason) = rejection("a revoked host", &orders.ask(request_id, op).await);
        assert_eq!(cause, BridgeRejectionCause::NotBound, "{reason}");
        assert!(reason.contains("HostRevoked"), "{reason}");
    }
    assert_untouched(&orders, &lead, &offered, "a revoked host").await;

    orders.scripted.shutdown();
}

/// An order offered to another member is no order of this one: its read
/// and its accept answer exactly as for an order that does not exist, and
/// the order stays as it was.
#[tokio::test(flavor = "multi_thread")]
async fn another_members_order_is_not_found_and_not_accepted() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let orders = orders("orders-foreign", Declared::Both).await;
    let lead = orders.local_member_service(OFFERER).await;
    let _colleague = orders.local_member_service("desk").await;
    let offered = committed(
        "the offer to the colleague",
        lead.offer_order(
            assign_to(&orders.owner_key("desk"), "file the notes"),
            input_key("offer-1"),
        )
        .await,
    );

    assert!(
        listed(&answer(
            "pending",
            &orders.ask("req-pending", pending()).await
        ))
        .is_empty(),
        "an offer to a colleague is not listed for this member"
    );
    assert_eq!(
        refusal_code(
            "the read",
            &orders.ask("req-get", get(&offered.order_id)).await
        ),
        "order_not_found"
    );
    assert_eq!(
        refusal_code(
            "the accept",
            &orders
                .ask(
                    "req-accept",
                    accept(&offered.order_id, offered.order_version, "accept-1")
                )
                .await
        ),
        "order_not_found"
    );
    assert_untouched(&orders, &lead, &offered, "another member's order").await;

    orders.scripted.shutdown();
}

/// A WorkGraph item tool has no request on this lane: it is refused as a
/// request the controlling host cannot read, for a member that has the
/// work order tools too.
///
/// It is also how a controlling host of an earlier release answers the
/// four work order requests: its decoder does not know them, so each is
/// refused `unsupported` before anything is read, with no ledger row.
#[tokio::test(flavor = "multi_thread")]
async fn an_item_tool_has_no_request_on_the_member_lane() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let orders = orders("orders-item-tool", Declared::Both).await;
    answer(
        "the control read",
        &orders.ask("req-control", pending()).await,
    );

    for (request_id, op) in [
        (
            "req-item-create",
            json!({"op": "workgraph_create", "title": "an item"}),
        ),
        (
            "req-item-claim",
            json!({"op": "work_item_claim", "item_id": "item-1"}),
        ),
        ("req-order-offer", json!({"op": "work_order_offer"})),
    ] {
        let (cause, reason) = rejection("an item tool", &orders.ask(request_id, op).await);
        assert_eq!(cause, BridgeRejectionCause::Unsupported, "{reason}");
    }
    assert_eq!(orders.ledger_rows().await, 0);

    orders.scripted.shutdown();
}

// ===========================================================================
// A deployment that configures nothing
// ===========================================================================

/// A host that declares nothing behaves as before: the placed member's spec
/// carries no work order member, the mob gives it no seat, an offer to it
/// is refused, and its work order requests are refused with nothing run.
#[tokio::test(flavor = "multi_thread")]
async fn a_host_that_declares_nothing_gives_a_placed_member_no_work_order_tools() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let orders = orders("orders-off", Declared::Nothing).await;
    let lead = orders.local_member_service(OFFERER).await;

    let written = orders.spec_written_for(PLACED);
    assert!(
        written["overlay"].get("work_orders").is_none(),
        "a profile that asks nothing keeps its spec: {written}"
    );

    assert!(
        orders.seat_of(PLACED).await.is_none(),
        "a placed member without the tools has no seat"
    );
    let offer = lead
        .offer_order(
            assign_to(&orders.owner_key(PLACED), "review the report"),
            input_key("offer-1"),
        )
        .await;
    assert!(
        matches!(
            offer,
            Err(meerkat::WorkOrderError::Refused(
                meerkat::WorkOrderRefusal::AuthorityNotLive
            ))
        ),
        "an offer to a placed member without the tools is refused: {offer:?}"
    );

    for (request_id, op) in [
        ("req-off-pending", pending()),
        (
            "req-off-accept",
            json!({
                "op": "work_order_accept",
                "order_id": "order_0001",
                "expected_version": 1,
                "input_key": "accept-1",
            }),
        ),
    ] {
        let (cause, reason) = rejection(
            "a member without the tools",
            &orders.ask(request_id, op).await,
        );
        assert_eq!(cause, BridgeRejectionCause::Unsupported, "{reason}");
    }
    assert_eq!(orders.ledger_rows().await, 0);

    orders.scripted.shutdown();
}

/// With the tools declared, the placed member's spec carries the work
/// order member and nothing else changed about it: the same spec without
/// that member is the spec of a host that declares nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_declared_profile_adds_one_member_to_the_placed_spec() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let with = orders("orders-spec-on", Declared::Both).await;
    let without = orders("orders-spec-off", Declared::Nothing).await;
    let spec_of = |orders: &Orders| {
        let mut written = orders.spec_written_for(PLACED);
        // The two mobs differ in their ids, and so in the operator
        // authority the spec ships for the member's mob tools, which names
        // the mob and carries a token minted for the spawn.
        written["mob_id"] = json!("the-mob");
        written["overlay"]
            .as_object_mut()
            .expect("the overlay is an object")
            .remove("mob_tool_authority_context");
        written
    };
    let mut on = spec_of(&with);
    let off = spec_of(&without);
    assert_eq!(on["overlay"]["work_orders"], json!(true), "{on}");
    on["overlay"]
        .as_object_mut()
        .expect("the overlay is an object")
        .remove("work_orders");
    assert_eq!(on, off, "the work order member is the only difference");

    with.scripted.shutdown();
    without.scripted.shutdown();
}

/// A placed member does not differ from a local one where the mob holds no
/// WorkGraph service. A local member whose build enables the WorkGraph
/// tools without a grant issued for it is refused at that build; a placed
/// member that would be given the work order tools is refused at its
/// spawn, as the same error in the same words, and nothing is sent to its
/// host.
#[tokio::test(flavor = "multi_thread")]
async fn without_a_work_graph_a_declared_placed_member_is_refused_at_its_spawn() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let controlling =
        create_controlling_mob_with_builder("orders-no-graph", declare_placed_work_order_tools)
            .await;
    let scripted = member_host_that_serves_work_orders("orders-no-graph-host").await;
    let report = controlling.bind_scripted(&scripted).await;
    let member = Arc::new(spawn_peer_comms_endpoint("orders-no-graph-member-b2", true, None).await);
    scripted.script_member_identity(PLACED, member_identity_of(&member));

    let refusal = match controlling
        .handle
        .spawn_spec(placed_spawn_spec(PROFILE, PLACED, &report.host_id))
        .await
    {
        Ok(_) => panic!("a declared placed member is not spawned on a mob without a work graph"),
        Err(error) => error,
    };
    assert!(
        matches!(
            &refusal,
            meerkat_mob::MobError::SessionError(meerkat_core::SessionError::Agent(
                meerkat_core::error::AgentError::BuildError(text)
            )) if text
                == "Config error: WorkGraph tools enabled without a host-issued namespace grant"
        ),
        "{refusal:?}"
    );
    assert!(
        scripted
            .received_materialize_payloads()
            .iter()
            .all(|payload| payload.spec.agent_identity != PLACED),
        "nothing was sent to the member host"
    );
    assert!(
        controlling
            .handle
            .get_member(&meerkat_mob::AgentIdentity::from(PLACED))
            .await
            .expect("the roster reads")
            .is_none(),
        "no member was seated"
    );

    scripted.shutdown();
}
