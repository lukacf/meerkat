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
//!
//! The last section replaces the scripted peer with a real member host: two
//! rows let a placed member's own model call the tool, so the request is
//! the one the host's forwarding dispatcher writes, and read what the
//! host's build offers that model; one row holds that a member that was not
//! given the tools is offered none of them on the same host; one row holds
//! that a retirement removes the member's stored spec from both hosts; two
//! rows drive the host alone to hold what a host started without the choice
//! builds and revives; and one row holds what the controlling host records
//! when such a host refuses its revival of a member that was given the
//! tools.

#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::sync::Arc;
use std::time::Duration;

use meerkat::WorkOrderHostFacts as _;
use meerkat_core::comms::TrustedPeerDescriptor;
use meerkat_mob::runtime::bridge_protocol::{
    BridgeCommand, BridgeRejectionCause, BridgeReply, MaterializeLaunchMode, MemberOperatorOp,
    MemberOperatorOutcome, PortableMemberSpec,
};
use serde_json::{Value, json};
use support::{
    FIXTURE_BRIDGE_TIMEOUT, HostFixtureOptions, MemberOperatorRequesterResidency,
    REAL_COMMS_TEST_LOCK, create_controlling_mob_with_builder, descriptor_to_bind_request,
    member_identity_of, placed_spawn_spec, raw_bind_host_command, raw_host_status_command,
    raw_member_operator_command_at, sample_materialize_payload, sample_portable_member_spec,
    spawn_host_daemon_fixture, spawn_peer_comms_endpoint, spawn_scripted_host_peer,
    spawn_scripted_member_turn_responder, wait_until,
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
    /// The mob's definition sets `placed_work_orders` on the profile, the
    /// controlling host's builder names no profile, and the member host
    /// serves the tools.
    ByDefinition,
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
            Declared::ByDefinition | Declared::Nothing => builder,
        }
    }
}

/// The definition's own choice: the tool table of [`PROFILE`] sets the key.
fn set_placed_work_orders(definition: &mut meerkat_mob::MobDefinition) {
    match definition
        .profiles
        .get_mut(&meerkat_mob::ProfileName::from(PROFILE))
    {
        Some(meerkat_mob::ProfileBinding::Inline(profile)) => {
            profile.tools.placed_work_orders = true;
        }
        other => panic!("the fixture definition carries an inline {PROFILE} profile: {other:?}"),
    }
}

async fn orders(label: &str, declared: Declared) -> Orders {
    let workgraph = host_workgraph();
    let controlling = match declared {
        Declared::ByDefinition => {
            support::create_controlling_mob_with_definition_and_builder(
                label,
                set_placed_work_orders,
                configured(workgraph.clone(), declared),
            )
            .await
        }
        Declared::Both | Declared::Nothing => {
            create_controlling_mob_with_builder(label, configured(workgraph.clone(), declared))
                .await
        }
    };
    let scripted = match declared {
        Declared::Both | Declared::ByDefinition => {
            member_host_that_serves_work_orders(&format!("{label}-host")).await
        }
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
        owner_key_in(&self.controlling, member)
    }

    /// The seat the mob gives `member` now, if it gives one.
    async fn seat_of(&self, member: &str) -> Option<meerkat::WorkMemberSeat> {
        seat_in(&self.controlling, member).await
    }

    /// Spawn a local member and answer the mob's WorkGraph service bound to
    /// it in its seat ([`local_member_service_in`]).
    async fn local_member_service(&self, member: &str) -> meerkat::WorkGraphService {
        local_member_service_in(&self.controlling, &self.workgraph, member).await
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

/// The owner key of `member` in `controlling`'s mob.
fn owner_key_in(controlling: &support::ControllingMob, member: &str) -> meerkat::WorkOwnerKey {
    meerkat_mob::lower_agent_identity_owner_key(
        &controlling.mob_id,
        &meerkat_mob::AgentIdentity::from(member),
    )
    .expect("a mob member's owner key")
}

/// The seat `controlling`'s mob gives `member` now, if it gives one.
async fn seat_in(
    controlling: &support::ControllingMob,
    member: &str,
) -> Option<meerkat::WorkMemberSeat> {
    match controlling
        .handle
        .work_order_host_facts()
        .member_seat(&owner_key_in(controlling, member))
        .await
    {
        meerkat::WorkMemberSeatFact::Seated(seat) => Some(seat),
        _ => None,
    }
}

/// Spawn a local member and answer the mob's WorkGraph service bound to it
/// in its seat, with the mob's own answers: what the mob runtime gives a
/// member it builds.
async fn local_member_service_in(
    controlling: &support::ControllingMob,
    workgraph: &meerkat::WorkGraphService,
    member: &str,
) -> meerkat::WorkGraphService {
    let mut spec = meerkat_mob::SpawnMemberSpec::new(PROFILE, member);
    spec.runtime_mode = Some(meerkat_mob::MobRuntimeMode::TurnDriven);
    controlling
        .handle
        .spawn_spec(spec)
        .await
        .expect("the local member spawns");
    let seat = seat_in(controlling, member)
        .await
        .expect("a local member has a seat");
    let actor = meerkat::WorkActor::mob_member(owner_key_in(controlling, member), seat)
        .expect("the local member's actor");
    meerkat_mob::mob_scoped_workgraph_service(workgraph, &controlling.mob_id)
        .expect("the mob's scope")
        .expect("the mob has a WorkGraph service")
        .bound_to(actor)
        .with_order_host_facts(Arc::new(controlling.handle.work_order_host_facts()))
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

/// What the order service itself checks after a request was admitted. An
/// admitted request is run on the mob's WorkGraph service bound to the
/// member in the seat it was admitted for, and the order service asks the
/// mob for that member's seat at the write and commits inside the mob's
/// hold of the answer. So a write that was admitted while the member stood,
/// and reaches the order service after the member left its seat (here it
/// was retired, the first half of a respawn), is refused
/// `authority_not_live` and writes nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_write_that_reaches_the_order_service_after_the_member_left_its_seat_writes_nothing() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let orders = orders("orders-fence", Declared::Both).await;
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
    let seat = orders
        .seat_of(PLACED)
        .await
        .expect("the placed member's seat");
    // The service an admitted request of the member is run on: the mob's,
    // bound to the member in the seat it was admitted for, with the mob's
    // own answers.
    let as_member = meerkat_mob::mob_scoped_workgraph_service(&orders.workgraph, orders.mob_id())
        .expect("the mob's scope")
        .expect("the mob has a WorkGraph service")
        .bound_to(
            meerkat::WorkActor::mob_member(placed_key.clone(), seat).expect("the member's actor"),
        )
        .with_order_host_facts(Arc::new(orders.controlling.handle.work_order_host_facts()));

    let responder = spawn_scripted_member_turn_responder(Arc::clone(&orders.member));
    orders
        .controlling
        .handle
        .retire(meerkat_mob::AgentIdentity::from(PLACED))
        .await
        .expect("the placed member retires");
    responder.shutdown_and_join().await;
    assert!(
        orders.seat_of(PLACED).await.is_none(),
        "a retired member stands in no seat"
    );

    let late = as_member
        .order_input(
            meerkat::WorkOrderInputRequest::new(
                offered.order_id.clone(),
                offered.order_version,
                meerkat::WorkOrderInput::accept(),
            ),
            input_key("accept-late"),
        )
        .await;
    assert!(
        matches!(
            late,
            Err(meerkat::WorkOrderError::Refused(
                meerkat::WorkOrderRefusal::AuthorityNotLive
            ))
        ),
        "an accept after the member left its seat: {late:?}"
    );
    assert_untouched(
        &orders,
        &lead,
        &offered,
        "an accept after the member left its seat",
    )
    .await;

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

/// The definition makes the controlling host's choice: the host's builder
/// names no profile, the role's profile sets `placed_work_orders`, and the
/// placed member is given the tools. Its spec is the one a profile the
/// builder names is given: the choice travels as the same overlay member,
/// and the profile in the spec states no key of its own. The member then
/// accepts an offer as itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_definition_that_sets_the_key_gives_its_placed_member_the_tools() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let orders = orders("orders-by-definition", Declared::ByDefinition).await;
    let by_builder = self::orders("orders-by-builder", Declared::Both).await;
    let spec_of = |orders: &Orders| {
        let mut written = orders.spec_written_for(PLACED);
        // As in the row above: the two mobs differ in their ids and in the
        // operator authority minted for the spawn.
        written["mob_id"] = json!("the-mob");
        written["overlay"]
            .as_object_mut()
            .expect("the overlay is an object")
            .remove("mob_tool_authority_context");
        written
    };
    let written = spec_of(&orders);
    assert_eq!(written["overlay"]["work_orders"], json!(true), "{written}");
    assert!(
        !written.to_string().contains("placed_work_orders"),
        "the profile a member host builds from states no key of its own: {written}"
    );
    assert_eq!(
        written,
        spec_of(&by_builder),
        "the definition's key and the builder's call write one spec"
    );

    let lead = orders.local_member_service(OFFERER).await;
    let placed_key = orders.owner_key(PLACED);
    let seat = orders
        .seat_of(PLACED)
        .await
        .expect("a placed member the definition gave the tools has a seat");
    let offered = committed(
        "the colleague's offer to the placed member",
        lead.offer_order(
            assign_to(&placed_key, "review the report"),
            input_key("offer-1"),
        )
        .await,
    );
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

    orders.scripted.shutdown();
    by_builder.scripted.shutdown();
}

/// What a placed spawn that brings a profile of its own is given: the spec
/// written for the member, and whether the mob gave it a seat.
struct OwnProfileSpawn {
    written: Value,
    seated: bool,
}

/// A placed spawn of [`PROFILE`] whose spawn request carries an override
/// profile. The host's builder names no profile and the member host serves
/// the tools, so the two profiles alone decide: `role_sets_the_key` puts
/// `placed_work_orders` into the role's profile in the definition,
/// `own_sets_the_key` into the profile the spawn brings. Apart from the key
/// the spawn's profile is the role's.
async fn placed_spawn_with_its_own_profile(
    label: &str,
    role_sets_the_key: bool,
    own_sets_the_key: bool,
) -> OwnProfileSpawn {
    let role_profile = Arc::new(std::sync::Mutex::new(None));
    let seen = Arc::clone(&role_profile);
    let controlling = support::create_controlling_mob_with_definition_and_builder(
        label,
        move |definition| {
            let profile = match definition
                .profiles
                .get(&meerkat_mob::ProfileName::from(PROFILE))
            {
                Some(meerkat_mob::ProfileBinding::Inline(profile)) => (**profile).clone(),
                other => {
                    panic!("the fixture definition carries an inline {PROFILE} profile: {other:?}")
                }
            };
            *seen.lock().expect("the profile slot") = Some(profile);
            if role_sets_the_key {
                set_placed_work_orders(definition);
            }
        },
        configured(host_workgraph(), Declared::Nothing),
    )
    .await;
    let scripted = member_host_that_serves_work_orders(&format!("{label}-host")).await;
    let report = controlling.bind_scripted(&scripted).await;
    let member =
        Arc::new(spawn_peer_comms_endpoint(&format!("{label}-member-{PLACED}"), true, None).await);
    scripted.script_member_identity(PLACED, member_identity_of(&member));

    let mut own_profile = role_profile
        .lock()
        .expect("the profile slot")
        .take()
        .expect("the role's profile");
    assert!(
        !own_profile.tools.placed_work_orders,
        "the fixture's profile states no key before a row sets it"
    );
    own_profile.tools.placed_work_orders = own_sets_the_key;
    let mut spec = placed_spawn_spec(PROFILE, PLACED, &report.host_id);
    spec.override_profile = Some(own_profile);
    controlling
        .handle
        .spawn_spec(spec)
        .await
        .expect("the placed spawn commits");

    let written = scripted
        .received_materialize_payloads()
        .into_iter()
        .rev()
        .find(|payload| payload.spec.agent_identity == PLACED)
        .expect("the member's materialization")
        .spec;
    let written = serde_json::to_value(&written).expect("the spec encodes");
    let seated = seat_in(&controlling, PLACED).await.is_some();
    scripted.shutdown();
    OwnProfileSpawn { written, seated }
}

/// A spawn's own profile cannot switch the tools on: the role's profile in
/// the definition decides. The role states nothing here and the host's
/// builder names no profile; the spawn's override profile sets the key, and
/// the placed member's spec carries no work order member and the mob gives
/// it no seat.
#[tokio::test(flavor = "multi_thread")]
async fn a_spawn_whose_own_profile_sets_the_key_is_given_no_tools() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let spawn = placed_spawn_with_its_own_profile("orders-by-override", false, true).await;
    let written = &spawn.written;
    assert!(
        written["overlay"].get("work_orders").is_none(),
        "a spawn's own profile gives no work order tools: {written}"
    );
    assert!(
        !written.to_string().contains("placed_work_orders"),
        "the key a spawn's own profile states does not travel either: {written}"
    );
    assert!(
        !spawn.seated,
        "a placed member without the tools has no seat"
    );
}

/// Nor can a spawn's own profile switch the tools off: the role sets the
/// key, the spawn brings a profile that does not state it, and the placed
/// member is given the tools as any other member of the role is.
#[tokio::test(flavor = "multi_thread")]
async fn a_spawn_with_its_own_profile_is_given_the_tools_its_role_declares() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let spawn = placed_spawn_with_its_own_profile("orders-role-decides", true, false).await;
    let written = &spawn.written;
    assert_eq!(written["overlay"]["work_orders"], json!(true), "{written}");
    assert!(
        spawn.seated,
        "a placed member its role gives the tools has a seat"
    );
}

/// The definition's choice is stored with the definition, which the
/// builder's is not: after the controlling host restarted with a builder
/// that names no profile, a member placed afterwards is given the tools.
/// (A restart after the builder's choice alone gives such a member none:
/// `a_restart_without_the_declaration_keeps_what_a_placed_member_was_given`.)
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_keeps_the_definitions_choice_for_a_member_placed_afterwards() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let orders = orders("orders-definition-kept", Declared::ByDefinition).await;
    let orders = orders
        .restart_controlling_host(Declared::ByDefinition)
        .await;

    let other =
        Arc::new(spawn_peer_comms_endpoint("orders-definition-kept-member-b3", true, None).await);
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
    assert_eq!(written["overlay"]["work_orders"], json!(true), "{written}");
    assert!(
        orders.seat_of("b3").await.is_some(),
        "a member the stored definition gives the tools has a seat"
    );

    orders.scripted.shutdown();
}

/// The stored half of the row above, over the bytes a durable store keeps.
/// The fixture's store keeps a definition as a value, so the row above
/// holds that a resume takes the choice from the stored definition, and not
/// that the choice is in what a store writes. Here a mob is created over the
/// SQLite storage and its actor ends: the definition the store file holds,
/// read as a resume selects it, sets the key where the profile set it and
/// leaves it unset where it did not, and the spec projection beside it holds
/// the same definition.
#[tokio::test(flavor = "multi_thread")]
async fn the_definitions_choice_is_in_the_definition_a_durable_store_holds() {
    for sets_the_key in [true, false] {
        let temp = tempfile::tempdir().expect("temp dir");
        let database = temp.path().join("mob.db");
        let paths = support::ControllingMobPaths::new(temp.path());
        let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> =
            Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
        let service: Arc<dyn meerkat_mob::MobSessionService> =
            support::persistent_service(&paths, runtime_store);
        let runtime_adapter = service
            .acquire_runtime_adapter(None)
            .expect("acquire runtime authority")
            .expect("the persistent service exposes a runtime adapter");

        let mob_id =
            meerkat_mob::MobId::from(format!("orders-stored-{}", uuid::Uuid::new_v4().simple()));
        let worker = meerkat_mob::ProfileName::from(PROFILE);
        let mut definition = meerkat_mob::MobDefinition::explicit(mob_id.clone());
        definition.profiles.insert(
            worker.clone(),
            support::controlling_mob_definition(mob_id)
                .profiles
                .remove(&worker)
                .expect("the fixture definition carries the worker profile"),
        );
        if sets_the_key {
            set_placed_work_orders(&mut definition);
        }

        let storage =
            meerkat_mob::MobStorage::persistent(&database).expect("the SQLite mob storage");
        let handle = meerkat_mob::MobBuilder::new(definition, storage)
            .with_session_service(service)
            .with_runtime_adapter(runtime_adapter)
            .create()
            .await
            .expect("create the mob over the SQLite storage");
        handle.shutdown().await.expect("the mob's actor ends");
        drop(handle);

        let snapshot = meerkat_mob::MobStorage::read_definition_snapshot(&database)
            .await
            .expect("the store file reads")
            .expect("the store holds the mob's definition");
        let stored = snapshot.definition();
        let Some(meerkat_mob::ProfileBinding::Inline(profile)) = stored.profiles.get(&worker)
        else {
            panic!("the stored definition carries the inline {PROFILE} profile: {stored:?}");
        };
        assert_eq!(
            profile.tools.placed_work_orders, sets_the_key,
            "the key in the definition the store file holds (set by the profile: {sets_the_key})"
        );

        let reopened =
            meerkat_mob::MobStorage::persistent(&database).expect("the storage opens again");
        let health = reopened
            .definition_projection_health()
            .await
            .expect("the projection reads");
        assert!(
            matches!(
                health,
                Some(meerkat_mob::MobDefinitionProjectionHealth::Healthy { .. })
            ),
            "the spec projection holds the definition the journal holds: {health:?}"
        );
    }
}

/// The spec `scripted` was last sent for `member`, as written.
fn spec_sent_to(scripted: &support::ScriptedHostPeer, member: &str) -> Value {
    let spec = scripted
        .received_materialize_payloads()
        .into_iter()
        .rev()
        .find(|payload| payload.spec.agent_identity == member)
        .unwrap_or_else(|| panic!("the materialization of {member}"))
        .spec;
    serde_json::to_value(&spec).expect("the spec encodes")
}

/// The role's profile can be a realm profile, and its key is read from the
/// realm's store at each placed spawn: a role bound to a realm profile that
/// sets the key gives its placed member the tools, and once the realm
/// profile no longer sets it, a member placed afterwards is given none.
#[tokio::test(flavor = "multi_thread")]
async fn a_realm_profile_that_sets_the_key_is_read_at_each_placed_spawn() {
    use meerkat_mob::store::RealmProfileStore as _;

    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let label = "orders-realm-profile";
    let realm_profile = "orders-worker";
    let realm_profiles = Arc::new(meerkat_mob::store::InMemoryRealmProfileStore::new());
    // The fixture's own profile of the role, stored in the realm with the
    // key set.
    let mut profile = match support::controlling_mob_definition(meerkat_mob::MobId::from(
        "orders-realm-template".to_string(),
    ))
    .profiles
    .remove(&meerkat_mob::ProfileName::from(PROFILE))
    {
        Some(meerkat_mob::ProfileBinding::Inline(profile)) => *profile,
        other => panic!("the fixture definition carries an inline {PROFILE} profile: {other:?}"),
    };
    profile.tools.placed_work_orders = true;
    let stored = realm_profiles
        .create(realm_profile, &profile)
        .await
        .expect("the realm profile is created");
    let mob_realm_profiles: Arc<dyn meerkat_mob::store::RealmProfileStore> = realm_profiles.clone();
    let controlling = support::create_controlling_mob_with_definition_builder_and_storage(
        label,
        |definition| {
            definition.profiles.insert(
                meerkat_mob::ProfileName::from(PROFILE),
                meerkat_mob::ProfileBinding::RealmRef {
                    realm_profile: realm_profile.to_string(),
                },
            );
        },
        configured(host_workgraph(), Declared::Nothing),
        move |_events, storage, identity| {
            (
                storage.with_realm_profile_store(Some(mob_realm_profiles)),
                identity,
            )
        },
    )
    .await;
    let scripted = member_host_that_serves_work_orders(&format!("{label}-host")).await;
    let report = controlling.bind_scripted(&scripted).await;

    let first =
        Arc::new(spawn_peer_comms_endpoint(&format!("{label}-member-{PLACED}"), true, None).await);
    scripted.script_member_identity(PLACED, member_identity_of(&first));
    controlling
        .spawn_placed(PROFILE, PLACED, &report.host_id)
        .await
        .expect("a member of the realm profile is placed");
    let written = spec_sent_to(&scripted, PLACED);
    assert_eq!(written["overlay"]["work_orders"], json!(true), "{written}");
    assert!(
        seat_in(&controlling, PLACED).await.is_some(),
        "a member the realm profile gives the tools has a seat"
    );

    profile.tools.placed_work_orders = false;
    realm_profiles
        .update(realm_profile, &profile, stored.revision)
        .await
        .expect("the realm profile is updated");
    let second =
        Arc::new(spawn_peer_comms_endpoint(&format!("{label}-member-b3"), true, None).await);
    scripted.script_member_identity("b3", member_identity_of(&second));
    scripted.bind_member_endpoint("b3", Arc::clone(&second));
    controlling
        .spawn_placed(PROFILE, "b3", &report.host_id)
        .await
        .expect("a member placed after the realm profile changed commits");
    let written = spec_sent_to(&scripted, "b3");
    assert!(
        written["overlay"].get("work_orders").is_none(),
        "the realm profile is read at each placed spawn: {written}"
    );
    assert!(
        seat_in(&controlling, "b3").await.is_none(),
        "a member placed after the key was taken away has no seat"
    );

    scripted.shutdown();
}

/// A realm profile store whose next read fails once it is armed; every
/// other call is the inner store's.
struct FailsOneRead {
    inner: meerkat_mob::store::InMemoryRealmProfileStore,
    armed: std::sync::atomic::AtomicBool,
}

#[async_trait::async_trait]
impl meerkat_mob::store::RealmProfileStore for FailsOneRead {
    async fn create(
        &self,
        name: &str,
        profile: &meerkat_mob::Profile,
    ) -> Result<meerkat_mob::store::StoredRealmProfile, meerkat_mob::store::MobStoreError> {
        self.inner.create(name, profile).await
    }

    async fn get(
        &self,
        name: &str,
    ) -> Result<Option<meerkat_mob::store::StoredRealmProfile>, meerkat_mob::store::MobStoreError>
    {
        if self.armed.swap(false, std::sync::atomic::Ordering::SeqCst) {
            return Err(meerkat_mob::store::MobStoreError::ReadFailed(
                "the realm profile store does not answer".to_string(),
            ));
        }
        self.inner.get(name).await
    }

    async fn list(
        &self,
    ) -> Result<Vec<meerkat_mob::store::StoredRealmProfile>, meerkat_mob::store::MobStoreError>
    {
        self.inner.list().await
    }

    async fn update(
        &self,
        name: &str,
        profile: &meerkat_mob::Profile,
        expected_revision: u64,
    ) -> Result<meerkat_mob::store::StoredRealmProfile, meerkat_mob::store::MobStoreError> {
        self.inner.update(name, profile, expected_revision).await
    }

    async fn delete(
        &self,
        name: &str,
        expected_revision: u64,
    ) -> Result<meerkat_mob::store::StoredRealmProfile, meerkat_mob::store::MobStoreError> {
        self.inner.delete(name, expected_revision).await
    }
}

/// A read of the role's realm profile that fails is not read as "off": the
/// placed spawn is refused with the store's failure and nothing is sent to
/// the member host. The store fails one read, the first after the row arms
/// it, which is the read of the key: every later read of the same spawn
/// would be answered.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_read_of_the_roles_realm_profile_refuses_the_placed_spawn() {
    use meerkat_mob::store::RealmProfileStore as _;

    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let label = "orders-realm-unreadable";
    let realm_profile = "orders-worker";
    let realm_profiles = Arc::new(FailsOneRead {
        inner: meerkat_mob::store::InMemoryRealmProfileStore::new(),
        armed: std::sync::atomic::AtomicBool::new(false),
    });
    let mut profile = match support::controlling_mob_definition(meerkat_mob::MobId::from(
        "orders-realm-unreadable-template".to_string(),
    ))
    .profiles
    .remove(&meerkat_mob::ProfileName::from(PROFILE))
    {
        Some(meerkat_mob::ProfileBinding::Inline(profile)) => *profile,
        other => panic!("the fixture definition carries an inline {PROFILE} profile: {other:?}"),
    };
    profile.tools.placed_work_orders = true;
    realm_profiles
        .create(realm_profile, &profile)
        .await
        .expect("the realm profile is created");
    let mob_realm_profiles: Arc<dyn meerkat_mob::store::RealmProfileStore> = realm_profiles.clone();
    let controlling = support::create_controlling_mob_with_definition_builder_and_storage(
        label,
        |definition| {
            definition.profiles.insert(
                meerkat_mob::ProfileName::from(PROFILE),
                meerkat_mob::ProfileBinding::RealmRef {
                    realm_profile: realm_profile.to_string(),
                },
            );
        },
        configured(host_workgraph(), Declared::Nothing),
        move |_events, storage, identity| {
            (
                storage.with_realm_profile_store(Some(mob_realm_profiles)),
                identity,
            )
        },
    )
    .await;
    let scripted = member_host_that_serves_work_orders(&format!("{label}-host")).await;
    let report = controlling.bind_scripted(&scripted).await;
    let member =
        Arc::new(spawn_peer_comms_endpoint(&format!("{label}-member-{PLACED}"), true, None).await);
    scripted.script_member_identity(PLACED, member_identity_of(&member));

    realm_profiles
        .armed
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let refused = controlling
        .spawn_placed(PROFILE, PLACED, &report.host_id)
        .await
        .err();
    let text = format!("{refused:?}");
    assert!(
        refused.is_some() && text.contains("the realm profile store does not answer"),
        "the placed spawn is refused with the store's failure: {text}"
    );
    assert!(
        !realm_profiles
            .armed
            .load(std::sync::atomic::Ordering::SeqCst),
        "the spawn made the read that failed"
    );
    assert_eq!(
        scripted.materialize_count(),
        0,
        "nothing is sent to the member host"
    );

    scripted.shutdown();
}

/// The key is one profile's. The definition sets it on `quiet-worker`
/// alone: a placed member of another profile of the same mob is given no
/// tools and no seat, and a placed member of `quiet-worker` is given both.
#[tokio::test(flavor = "multi_thread")]
async fn the_key_of_one_profile_gives_another_profiles_member_no_tools() {
    const KEYED: &str = "quiet-worker";

    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let label = "orders-one-profile";
    let controlling = support::create_controlling_mob_with_definition_and_builder(
        label,
        |definition| match definition
            .profiles
            .get_mut(&meerkat_mob::ProfileName::from(KEYED))
        {
            Some(meerkat_mob::ProfileBinding::Inline(profile)) => {
                profile.tools.placed_work_orders = true;
            }
            other => panic!("the fixture definition carries an inline {KEYED} profile: {other:?}"),
        },
        configured(host_workgraph(), Declared::Nothing),
    )
    .await;
    let scripted = member_host_that_serves_work_orders(&format!("{label}-host")).await;
    let report = controlling.bind_scripted(&scripted).await;

    let other =
        Arc::new(spawn_peer_comms_endpoint(&format!("{label}-member-{PLACED}"), true, None).await);
    scripted.script_member_identity(PLACED, member_identity_of(&other));
    controlling
        .spawn_placed(PROFILE, PLACED, &report.host_id)
        .await
        .expect("a member of the other profile is placed");
    let written = spec_sent_to(&scripted, PLACED);
    assert!(
        written["overlay"].get("work_orders").is_none(),
        "another profile's key gives this member nothing: {written}"
    );
    assert!(
        seat_in(&controlling, PLACED).await.is_none(),
        "a member of a profile without the key has no seat"
    );

    let keyed =
        Arc::new(spawn_peer_comms_endpoint(&format!("{label}-member-b3"), true, None).await);
    scripted.script_member_identity("b3", member_identity_of(&keyed));
    scripted.bind_member_endpoint("b3", Arc::clone(&keyed));
    controlling
        .spawn_placed(KEYED, "b3", &report.host_id)
        .await
        .expect("a member of the keyed profile is placed");
    let written = spec_sent_to(&scripted, "b3");
    assert_eq!(written["overlay"]["work_orders"], json!(true), "{written}");
    assert!(
        seat_in(&controlling, "b3").await.is_some(),
        "a member of the keyed profile has a seat"
    );

    scripted.shutdown();
}

/// A profile the definition declares is held to the member host's own
/// choice as one the builder names is: it is placed only on a member host
/// that declared member work orders, and the refusal names the host. (The
/// builder's form:
/// `a_declared_profile_is_not_placed_on_a_host_that_declared_nothing`.)
#[tokio::test(flavor = "multi_thread")]
async fn a_profile_the_definition_declares_is_not_placed_on_a_host_that_declared_nothing() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let label = "orders-silent-host-by-definition";
    let controlling = support::create_controlling_mob_with_definition_and_builder(
        label,
        set_placed_work_orders,
        configured(host_workgraph(), Declared::ByDefinition),
    )
    .await;
    let scripted = spawn_scripted_host_peer(&format!("{label}-host")).await;
    let report = controlling.bind_scripted(&scripted).await;
    let member =
        Arc::new(spawn_peer_comms_endpoint(&format!("{label}-member-{PLACED}"), true, None).await);
    scripted.script_member_identity(PLACED, member_identity_of(&member));

    let refused = controlling
        .spawn_placed(PROFILE, PLACED, &report.host_id)
        .await
        .err();
    assert!(
        matches!(
            &refused,
            Some(meerkat_mob::MobError::MemberWorkOrdersNotDeclared { host_id })
                if host_id == &report.host_id
        ),
        "the refusal names the host that declared nothing: {refused:?}"
    );
    assert_eq!(
        scripted.materialize_count(),
        0,
        "nothing is sent to a host that did not declare"
    );

    scripted.shutdown();
}

/// The refusal below holds for a profile the definition declares as for one
/// the builder names: the role sets the key, the mob holds no WorkGraph
/// service, and the placed spawn is refused in the same words with nothing
/// sent to the member host.
#[tokio::test(flavor = "multi_thread")]
async fn without_a_work_graph_a_placed_member_the_definition_declares_is_refused() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let label = "orders-no-graph-by-definition";
    let controlling = support::create_controlling_mob_with_definition_and_builder(
        label,
        set_placed_work_orders,
        |builder| builder,
    )
    .await;
    let scripted = member_host_that_serves_work_orders(&format!("{label}-host")).await;
    let report = controlling.bind_scripted(&scripted).await;
    let member =
        Arc::new(spawn_peer_comms_endpoint(&format!("{label}-member-{PLACED}"), true, None).await);
    scripted.script_member_identity(PLACED, member_identity_of(&member));

    let refusal = match controlling
        .handle
        .spawn_spec(placed_spawn_spec(PROFILE, PLACED, &report.host_id))
        .await
    {
        Ok(_) => panic!("a placed member given the tools is not spawned without a work graph"),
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

    scripted.shutdown();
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

// ===========================================================================
// Against a real member host
// ===========================================================================

/// A model client for a placed member whose one tool call is bound late: a
/// stream taken while no call is set answers plain text, and the first
/// stream after [`LateBoundToolCall::set`] emits exactly that call. The row
/// learns the order's id only after the member is seated and offered work,
/// so the call cannot be written before the member is built. It also keeps
/// the names of the tools the member's model was offered, as the host's
/// build composed them.
struct LateBoundToolCall {
    call: std::sync::Mutex<Option<(String, Value)>>,
    made: std::sync::atomic::AtomicUsize,
    asked: std::sync::atomic::AtomicUsize,
    offered: std::sync::Mutex<Vec<String>>,
}

impl LateBoundToolCall {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            call: std::sync::Mutex::new(None),
            made: std::sync::atomic::AtomicUsize::new(0),
            asked: std::sync::atomic::AtomicUsize::new(0),
            offered: std::sync::Mutex::new(Vec::new()),
        })
    }

    /// The call the member's next model stream makes.
    fn set(&self, name: &str, args: Value) {
        *self
            .call
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((name.to_string(), args));
    }

    /// How many tool calls the member's model made.
    fn made(&self) -> usize {
        self.made.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// How many requests the member's model was sent.
    fn asked(&self) -> usize {
        self.asked.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The names of the tools the member's model was offered in the last
    /// request it was sent, sorted.
    fn offered(&self) -> Vec<String> {
        let mut names = self
            .offered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        names.sort();
        names
    }

    /// Of [`Self::offered`], the WorkGraph tools: the item tools and every
    /// order tool carry the `workgraph_` prefix.
    fn offered_workgraph_tools(&self) -> Vec<String> {
        self.offered()
            .into_iter()
            .filter(|name| name.starts_with("workgraph_"))
            .collect()
    }
}

#[async_trait::async_trait]
impl meerkat_client::LlmClient for LateBoundToolCall {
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
        *self
            .offered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = request
            .tools
            .iter()
            .map(|tool| tool.name.as_str().to_string())
            .collect();
        self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let usage = meerkat_client::LlmEvent::UsageUpdate {
            usage: meerkat_core::TurnUsage::host_declared(
                meerkat_core::Provider::Anthropic,
                &request.model,
                meerkat_core::Usage::default(),
            ),
        };
        let call = self
            .call
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let events = match call {
            Some((name, args)) => {
                self.made.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                vec![
                    meerkat_client::LlmEvent::ToolCallComplete {
                        id: format!("late-bound-{}", uuid::Uuid::new_v4().simple()),
                        name,
                        args,
                        meta: None,
                    },
                    usage,
                    meerkat_client::LlmEvent::Done {
                        outcome: meerkat_client::LlmDoneOutcome::success(
                            meerkat_core::StopReason::ToolUse,
                        ),
                    },
                ]
            }
            None => vec![
                meerkat_client::LlmEvent::TextDelta {
                    delta: "ok".to_string(),
                    meta: None,
                },
                usage,
                meerkat_client::LlmEvent::Done {
                    outcome: meerkat_client::LlmDoneOutcome::success(
                        meerkat_core::StopReason::EndTurn,
                    ),
                },
            ],
        };
        Box::pin(futures::stream::iter(events.into_iter().map(Ok)))
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::Anthropic
    }

    async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
        Ok(())
    }
}

/// The whole path with a real member host and nothing written by hand, for
/// a member of `profile`: the host declares member work orders, the
/// controlling host names the profile, a colleague offers work to the
/// placed member, and the member's own model calls
/// `workgraph_order_accept`. The host's forwarding tool carries the call to
/// the controlling host, which accepts the order as that member in its
/// seat. Answers the spec the member host recorded for the member.
async fn a_member_of_the_profile_accepts_on_a_real_host(
    label: &str,
    profile: &'static str,
) -> PortableMemberSpec {
    let model = LateBoundToolCall::new();
    let fixture = spawn_host_daemon_fixture(HostFixtureOptions {
        member_llm_client: Some(model.clone()),
        ..HostFixtureOptions::named(&format!("{label}-host"))
            .with_member_build()
            .with_member_work_orders()
    })
    .await
    .expect("the member host starts");
    let workgraph = host_workgraph();
    let mob_workgraph = workgraph.clone();
    let controlling = create_controlling_mob_with_builder(label, move |builder| {
        builder
            .with_workgraph_service(Some(mob_workgraph))
            .with_placed_member_work_order_tools([profile])
    })
    .await;
    let report = controlling.bind_fixture(&fixture).await;
    controlling
        .spawn_placed(profile, PLACED, &report.host_id)
        .await
        .expect("the placed spawn commits on the real host");

    let lead = local_member_service_in(&controlling, &workgraph, OFFERER).await;
    let placed_key = owner_key_in(&controlling, PLACED);
    let seat = seat_in(&controlling, PLACED)
        .await
        .expect("a placed member with the work order tools has a seat");
    let offered = committed(
        "the colleague's offer to the placed member",
        lead.offer_order(
            assign_to(&placed_key, "review the report"),
            input_key("offer-1"),
        )
        .await,
    );

    model.set(
        "workgraph_order_accept",
        json!({
            "order_id": offered.order_id,
            "expected_version": offered.order_version,
            "input_key": "accept-1",
        }),
    );
    controlling
        .handle
        .member(&meerkat_mob::AgentIdentity::from(PLACED))
        .await
        .expect("the placed member's handle")
        .send(
            "answer the offer you were made",
            meerkat_core::HandlingMode::Queue,
        )
        .await
        .expect("the member's turn is delivered to its host");

    wait_until("the placed member's own accept to commit", || async {
        read_by(&lead, &offered.order_id).await.state == meerkat::WorkOrderState::Accepted
    })
    .await;
    let order = read_by(&lead, &offered.order_id).await;
    assert_eq!(
        order.acceptor,
        meerkat::WorkOrderParty::mob_member(placed_key, seat).expect("the member's party"),
        "the acceptor is the placed member in its own seat"
    );
    assert_eq!(model.made(), 1, "the member's model made the one call");
    assert_eq!(
        model.offered_workgraph_tools(),
        vec![
            "workgraph_order_accept",
            "workgraph_order_decline",
            "workgraph_order_get",
            "workgraph_order_pending",
        ],
        "the host's build offers the member's model the four work order tools of a placed \
         member and no other WorkGraph tool: {:?}",
        model.offered()
    );
    assert_eq!(
        controlling
            .storage_metadata
            .list_member_operator_requests(&controlling.mob_id)
            .await
            .expect("the ledger lists")
            .len(),
        0,
        "a work order request spends no row of the member's operator ledger"
    );

    let recorded = fixture
        .host_binding_record(controlling.mob_id.as_ref())
        .await
        .materialized
        .get(PLACED)
        .cloned()
        .expect("the host's row of the placed member")
        .spec;
    fixture.shutdown().await;
    recorded
}

/// A member of a profile with the mob's operator tools: its host mounts the
/// work order tools beside them, and the member's own call accepts.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_on_a_real_host_accepts_an_offer_by_its_own_tool_call() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let spec = a_member_of_the_profile_accepts_on_a_real_host("orders-real", PROFILE).await;
    assert!(
        spec.profile.tools.mob && spec.overlay.work_orders,
        "this member has the operator tools and the work order tools"
    );
}

/// The common worker: a member of a profile WITHOUT the mob's operator
/// tools. The work order tools are the only tools its host forwards to the
/// controlling host, and the member's own call accepts all the same: the
/// work order tools do not ride on the operator tools.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_without_operator_tools_accepts_an_offer_by_its_own_tool_call() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let spec =
        a_member_of_the_profile_accepts_on_a_real_host("orders-real-plain", "quiet-worker").await;
    assert!(
        !spec.profile.tools.mob && !spec.profile.tools.workgraph,
        "this member's profile gives it neither the operator tools nor the WorkGraph tools"
    );
    assert!(
        spec.overlay.work_orders,
        "the work order tools are the controlling host's choice for the placement"
    );
}

/// A member host that serves the work order tools offers them to the
/// members that were given them and to no other. The controlling host names
/// another profile; a member of a profile it did not name is built on the
/// same host with its operator tools, and its model is offered no work
/// order tool and no other WorkGraph tool.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_that_was_not_given_the_tools_is_offered_none_of_them() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let model = LateBoundToolCall::new();
    let fixture = spawn_host_daemon_fixture(HostFixtureOptions {
        member_llm_client: Some(model.clone()),
        ..HostFixtureOptions::named("orders-unnamed-host")
            .with_member_build()
            .with_member_work_orders()
    })
    .await
    .expect("the member host starts");
    let workgraph = host_workgraph();
    let controlling = create_controlling_mob_with_builder("orders-unnamed", move |builder| {
        builder
            .with_workgraph_service(Some(workgraph))
            .with_placed_member_work_order_tools(["quiet-worker"])
    })
    .await;
    let report = controlling.bind_fixture(&fixture).await;
    controlling
        .spawn_placed(PROFILE, PLACED, &report.host_id)
        .await
        .expect("the placed spawn commits on the real host");
    let spec = fixture
        .host_binding_record(controlling.mob_id.as_ref())
        .await
        .materialized
        .get(PLACED)
        .cloned()
        .expect("the host's row of the placed member")
        .spec;
    assert!(
        spec.profile.tools.mob && !spec.overlay.work_orders,
        "this member has the operator tools and was not given the work order tools"
    );

    controlling
        .handle
        .member(&meerkat_mob::AgentIdentity::from(PLACED))
        .await
        .expect("the placed member's handle")
        .send("say ok", meerkat_core::HandlingMode::Queue)
        .await
        .expect("the member's turn is delivered to its host");
    wait_until("the member's model to be asked", || async {
        model.asked() > 0
    })
    .await;

    let offered = model.offered();
    assert!(
        offered.iter().any(|name| name == "list_members"),
        "the host's build offers the member its operator tools: {offered:?}"
    );
    assert_eq!(
        model.offered_workgraph_tools(),
        Vec::<String>::new(),
        "a member that was not given the tools is offered no work order tool: {offered:?}"
    );

    fixture.shutdown().await;
}

/// Whether `value` names a member `name` at any depth.
fn names_member(value: &Value, name: &str) -> bool {
    match value {
        Value::Object(members) => members
            .iter()
            .any(|(key, inner)| key == name || names_member(inner, name)),
        Value::Array(items) => items.iter().any(|inner| names_member(inner, name)),
        _ => false,
    }
}

/// What an operator does before a host of either side goes back to an
/// earlier release. A member that was given the work order tools has a spec
/// that states them, and each host keeps that spec in the member's stored
/// spawn record: the controlling host in its placed spawn record, the member
/// host in the member's row of its binding record. An earlier release reads
/// neither, because its spec refuses a member it does not know. The
/// member's retirement removes both: the placed spawn record is deleted and
/// the member host's binding record no longer names `work_orders`.
#[tokio::test(flavor = "multi_thread")]
async fn a_retirement_removes_the_stored_spec_that_states_the_work_order_tools() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = spawn_host_daemon_fixture(
        HostFixtureOptions::named("orders-retired-host")
            .with_member_build()
            .with_member_work_orders(),
    )
    .await
    .expect("the member host starts");
    let workgraph = host_workgraph();
    let controlling = create_controlling_mob_with_builder("orders-retired", move |builder| {
        builder
            .with_workgraph_service(Some(workgraph))
            .with_placed_member_work_order_tools([PROFILE])
    })
    .await;
    let report = controlling.bind_fixture(&fixture).await;
    controlling
        .spawn_placed(PROFILE, PLACED, &report.host_id)
        .await
        .expect("the placed spawn commits on the real host");

    let placed_spawn = controlling
        .storage_metadata
        .load_placed_spawn(&controlling.mob_id, PLACED)
        .await
        .expect("the placed spawn record reads")
        .expect("the controlling host's placed spawn record of the member");
    assert!(
        placed_spawn.spec.overlay.work_orders,
        "the controlling host's placed spawn record holds the spec that states the tools"
    );
    let stored = serde_json::to_value(&placed_spawn).expect("the placed spawn record encodes");
    assert!(
        names_member(&stored, "work_orders"),
        "the placed spawn record names the member as it is stored: {stored}"
    );
    let on_host = fixture
        .host_binding_record(controlling.mob_id.as_ref())
        .await;
    assert!(
        on_host
            .materialized
            .get(PLACED)
            .expect("the member host's row of the placed member")
            .spec
            .overlay
            .work_orders,
        "the member host's binding record holds the spec that states the tools"
    );
    let stored = serde_json::to_value(&on_host).expect("the binding record encodes");
    assert!(
        names_member(&stored, "work_orders"),
        "the member host's binding record names the member as it is stored: {stored}"
    );

    controlling
        .handle
        .retire(meerkat_mob::AgentIdentity::from(PLACED))
        .await
        .expect("the placed member retires");

    assert!(
        controlling
            .storage_metadata
            .load_placed_spawn(&controlling.mob_id, PLACED)
            .await
            .expect("the placed spawn record reads")
            .is_none(),
        "the retirement deletes the controlling host's placed spawn record"
    );
    let on_host = fixture
        .host_binding_record(controlling.mob_id.as_ref())
        .await;
    assert!(
        !on_host.materialized.contains_key(PLACED),
        "the retirement removes the member host's row of the member"
    );
    let stored = serde_json::to_value(&on_host).expect("the binding record encodes");
    assert!(
        !names_member(&stored, "work_orders"),
        "the member host's binding record names the member nowhere after the retirement: {stored}"
    );

    fixture.shutdown().await;
}

/// The spec the controlling host writes for a member of a declared profile:
/// the sample worker with the work order tools.
fn spec_with_work_order_tools(mob_id: &str, identity: &str) -> PortableMemberSpec {
    let mut spec = sample_portable_member_spec(mob_id, identity, PROFILE);
    spec.overlay.work_orders = true;
    spec
}

/// One raw command to the real host as its supervisor, and the host's reply.
async fn to_host(
    supervisor: &support::PeerCommsEndpoint,
    fixture: &support::HostDaemonFixture,
    command: BridgeCommand,
) -> BridgeReply {
    supervisor
        .send_bridge_command_raw(
            &fixture.host_peer_descriptor(),
            &command,
            FIXTURE_BRIDGE_TIMEOUT,
        )
        .await
        .expect("the member host answers")
}

/// What the host says of `identity` in its status answer for `mob_id`:
/// whether it is listed, and whether it is healthy.
async fn health_on_host(
    supervisor: &support::PeerCommsEndpoint,
    fixture: &support::HostDaemonFixture,
    mob_id: &str,
    identity: &str,
) -> Option<bool> {
    let reply = to_host(
        supervisor,
        fixture,
        raw_host_status_command(supervisor, mob_id, 1),
    )
    .await;
    let BridgeReply::HostStatus(status) = &reply else {
        panic!("expected the host's status, got {reply:?}");
    };
    status
        .members
        .iter()
        .find(|member| member.agent_identity == identity)
        .map(|member| member.healthy)
}

/// A member host that was started without member work orders does not state
/// the capability and refuses to build a member whose spec gives it the
/// tools: `unsupported`, naming the member, with nothing built. The same
/// member without the tools is built there as ever.
#[tokio::test(flavor = "multi_thread")]
async fn a_real_host_started_without_the_choice_builds_no_member_given_the_tools() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    const MOB: &str = "orders-host-plain";
    let fixture = spawn_host_daemon_fixture(
        HostFixtureOptions::named("orders-plain-host").with_member_build(),
    )
    .await
    .expect("the member host starts");
    let supervisor = spawn_peer_comms_endpoint("orders-plain-supervisor", true, None).await;
    supervisor.trust(fixture.host_peer_descriptor()).await;

    let bound = to_host(
        &supervisor,
        &fixture,
        raw_bind_host_command(&supervisor, MOB, &fixture.current_descriptor(), 1),
    )
    .await;
    let BridgeReply::BindHost(bound) = &bound else {
        panic!("expected a bind answer, got {bound:?}");
    };
    assert!(
        !bound.capabilities.member_work_orders,
        "a host started without the choice does not state the capability"
    );

    let refused = to_host(
        &supervisor,
        &fixture,
        BridgeCommand::MaterializeMember(sample_materialize_payload(
            &supervisor,
            1,
            spec_with_work_order_tools(MOB, PLACED),
            1,
            1,
            MaterializeLaunchMode::Fresh {},
        )),
    )
    .await;
    let BridgeReply::Rejected { cause, reason } = &refused else {
        panic!("expected the build to be refused, got {refused:?}");
    };
    assert_eq!(*cause, BridgeRejectionCause::Unsupported, "{reason}");
    assert!(
        reason.contains(&format!("'{PLACED}'")),
        "the refusal names the member: {reason}"
    );
    assert_eq!(
        health_on_host(&supervisor, &fixture, MOB, PLACED).await,
        None,
        "nothing was built for the refused member"
    );

    // Control: the same member without the tools is built on this host.
    let built = to_host(
        &supervisor,
        &fixture,
        BridgeCommand::MaterializeMember(sample_materialize_payload(
            &supervisor,
            1,
            sample_portable_member_spec(MOB, PLACED, PROFILE),
            1,
            1,
            MaterializeLaunchMode::Fresh {},
        )),
    )
    .await;
    assert!(
        matches!(built, BridgeReply::MemberMaterialized(_)),
        "a member without the tools is built: {built:?}"
    );
    assert_eq!(
        health_on_host(&supervisor, &fixture, MOB, PLACED).await,
        Some(true)
    );

    fixture.shutdown().await;
}

/// A member host that is started again WITHOUT member work orders still
/// starts and still answers. The member that was given the tools is not
/// revived (a member is never built without the tools its spawn recorded)
/// and is reported unhealthy; the host's other member is revived. Started
/// again with the choice, the host revives both.
#[tokio::test(flavor = "multi_thread")]
async fn a_host_started_again_without_the_choice_revives_its_other_members() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    const MOB: &str = "orders-host-restart";
    const PLAIN: &str = "b3";
    let fixture = spawn_host_daemon_fixture(
        HostFixtureOptions::named("orders-restart-host")
            .with_member_build()
            .with_member_work_orders(),
    )
    .await
    .expect("the member host starts");
    let supervisor = spawn_peer_comms_endpoint("orders-restart-supervisor", true, None).await;
    supervisor.trust(fixture.host_peer_descriptor()).await;

    let bound = to_host(
        &supervisor,
        &fixture,
        raw_bind_host_command(&supervisor, MOB, &fixture.current_descriptor(), 1),
    )
    .await;
    let BridgeReply::BindHost(bound) = &bound else {
        panic!("expected a bind answer, got {bound:?}");
    };
    assert!(
        bound.capabilities.member_work_orders,
        "a host started with the choice states the capability"
    );
    for (identity, spec) in [
        (PLACED, spec_with_work_order_tools(MOB, PLACED)),
        (PLAIN, sample_portable_member_spec(MOB, PLAIN, PROFILE)),
    ] {
        let built = to_host(
            &supervisor,
            &fixture,
            BridgeCommand::MaterializeMember(sample_materialize_payload(
                &supervisor,
                1,
                spec,
                1,
                1,
                MaterializeLaunchMode::Fresh {},
            )),
        )
        .await;
        assert!(
            matches!(built, BridgeReply::MemberMaterialized(_)),
            "{identity} is built on a host that serves the tools: {built:?}"
        );
    }

    let fixture = fixture
        .partition()
        .await
        .without_member_work_orders()
        .restore()
        .await;
    assert_eq!(
        health_on_host(&supervisor, &fixture, MOB, PLACED).await,
        Some(false),
        "the member given the tools is listed and not revived"
    );
    assert_eq!(
        health_on_host(&supervisor, &fixture, MOB, PLAIN).await,
        Some(true),
        "the host's other member is revived"
    );

    // Started again with the choice, the host revives both.
    let fixture = fixture
        .partition()
        .await
        .with_member_work_orders()
        .restore()
        .await;
    assert_eq!(
        health_on_host(&supervisor, &fixture, MOB, PLACED).await,
        Some(true),
        "with the choice back, the member given the tools is revived"
    );
    assert_eq!(
        health_on_host(&supervisor, &fixture, MOB, PLAIN).await,
        Some(true)
    );

    fixture.shutdown().await;
}

/// The stated limit of the member host's choice, on a host of this release:
/// the host is started again WITHOUT member work orders while a member that
/// was given the tools is still placed on it. The controlling host keeps the
/// declaration it recorded: after its next status poll the hosts list shows
/// the host unreachable, with the capability contract as the reason. Its
/// revival of that member is refused by the host. The refusal breaks that
/// member alone: it reads Broken with the refusal as its error, a later
/// wake answers the recorded refusal, the host has built nothing for it,
/// and the host's other member still serves a turn.
#[tokio::test(flavor = "multi_thread")]
async fn a_revival_the_host_refuses_breaks_that_member_alone() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    const PLAIN: &str = "b3";
    const PLAIN_PROFILE: &str = "quiet-worker";
    let fixture = spawn_host_daemon_fixture(
        HostFixtureOptions::named("orders-revival-host")
            .with_member_build()
            .with_member_work_orders(),
    )
    .await
    .expect("the member host starts");
    let workgraph = host_workgraph();
    let controlling = create_controlling_mob_with_builder(
        "orders-revival",
        configured(workgraph.clone(), Declared::Both),
    )
    .await;
    let report = controlling.bind_fixture(&fixture).await;
    controlling
        .spawn_placed(PROFILE, PLACED, &report.host_id)
        .await
        .expect("the placed spawn of the member given the tools commits");
    controlling
        .spawn_placed(PLAIN_PROFILE, PLAIN, &report.host_id)
        .await
        .expect("the placed spawn of the host's other member commits");
    let row = fixture
        .host_binding_record(controlling.mob_id.as_ref())
        .await
        .materialized
        .get(PLACED)
        .cloned()
        .expect("the host's row of the member given the tools");
    let session_id = meerkat_core::SessionId::parse(&row.session_id).expect("session id");

    // The host is started again without the option: it does not revive the
    // member that was given the tools.
    let fixture = fixture
        .partition()
        .await
        .without_member_work_orders()
        .restore()
        .await;

    // One status poll of the controlling host later, the mob's hosts list
    // shows the host unreachable, with the capability contract as the
    // reason: the mob keeps the declaration it recorded and takes nothing
    // from a status answer that no longer states it.
    wait_until(
        "a status poll to record the host's capability violation",
        || async {
            controlling
                .handle
                .hosts()
                .expect("the hosts list")
                .hosts
                .iter()
                .any(|host| {
                    host.host_id.0 == report.host_id
                        && host.freshness_reason.as_deref()
                            == Some("host_capability_contract_violation")
                })
        },
    )
    .await;
    let listed = controlling
        .handle
        .hosts()
        .expect("the hosts list")
        .hosts
        .into_iter()
        .find(|host| host.host_id.0 == report.host_id)
        .expect("the bound host is listed");
    assert_eq!(
        listed.control_reachability,
        Some(meerkat_contracts::wire::WireReachability::Unreachable),
        "a host whose status answer is refused reads unreachable"
    );
    assert_eq!(
        listed
            .capabilities
            .as_ref()
            .map(|capabilities| capabilities.member_work_orders),
        Some(true),
        "the recorded declaration stays"
    );

    // The first delivery finds the member gone from its host and drives the
    // controlling host's revival, which the host refuses. From then on a
    // wake answers the recorded refusal.
    let placed = controlling
        .handle
        .member(&meerkat_mob::AgentIdentity::from(PLACED))
        .await
        .expect("the placed member's handle");
    let _first = placed
        .send("are you there?", meerkat_core::HandlingMode::Queue)
        .await;
    wait_until("the refused revival to be recorded", || async {
        matches!(
            placed
                .send("again", meerkat_core::HandlingMode::Queue)
                .await,
            Err(meerkat_mob::MobError::MemberRestoreFailed { .. })
        )
    })
    .await;
    let refused = placed
        .send("once more", meerkat_core::HandlingMode::Queue)
        .await
        .expect_err("a Broken member takes no turn");
    let meerkat_mob::MobError::MemberRestoreFailed { reason, hold, .. } = &refused else {
        panic!("expected the recorded restore failure, got {refused:?}");
    };
    assert!(
        hold.is_none(),
        "a host's refusal is no resume hold: {hold:?}"
    );
    assert!(
        reason.contains(&format!("placed revival of '{PLACED}'"))
            && reason.contains("does not serve them"),
        "the recorded reason is the host's refusal of the revival: {reason}"
    );

    let status = controlling
        .handle
        .member_status(&meerkat_mob::AgentIdentity::from(PLACED))
        .await
        .expect("the member's status");
    assert_eq!(status.status, meerkat_mob::MobMemberStatus::Broken);
    let printed = status.error.as_deref().unwrap_or_default();
    assert!(
        printed.contains(&format!("placed revival of '{PLACED}'"))
            && printed.contains("does not serve them"),
        "the status prints the refusal as the member's error: {printed}"
    );
    assert!(
        !fixture
            .member_session_service()
            .has_live_session(&session_id)
            .await
            .unwrap_or(false),
        "the host built nothing for the refused member"
    );

    // That member alone, and with the host's violation recorded: the host's
    // other member serves a turn.
    controlling
        .handle
        .member(&meerkat_mob::AgentIdentity::from(PLAIN))
        .await
        .expect("the other member's handle")
        .send("still here?", meerkat_core::HandlingMode::Queue)
        .await
        .expect("the host's other member serves a turn");

    fixture.shutdown().await;
}

// ---------------------------------------------------------------------------
// The member host's declaration as a contract the controlling host holds it to
// ---------------------------------------------------------------------------

/// The reason the controlling host records for a status answer that breaks
/// the host's capability contract.
const CAPABILITY_CONTRACT_VIOLATION: &str = "host_capability_contract_violation";

/// What the controlling host shows for its one member host: the recorded
/// member work orders declaration and the reason of its last observation.
fn host_shown(controlling: &support::ControllingMob) -> (Option<bool>, Option<String>) {
    let mut hosts = controlling.handle.hosts().expect("the hosts list").hosts;
    assert_eq!(hosts.len(), 1, "one member host is bound");
    let host = hosts.remove(0);
    (
        host.capabilities
            .map(|capabilities| capabilities.member_work_orders),
        host.freshness_reason,
    )
}

/// A profile declared for work order tools is placed only on a member host
/// that declared member work orders. On a host that declared nothing the
/// spawn is refused with the host named and nothing is sent to it. Once the
/// host declares and is bound again, the same spawn commits.
#[tokio::test(flavor = "multi_thread")]
async fn a_declared_profile_is_not_placed_on_a_host_that_declared_nothing() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let label = "orders-silent-host";
    let controlling =
        create_controlling_mob_with_builder(label, configured(host_workgraph(), Declared::Both))
            .await;
    let scripted = spawn_scripted_host_peer(&format!("{label}-host")).await;
    let report = controlling.bind_scripted(&scripted).await;
    assert_eq!(
        host_shown(&controlling).0,
        Some(false),
        "a host that declared nothing is recorded so"
    );
    let member =
        Arc::new(spawn_peer_comms_endpoint(&format!("{label}-member-{PLACED}"), true, None).await);
    scripted.script_member_identity(PLACED, member_identity_of(&member));

    let refused = controlling
        .spawn_placed(PROFILE, PLACED, &report.host_id)
        .await
        .err();
    assert!(
        matches!(
            &refused,
            Some(meerkat_mob::MobError::MemberWorkOrdersNotDeclared { host_id })
                if host_id == &report.host_id
        ),
        "the refusal names the host that declared nothing: {refused:?}"
    );
    assert_eq!(
        scripted.materialize_count(),
        0,
        "nothing is sent to a host that did not declare"
    );

    scripted.declare_member_work_orders();
    controlling.bind_scripted(&scripted).await;
    assert_eq!(
        host_shown(&controlling).0,
        Some(true),
        "a bind of the bound host takes its declaration anew"
    );
    let placed = controlling
        .spawn_placed(PROFILE, PLACED, &report.host_id)
        .await
        .err();
    assert!(
        placed.is_none(),
        "the placed spawn commits once the host declared: {placed:?}"
    );
    assert_eq!(scripted.materialize_count(), 1);

    scripted.shutdown();
}

/// A member host stops declaring member work orders while a member admitted
/// under the declaration is placed on it. The controlling host keeps the
/// recorded declaration, records each status answer without it as the host's
/// failure, and runs on: the placed member is still answered as itself and
/// can be retired. With the member retired, the next status answer is taken
/// with what the host declares now.
#[tokio::test(flavor = "multi_thread")]
async fn a_host_that_stops_declaring_fails_its_status_checks_until_the_member_is_retired() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let orders = orders("orders-withdrawn", Declared::Both).await;
    assert_eq!(
        host_shown(&orders.controlling).0,
        Some(true),
        "the bound host's declaration is recorded"
    );

    orders.scripted.withdraw_member_work_orders();
    wait_until(
        "a status answer without the declaration to be the host's failure",
        || async {
            host_shown(&orders.controlling).1.as_deref() == Some(CAPABILITY_CONTRACT_VIOLATION)
        },
    )
    .await;
    assert_eq!(
        host_shown(&orders.controlling).0,
        Some(true),
        "the recorded declaration stays while the member is placed there"
    );

    // The mob runs on: the placed member is still answered as itself.
    let pending_answer = answer(
        "the member's pending orders while its host fails the check",
        &orders.ask("req-pending-withdrawn", pending()).await,
    );
    assert!(listed(&pending_answer).is_empty(), "{pending_answer}");

    // The member can be retired.
    let responder = spawn_scripted_member_turn_responder(Arc::clone(&orders.member));
    let retired = orders
        .controlling
        .handle
        .retire(meerkat_mob::AgentIdentity::from(PLACED))
        .await
        .err();
    responder.shutdown_and_join().await;
    assert!(
        retired.is_none(),
        "the member is retired while its host fails the check: {retired:?}"
    );

    wait_until(
        "the next status answer to be taken with what the host declares now",
        || async { host_shown(&orders.controlling).0 == Some(false) },
    )
    .await;

    orders.scripted.shutdown();
}

/// The rising twin of the row above: a member host that starts declaring
/// member work orders after its bind is taken at its word by the next status
/// answer of the running mob, and nobody binds it again. Until then a
/// profile declared for the tools is not placed on it; afterwards the same
/// spawn commits and its spec carries the tools.
#[tokio::test(flavor = "multi_thread")]
async fn a_host_that_starts_declaring_is_taken_at_its_next_status_answer() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let label = "orders-declared-later";
    let controlling =
        create_controlling_mob_with_builder(label, configured(host_workgraph(), Declared::Both))
            .await;
    let scripted = spawn_scripted_host_peer(&format!("{label}-host")).await;
    let report = controlling.bind_scripted(&scripted).await;
    assert_eq!(
        host_shown(&controlling).0,
        Some(false),
        "a host that declared nothing is recorded so"
    );
    let member =
        Arc::new(spawn_peer_comms_endpoint(&format!("{label}-member-{PLACED}"), true, None).await);
    scripted.script_member_identity(PLACED, member_identity_of(&member));
    let refused = controlling
        .spawn_placed(PROFILE, PLACED, &report.host_id)
        .await
        .err();
    assert!(
        matches!(
            &refused,
            Some(meerkat_mob::MobError::MemberWorkOrdersNotDeclared { host_id })
                if host_id == &report.host_id
        ),
        "before the host declares, the spawn is refused with the host named: {refused:?}"
    );

    // The host declares from now on, and no bind follows.
    scripted.declare_member_work_orders();
    wait_until(
        "the next status answer to be taken with what the host declares now",
        || async { host_shown(&controlling).0 == Some(true) },
    )
    .await;
    let placed = controlling
        .spawn_placed(PROFILE, PLACED, &report.host_id)
        .await
        .err();
    assert!(
        placed.is_none(),
        "the placed spawn commits once a status answer carried the declaration: {placed:?}"
    );
    assert_eq!(scripted.materialize_count(), 1);
    let written = spec_sent_to(&scripted, PLACED);
    assert_eq!(written["overlay"]["work_orders"], json!(true), "{written}");

    scripted.shutdown();
}

/// The requirement survives a restart of the controlling host: the committed
/// carrier's recovery restores that the member was admitted with member work
/// orders, so a bind of its host without the declaration is refused after
/// the restart as before it, and the recorded declaration stays.
#[tokio::test(flavor = "multi_thread")]
async fn a_restarted_controlling_host_still_holds_the_member_host_to_its_declaration() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let orders = orders("orders-held-after-restart", Declared::Both).await;
    let orders = orders.restart_controlling_host(Declared::Both).await;
    assert_eq!(
        host_shown(&orders.controlling).0,
        Some(true),
        "the recovered host record keeps the declaration"
    );

    orders.scripted.withdraw_member_work_orders();
    let refused = orders
        .controlling
        .handle
        .bind_host(descriptor_to_bind_request(&orders.scripted.descriptor))
        .await
        .err();
    assert!(
        matches!(
            &refused,
            Some(meerkat_mob::MobError::HostCapabilityContractViolation { missing, .. })
                if missing.iter().map(String::as_str).eq(["member_work_orders"])
        ),
        "a bind of the host without the declaration is refused after the restart: {refused:?}"
    );
    assert_eq!(
        host_shown(&orders.controlling).0,
        Some(true),
        "the refused bind leaves the recorded declaration"
    );

    orders.scripted.shutdown();
}
