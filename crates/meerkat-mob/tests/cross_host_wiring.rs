//! Multi-host mobs phase 4 — cross-host wiring install (§10.4 / §6.2): the
//! four §11 runtime rows T-W1..T-W4.
//!
//! Deterministic two-hosts-in-one-process battery (loopback TCP acceptor,
//! TestClient members, no live providers) — ungated, so it rides the
//! `cargo int` GitHub-CI ratchet. Assertions are machine facts first: the
//! roster wiring projection (`RosterEntry.wired_to`), the route-install
//! obligation projection (`MobHandle::route_installs`, ADJ-P4-9a), the
//! member session's MeerkatMachine-owned `direct_peer_endpoints` trust rows
//! (host side), and the comms runtime's public trust projection (controlling
//! side) — plus REAL delivery differentials: a verified transport ack is a
//! delivery-admission PROOF (the receiving io task acks only after inbox
//! admission through the trust gate).
//!
//! No sleeps: readiness is deadline-polled; bounded-non-delivery attempts
//! carry an explicit attempt bound because the router's ack wait is not
//! test-tunable (DEC-P4H-11).

#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use meerkat_core::{HandlingMode, SendReceipt};
use meerkat_mob::MobError;
use meerkat_mob::runtime::bridge_protocol::BridgeRejectionCause;
use meerkat_mob::{AgentIdentity, MobEventKind, SpawnMemberSpec};
use support::{
    ControllingMob, HostFixtureOptions, PeerCommsEndpoint, REAL_COMMS_TEST_LOCK, ScriptedHostPeer,
    StallGate, create_controlling_mob, member_client_replying_from_file, member_identity_of,
    member_realm, scripted_member_client_calling_tool_then_completing,
    scripted_member_client_stalling, send_peer_text, spawn_host_daemon_fixture,
    spawn_peer_comms_endpoint, spawn_scripted_host_peer, spawn_scripted_member_turn_responder,
};

const WAIT: Duration = Duration::from_mins(1);

/// Bound on a send attempt whose ack must NOT arrive (receiver-side drop):
/// real member runtimes are factory-built, so the router ack timeout is not
/// test-tunable — the row bounds the attempt itself and asserts non-delivery
/// at the receiver instead (DEC-P4H-11 differential discipline).
const SEND_ATTEMPT_BOUND: Duration = Duration::from_secs(3);

async fn wait_until<F, Fut>(what: &str, mut predicate: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    tokio::time::timeout(WAIT, async {
        loop {
            if predicate().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

fn identity(name: &str) -> AgentIdentity {
    AgentIdentity::from(name)
}

fn runtime_delivery_proves_admission(delivery: &meerkat_core::comms::PeerDeliveryOutcome) -> bool {
    match delivery {
        meerkat_core::comms::PeerDeliveryOutcome::Acked => true,
        meerkat_core::comms::PeerDeliveryOutcome::DurablyResolved { outcome } => {
            outcome.is_durable_admission()
        }
        meerkat_core::comms::PeerDeliveryOutcome::Queued
        | meerkat_core::comms::PeerDeliveryOutcome::VolatileHandedOff => false,
        _ => false,
    }
}

fn peer_message_receipt_proves_admission(receipt: &SendReceipt) -> bool {
    matches!(
        receipt,
        SendReceipt::PeerMessageSent { delivery, .. }
            if runtime_delivery_proves_admission(delivery)
    )
}

async fn spawn_local_worker(controlling: &ControllingMob, member: &str) {
    controlling
        .handle
        .spawn_spec(SpawnMemberSpec::new("worker", member))
        .await
        .unwrap_or_else(|error| panic!("spawn local worker {member}: {error}"));
}

/// The route-install obligation set is at rest: projection complete, no
/// outstanding rows (FLAG-4a seam, ADJ-P4-9a).
async fn route_installs_at_rest(controlling: &ControllingMob) -> bool {
    let installs = controlling
        .handle
        .route_installs()
        .await
        .expect("route installs projection");
    installs.complete && installs.outstanding.is_empty()
}

/// Public readiness of a placed member. `comms_reachability` is recorded by
/// the member event pump, which polls only while a consumer holds it, so the
/// caller must hold the member's public event subscription (`_consumer`) for
/// readiness to be observable at all.
async fn public_remote_member_ready(
    controlling: &ControllingMob,
    member: &str,
    host_id: &str,
    session_id: &str,
    _consumer: &meerkat_core::comms::EventStream,
) -> bool {
    let Ok(snapshot) = controlling.handle.member_status(&identity(member)).await else {
        return false;
    };
    snapshot.placement.as_deref() == Some(host_id)
        && snapshot
            .current_session_id
            .as_ref()
            .map(ToString::to_string)
            .as_deref()
            == Some(session_id)
        && snapshot.control_reachability
            == Some(meerkat_contracts::wire::WireReachability::Reachable)
        && snapshot.comms_reachability == Some(meerkat_contracts::wire::WireReachability::Reachable)
        && route_installs_at_rest(controlling).await
}

/// Assert one send attempt is NOT admitted by the receiver within the bound.
/// Acceptable outcomes: an immediate typed sender-side refusal (no trust row
/// for the recipient), an unacked receipt, or the attempt out-waiting the
/// bound (envelope dropped at receiver admission ⇒ no transport ack). A
/// verified ack is the one failure shape.
async fn assert_send_not_admitted(
    from: &Arc<dyn meerkat_core::agent::CommsRuntime>,
    to: meerkat_core::comms::PeerId,
    body: &str,
) {
    match tokio::time::timeout(SEND_ATTEMPT_BOUND, send_peer_text(from, to, body)).await {
        Err(_elapsed) => {}
        Ok(Err(_typed_refusal)) => {}
        Ok(Ok(receipt)) => {
            assert!(
                !peer_message_receipt_proves_admission(&receipt)
                    && !matches!(
                        receipt,
                        SendReceipt::PeerMessageSent {
                            delivery: meerkat_core::comms::PeerDeliveryOutcome::VolatileHandedOff,
                            ..
                        }
                    ),
                "send must not be admitted by the receiver, got {receipt:?}"
            );
        }
    }
}

fn edge_pairs(edges: &[meerkat_mob::MemberWireEdge]) -> BTreeSet<(String, String)> {
    edges
        .iter()
        .map(|edge| (edge.a.as_str().to_string(), edge.b.as_str().to_string()))
        .collect()
}

// ==========================================================================
// T-W1 — mixed-placement batch: both transports installed, both usable
// ==========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn batch_wiring_with_mixed_placements_installs_both_transports() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture =
        spawn_host_daemon_fixture(HostFixtureOptions::named("xhw-t1-host-b").with_member_build())
            .await
            .expect("spawn member-build host fixture");
    let controlling = create_controlling_mob("xhw-t1").await;
    let report = controlling.bind_fixture(&fixture).await;
    let mob_id = controlling.mob_id.to_string();

    spawn_local_worker(&controlling, "a1").await;
    spawn_local_worker(&controlling, "a2").await;
    controlling
        .spawn_placed("worker", "b2", &report.host_id)
        .await
        .expect("b2 materializes on host B");

    // The phase-3 local-only rejection is GONE: a mixed local/placed batch
    // returns Ok and admits both edges as NEW.
    let batch = controlling
        .handle
        .wire_members_batch([("a1", "a2"), ("a1", "b2")])
        .await
        .expect("mixed-placement batch wires without the local-only reject");
    assert!(
        batch.already_wired.is_empty(),
        "both edges are new: {batch:?}"
    );
    assert_eq!(
        edge_pairs(&batch.wired),
        BTreeSet::from([
            ("a1".to_string(), "a2".to_string()),
            ("a1".to_string(), "b2".to_string()),
        ]),
        "the batch report names both normalized edges as newly wired"
    );

    // Wiring-graph machine fact through the public roster projection.
    let a1_entry = controlling
        .handle
        .get_member(&identity("a1"))
        .await
        .expect("get a1")
        .expect("a1 present");
    assert_eq!(
        a1_entry.wired_to,
        BTreeSet::from([identity("a2"), identity("b2")]),
        "a1 is wired to both peers in the machine graph projection"
    );

    // Exactly ONE durable batch commit carrying both edges — the
    // runtime-observable twin of the one-epoch-bump-per-new-edge machine
    // pins (`member_session_bindings.rs` stays the epoch authority).
    let batch_commits: Vec<BTreeSet<(String, String)>> = controlling
        .storage_events
        .replay_all()
        .await
        .expect("replay durable mob events")
        .iter()
        .filter_map(|event| match &event.kind {
            MobEventKind::MembersWiredBatch { edges } => Some(edge_pairs(edges)),
            _ => None,
        })
        .collect();
    assert_eq!(
        batch_commits.len(),
        1,
        "exactly one durable batch wiring commit"
    );
    assert_eq!(
        batch_commits[0],
        edge_pairs(&batch.wired),
        "the durable commit carries exactly the admitted edges"
    );

    // Both install directions realized against the live host: the obligation
    // set is EMPTY after return (fail-closed convergence is observable, and
    // here it is already converged).
    assert!(
        route_installs_at_rest(&controlling).await,
        "no outstanding route-install obligations after a live-host batch"
    );

    // Trust facts. Host side: the member session's MeerkatMachine-owned
    // direct peer set (the exact fact InstallPeerTrust realizes).
    let b2_row = fixture
        .host_binding_record(&mob_id)
        .await
        .materialized
        .get("b2")
        .cloned()
        .expect("b2 materialized row on host B");
    let a1_session = controlling.member_session_id(&identity("a1")).await;
    let a1_runtime = controlling.member_comms_runtime(&a1_session).await;
    let a1_peer = a1_runtime.peer_id().expect("a1 peer id");
    assert!(
        fixture
            .member_trusts_peer(&b2_row.session_id, &a1_peer.to_string())
            .await,
        "b2's machine-gated trust seam holds a1's row"
    );
    let b2_runtime = fixture.member_comms_runtime(&b2_row.session_id).await;
    let b2_peer = b2_runtime.peer_id().expect("b2 peer id");
    assert!(
        controlling
            .local_member_trusts_peer(&a1_session, &b2_peer.to_string())
            .await,
        "a1's runtime holds b2's trust row"
    );

    // REAL delivery, both directions and both transports. A verified ack is
    // receiver-admission proof.
    let receipt = controlling
        .handle
        .send_peer_message(
            identity("a1"),
            identity("b2"),
            "t-w1 a1->b2 over loopback tcp",
            HandlingMode::Queue,
        )
        .await
        .expect("a1 -> b2 delivers over the cross-host transport");
    assert!(
        matches!(
            receipt.delivery,
            meerkat_core::comms::PeerDeliveryOutcome::Acked
        ),
        "a1 -> b2 must be receiver-acked, got {receipt:?}"
    );
    let receipt = send_peer_text(&b2_runtime, a1_peer, "t-w1 b2->a1 back-route")
        .await
        .expect("b2 -> a1 delivers");
    assert!(
        peer_message_receipt_proves_admission(&receipt),
        "b2 -> a1 must be receiver-acked, got {receipt:?}"
    );
    let receipt = controlling
        .handle
        .send_peer_message(
            identity("a1"),
            identity("a2"),
            "t-w1 a1->a2 inproc arm",
            HandlingMode::Queue,
        )
        .await
        .expect("a1 -> a2 delivers on the local arm");
    assert!(
        matches!(
            &receipt.delivery,
            meerkat_core::comms::PeerDeliveryOutcome::DurablyResolved { outcome }
                if outcome.is_durable_admission()
        ),
        "a1 -> a2 must be durably admitted by the in-process runtime, got {receipt:?}"
    );

    fixture.shutdown().await;
}

// ==========================================================================
// T-W1R — member-host restart restores volatile peer trust automatically
// ==========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn host_restart_reinstalls_wired_peer_trust_without_manual_drive() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture =
        spawn_host_daemon_fixture(HostFixtureOptions::named("xhw-t1r-host-b").with_member_build())
            .await
            .expect("spawn member-build host fixture");
    let controlling = create_controlling_mob("xhw-t1r").await;
    let report = controlling.bind_fixture(&fixture).await;
    let mob_id = controlling.mob_id.to_string();

    spawn_local_worker(&controlling, "a1").await;
    controlling
        .spawn_placed("worker", "b2", &report.host_id)
        .await
        .expect("b2 materializes on host B");
    controlling
        .handle
        .wire(identity("a1"), identity("b2"))
        .await
        .expect("wire local a1 to placed b2");
    assert!(route_installs_at_rest(&controlling).await);

    let b2_before = fixture
        .host_binding_record(&mob_id)
        .await
        .materialized
        .get("b2")
        .cloned()
        .expect("b2 materialized row before restart");
    // Keep the public placed-member event subscription alive across the
    // restart. This is the real consumer that drives PollMemberEvents and
    // therefore the fast boot-incarnation barrier under test.
    let b2_events = controlling
        .handle
        .subscribe_agent_events(&identity("b2"))
        .await
        .expect("subscribe to b2 events through the public API");
    wait_until("initial public remote-member readiness", || async {
        public_remote_member_ready(
            &controlling,
            "b2",
            &report.host_id,
            &b2_before.session_id,
            &b2_events,
        )
        .await
    })
    .await;
    let a1_session = controlling.member_session_id(&identity("a1")).await;
    let a1_runtime = controlling.member_comms_runtime(&a1_session).await;
    let a1_peer = a1_runtime.peer_id().expect("a1 peer id");
    assert!(
        fixture
            .member_trusts_peer(&b2_before.session_id, &a1_peer.to_string())
            .await,
        "precondition: b2 trusts a1 before host restart"
    );

    // Partition and restart only the member host over the same host identity,
    // endpoint, durable binding rows, member realm, and logical member. The
    // revived member intentionally starts with no volatile wired-peer trust
    // rows. No operator `drive_route_installs` call and no rebind ceremony
    // follows.
    let partitioned = fixture.partition().await;
    wait_until("public reachability to observe the host outage", || async {
        let Ok(snapshot) = controlling.handle.member_status(&identity("b2")).await else {
            return false;
        };
        snapshot.control_reachability != Some(meerkat_contracts::wire::WireReachability::Reachable)
            || snapshot.comms_reachability
                != Some(meerkat_contracts::wire::WireReachability::Reachable)
    })
    .await;
    let fixture = partitioned.restore().await;
    let b2_after = fixture
        .host_binding_record(&mob_id)
        .await
        .materialized
        .get("b2")
        .cloned()
        .expect("b2 materialized row survives host restart");
    assert_eq!(
        b2_after.session_id, b2_before.session_id,
        "host restart revives the same logical member session"
    );

    wait_until(
        "public remote-member readiness after host restart",
        || async {
            public_remote_member_ready(
                &controlling,
                "b2",
                &report.host_id,
                &b2_after.session_id,
                &b2_events,
            )
            .await
        },
    )
    .await;

    // The send is deliberately immediate after the public predicate turns
    // green. No fixture-private trust read, target log, manual route drive,
    // or grace period may hide a reachability/route-recovery race.
    let receipt = controlling
        .handle
        .send_peer_message(
            identity("a1"),
            identity("b2"),
            "t-w1r after member-host restart",
            HandlingMode::Queue,
        )
        .await
        .expect("host incarnation recovery restores cross-host delivery");
    assert!(
        matches!(
            receipt.delivery,
            meerkat_core::comms::PeerDeliveryOutcome::Acked
        ),
        "post-restart delivery must be receiver-acked, got {receipt:?}"
    );

    fixture.shutdown().await;
}

// ==========================================================================
// A placed member's reply after its host was stopped and came back on the
// same binding carries what the host holds at that turn
// ==========================================================================

/// The rows of `member`'s transcript that follow its input row containing
/// `prompt`, as wire JSON, read through the controlling handle's member
/// history. `None` until an assistant row follows that input row.
async fn reply_rows_after(
    controlling: &ControllingMob,
    member: &str,
    prompt: &str,
) -> Option<Vec<String>> {
    let page = controlling
        .handle
        .member_history(
            meerkat_mob::MobControlPrincipal::Owner,
            identity(member),
            None,
            None,
        )
        .await
        .ok()?;
    let rows: Vec<serde_json::Value> = page
        .page
        .messages
        .iter()
        .filter_map(|row| serde_json::to_value(row).ok())
        .collect();
    let input = rows
        .iter()
        .position(|row| row["role"] != "block_assistant" && row.to_string().contains(prompt))?;
    let after = &rows[input + 1..];
    after
        .iter()
        .any(|row| row["role"] == "block_assistant")
        .then(|| after.iter().map(ToString::to_string).collect())
}

/// [`reply_rows_after`], once the reply is there.
async fn reply_rows(controlling: &ControllingMob, member: &str, prompt: &str) -> Vec<String> {
    tokio::time::timeout(WAIT, async {
        loop {
            if let Some(rows) = reply_rows_after(controlling, member, prompt).await {
                return rows;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {member}'s reply to {prompt}"))
}

/// The controlling mob's roster row of the host `host_id`: its id, bind
/// phase and authority epoch.
fn bound_host_row(
    controlling: &ControllingMob,
    host_id: &str,
) -> (
    String,
    meerkat_contracts::wire::WireHostBindPhase,
    Option<u64>,
) {
    let hosts = controlling.handle.hosts().expect("host roster projection");
    let row = hosts
        .hosts
        .iter()
        .find(|row| row.host_id.0 == host_id)
        .unwrap_or_else(|| panic!("no roster row for host {host_id}: {hosts:?}"));
    (row.host_id.0.clone(), row.bind_phase, row.authority_epoch)
}

/// A value only the member host holds reaches the controlling mob through
/// the placed member's ordinary reply, and after the host was stopped and
/// came back on the same binding the next reply carries the value the host
/// holds at that turn.
///
/// The value is a file on the host's side. The member's model stand-in reads
/// it again for every turn and keeps no copy; the controlling mob is never
/// handed it. The value changes twice: while the host is down, and again
/// once the host is back and the member is ready, before the second turn.
/// The second turn's reply carries the last value and neither earlier one,
/// so a value read once when the host came back and kept would fail it.
///
/// The stop is the fixture's partition: the host daemon is fully quiesced
/// and keeps its identity, address, binding rows and member realm, and the
/// restore boots it over them. No bind follows the first one: the
/// controlling roster's row of the host and the host's own binding record,
/// read again after the second turn, are the same as before the stop, and
/// the member keeps its session.
#[tokio::test(flavor = "multi_thread")]
async fn placed_member_reply_after_host_restart_carries_what_the_host_holds_then() {
    const BEFORE: &str = "host-only-value-alpha-7f3a";
    const WHILE_DOWN: &str = "host-only-value-bravo-91c2";
    const LATEST: &str = "host-only-value-charlie-5d8e";
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;

    let host_side = tempfile::tempdir().expect("host-side directory");
    let value_file = host_side.path().join("value");
    std::fs::write(&value_file, BEFORE).expect("write the host's value");
    // One client for both incarnations of the host daemon: what it answers
    // is what the file holds when a turn asks.
    let member_client = member_client_replying_from_file(&value_file);

    let mut opts = HostFixtureOptions::named("xhw-fresh-host-b").with_member_build();
    opts.member_llm_client = Some(Arc::clone(&member_client));
    let fixture = spawn_host_daemon_fixture(opts)
        .await
        .expect("spawn member-build host fixture");
    let controlling = create_controlling_mob("xhw-fresh").await;
    let report = controlling.bind_fixture(&fixture).await;
    let mob_id = controlling.mob_id.to_string();
    controlling
        .spawn_placed("worker", "b2", &report.host_id)
        .await
        .expect("b2 materializes on host B");

    let b2_before = fixture
        .host_binding_record(&mob_id)
        .await
        .materialized
        .get("b2")
        .cloned()
        .expect("b2 materialized row before the stop");
    // The public placed-member event subscription is the consumer that makes
    // readiness observable; it is held across the stop.
    let b2_events = controlling
        .handle
        .subscribe_agent_events(&identity("b2"))
        .await
        .expect("subscribe to b2 events through the public API");
    wait_until("initial public remote-member readiness", || async {
        public_remote_member_ready(
            &controlling,
            "b2",
            &report.host_id,
            &b2_before.session_id,
            &b2_events,
        )
        .await
    })
    .await;

    let roster_before = bound_host_row(&controlling, &report.host_id);
    assert_eq!(
        roster_before,
        (
            report.host_id.clone(),
            meerkat_contracts::wire::WireHostBindPhase::Bound,
            Some(report.epoch),
        ),
        "the host is bound at the bind's epoch before the stop"
    );
    let binding_before = fixture.host_binding_record(&mob_id).await;

    // Turn one: the reply carries the value the host holds.
    controlling
        .handle
        .member(&identity("b2"))
        .await
        .expect("b2 handle")
        .send("restart-row-turn-one", HandlingMode::Queue)
        .await
        .expect("turn one admits");
    let first = reply_rows(&controlling, "b2", "restart-row-turn-one").await;
    assert!(
        first.iter().any(|row| row.contains(BEFORE)),
        "turn one's reply carries the host's value: {first:?}"
    );
    assert!(
        !first
            .iter()
            .any(|row| row.contains(WHILE_DOWN) || row.contains(LATEST)),
        "turn one's reply cannot carry a value the host did not hold yet: {first:?}"
    );

    // The stop. The host's value changes while the host is down.
    let partitioned = fixture.partition().await;
    wait_until("public reachability to observe the host outage", || async {
        let Ok(snapshot) = controlling.handle.member_status(&identity("b2")).await else {
            return false;
        };
        snapshot.control_reachability != Some(meerkat_contracts::wire::WireReachability::Reachable)
            || snapshot.comms_reachability
                != Some(meerkat_contracts::wire::WireReachability::Reachable)
    })
    .await;
    std::fs::write(&value_file, WHILE_DOWN).expect("change the host's value while it is down");
    let fixture = partitioned
        .restore_with_member_llm_client(member_client)
        .await;

    // The same binding: no bind followed the first one.
    let binding_after = fixture.host_binding_record(&mob_id).await;
    assert_eq!(
        (
            &binding_after.supervisor_peer_id,
            binding_after.epoch,
            binding_after.binding_generation,
        ),
        (
            &binding_before.supervisor_peer_id,
            binding_before.epoch,
            binding_before.binding_generation,
        ),
        "the host's binding record is the one from before the stop"
    );
    let b2_after = binding_after
        .materialized
        .get("b2")
        .cloned()
        .expect("b2 materialized row survives the stop");
    assert_eq!(
        b2_after.session_id, b2_before.session_id,
        "the member keeps its session across the stop"
    );
    wait_until("public remote-member readiness after the stop", || async {
        public_remote_member_ready(
            &controlling,
            "b2",
            &report.host_id,
            &b2_after.session_id,
            &b2_events,
        )
        .await
    })
    .await;
    assert_eq!(
        bound_host_row(&controlling, &report.host_id),
        roster_before,
        "the controlling roster's row of the host is the one from before the stop"
    );

    // The host's value changes again, now that the host is back and the
    // member is ready: a value read once when the host came back, and kept,
    // is not this one.
    std::fs::write(&value_file, LATEST).expect("change the host's value once it is back");

    // Turn two: the reply carries the value the host holds now.
    controlling
        .handle
        .member(&identity("b2"))
        .await
        .expect("b2 handle after the stop")
        .send("restart-row-turn-two", HandlingMode::Queue)
        .await
        .expect("turn two admits");
    let second = reply_rows(&controlling, "b2", "restart-row-turn-two").await;
    assert!(
        second.iter().any(|row| row.contains(LATEST)),
        "turn two's reply carries the value the host holds at that turn: {second:?}"
    );
    assert!(
        !second
            .iter()
            .any(|row| row.contains(BEFORE) || row.contains(WHILE_DOWN)),
        "turn two's reply carries no earlier value: {second:?}"
    );

    // Still the same binding after the turn: nothing bound again on the way.
    let binding_at_the_end = fixture.host_binding_record(&mob_id).await;
    assert_eq!(
        (
            &binding_at_the_end.supervisor_peer_id,
            binding_at_the_end.epoch,
            binding_at_the_end.binding_generation,
        ),
        (
            &binding_before.supervisor_peer_id,
            binding_before.epoch,
            binding_before.binding_generation,
        ),
        "the host's binding record after turn two is the one from before the stop"
    );
    assert_eq!(
        binding_at_the_end
            .materialized
            .get("b2")
            .map(|row| row.session_id.clone()),
        Some(b2_before.session_id.clone()),
        "the member's session after turn two is the one from before the stop"
    );
    assert_eq!(
        bound_host_row(&controlling, &report.host_id),
        roster_before,
        "the controlling roster's row of the host after turn two is the one from before the stop"
    );

    fixture.shutdown().await;
}

// ==========================================================================
// T-W2 / T-W3 — scripted partial install + retry drain (shared scenario)
// ==========================================================================

struct ScriptedWiringScenario {
    controlling: ControllingMob,
    scripted: ScriptedHostPeer,
    probe: Arc<PeerCommsEndpoint>,
    host_id: String,
}

/// Build the §6.2 partial-install window: b2 is "materialized" on a scripted
/// host as a REAL probe-held endpoint (ADJ-P4-10), the first
/// `InstallPeerTrust` is scripted to reject `Unavailable`, and the wire
/// commits the edge while leaving the obligation outstanding.
async fn scripted_partial_install_scenario(label: &str) -> ScriptedWiringScenario {
    let scripted = spawn_scripted_host_peer(&format!("{label}-host")).await;
    let probe = Arc::new(spawn_peer_comms_endpoint(&format!("{label}-b2"), true, None).await);
    scripted.script_member_identity("b2", member_identity_of(&probe));
    scripted.bind_member_endpoint("b2", Arc::clone(&probe));

    let controlling = create_controlling_mob(label).await;
    let report = controlling.bind_scripted(&scripted).await;
    spawn_local_worker(&controlling, "a1").await;
    controlling
        .spawn_placed("worker", "b2", &report.host_id)
        .await
        .expect("b2 placed on the scripted host");

    scripted.reject_next_install_peer_trust(
        BridgeRejectionCause::Unavailable,
        "scripted install rejection",
    );
    controlling
        .handle
        .wire(identity("a1"), identity("b2"))
        .await
        .expect("wire commits the edge and records the obligation — fail closed, never fail quiet");

    ScriptedWiringScenario {
        controlling,
        scripted,
        probe,
        host_id: report.host_id,
    }
}

async fn scripted_converged_wiring_scenario(label: &str) -> ScriptedWiringScenario {
    let scenario = scripted_partial_install_scenario(label).await;
    scenario
        .controlling
        .handle
        .drive_route_installs()
        .await
        .expect("retry initial scripted install to convergence");
    assert!(route_installs_at_rest(&scenario.controlling).await);
    scenario
}

#[cfg(feature = "test-support")]
fn assert_actor_fail_stopped(error: &MobError) {
    assert!(
        matches!(
            error,
            MobError::ActorCommandChannelClosed | MobError::ActorReplyChannelClosed
        ),
        "follow-up command must observe the fail-stopped actor, got {error}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn partial_install_leaves_obligation_and_unusable_edge_fails_closed() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scenario = scripted_partial_install_scenario("xhw-t2").await;
    let ScriptedWiringScenario {
        controlling,
        scripted,
        probe,
        host_id,
    } = &scenario;

    // The edge IS committed — wire/unwire stay the only topology mutators; a
    // failed install never unwinds the graph.
    let a1_entry = controlling
        .handle
        .get_member(&identity("a1"))
        .await
        .expect("get a1")
        .expect("a1 present");
    assert!(
        a1_entry.wired_to.contains(&identity("b2")),
        "the failed install must not unwind the committed edge"
    );

    // The obligation is NAMED by the projection — never a silent Ok.
    let installs = controlling
        .handle
        .route_installs()
        .await
        .expect("route installs projection");
    assert!(
        !installs.complete,
        "an outstanding obligation must mark the projection incomplete"
    );
    assert_eq!(installs.outstanding.len(), 1, "exactly one obligation");
    let obligation = &installs.outstanding[0];
    assert_eq!(
        (obligation.edge_a.as_str(), obligation.edge_b.as_str()),
        ("a1", "b2"),
        "the obligation names the normalized edge"
    );
    assert_eq!(
        obligation.host.0, *host_id,
        "the obligation names the owning host"
    );
    // The scripted host observed exactly one install carrying a1's identity
    // material for b2.
    assert_eq!(scripted.install_peer_trust_count(), 1);
    let payloads = scripted.received_install_peer_trust_payloads();
    assert_eq!(payloads[0].agent_identity, "b2");
    let a1_session = controlling.member_session_id(&identity("a1")).await;
    let a1_runtime = controlling.member_comms_runtime(&a1_session).await;
    let a1_peer = a1_runtime.peer_id().expect("a1 peer id");
    assert_eq!(
        payloads[0].peer.peer_id,
        a1_peer.to_string(),
        "the install descriptor carries a1's canonical peer id"
    );

    // Fail-closed at the receiver: the untrusted direction does not deliver.
    // (The positive half of this differential lands in T-W3 after retry.)
    assert_send_not_admitted(
        &a1_runtime,
        probe.self_descriptor().peer_id,
        "t-w2 must not be admitted",
    )
    .await;
    assert!(
        probe.drain_message_bodies().await.is_empty(),
        "the receiver must not admit the untrusted sender's envelope"
    );

    scripted.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn retry_drains_obligations_idempotently() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scenario = scripted_partial_install_scenario("xhw-t3").await;
    let ScriptedWiringScenario {
        controlling,
        scripted,
        probe,
        ..
    } = &scenario;

    // The scripted rejection is consumed; the default accept path also
    // applies the descriptor to the probe-held endpoint (ADJ-P4-10), so the
    // retry produces a REAL delivery differential.
    controlling
        .handle
        .drive_route_installs()
        .await
        .expect("drive retries the outstanding install");
    assert!(
        route_installs_at_rest(controlling).await,
        "the drive drains the obligation set"
    );
    assert_eq!(
        scripted.install_peer_trust_count(),
        2,
        "the retry re-sends exactly one install"
    );
    let payloads = scripted.received_install_peer_trust_payloads();
    assert_eq!(
        payloads[0].peer.peer_id, payloads[1].peer.peer_id,
        "idempotency is keyed on the peer identity fact, not a fresh tuple"
    );
    assert_eq!(payloads[0].agent_identity, payloads[1].agent_identity);

    // Second drive: nothing outstanding ⇒ nothing sent — the drain is
    // idempotent.
    controlling
        .handle
        .drive_route_installs()
        .await
        .expect("an idle drive is an idempotent no-op");
    assert_eq!(
        scripted.install_peer_trust_count(),
        2,
        "an idle drive must not re-send installs"
    );
    assert!(route_installs_at_rest(controlling).await);

    // The positive half of T-W2's differential: the same direction now
    // delivers, receiver-acked and observed at the probe.
    let a1_session = controlling.member_session_id(&identity("a1")).await;
    let a1_runtime = controlling.member_comms_runtime(&a1_session).await;
    let receipt = send_peer_text(
        &a1_runtime,
        probe.self_descriptor().peer_id,
        "t-w3-differential",
    )
    .await
    .expect("post-retry send is admitted");
    assert!(
        peer_message_receipt_proves_admission(&receipt),
        "post-retry delivery must be receiver-acked, got {receipt:?}"
    );
    probe
        .wait_for_message_body("t-w3-differential", WAIT)
        .await
        .expect("the differential body lands at the probe");

    scripted.shutdown();
}

// ==========================================================================
// T-W4 — unwire removes trust both ends; subsequent delivery rejected
// ==========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn unwire_removes_trust_and_subsequent_delivery_rejected() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture =
        spawn_host_daemon_fixture(HostFixtureOptions::named("xhw-t4-host-b").with_member_build())
            .await
            .expect("spawn member-build host fixture");
    let controlling = create_controlling_mob("xhw-t4").await;
    let report = controlling.bind_fixture(&fixture).await;
    let mob_id = controlling.mob_id.to_string();

    spawn_local_worker(&controlling, "a1").await;
    controlling
        .spawn_placed("worker", "b2", &report.host_id)
        .await
        .expect("b2 materializes on host B");
    controlling
        .handle
        .wire(identity("a1"), identity("b2"))
        .await
        .expect("cross-host wire converges");
    assert!(
        route_installs_at_rest(&controlling).await,
        "no outstanding obligations after a converged wire"
    );

    let b2_row = fixture
        .host_binding_record(&mob_id)
        .await
        .materialized
        .get("b2")
        .cloned()
        .expect("b2 materialized row on host B");
    let a1_session = controlling.member_session_id(&identity("a1")).await;
    let a1_runtime = controlling.member_comms_runtime(&a1_session).await;
    let a1_peer = a1_runtime.peer_id().expect("a1 peer id");
    let b2_runtime = fixture.member_comms_runtime(&b2_row.session_id).await;
    let b2_peer = b2_runtime.peer_id().expect("b2 peer id");

    // Positive control: the edge is usable in both directions before unwire.
    let receipt = controlling
        .handle
        .send_peer_message(
            identity("a1"),
            identity("b2"),
            "t-w4 positive control",
            HandlingMode::Queue,
        )
        .await
        .expect("a1 -> b2 delivers before the unwire");
    assert!(
        matches!(
            receipt.delivery,
            meerkat_core::comms::PeerDeliveryOutcome::Acked
        ),
        "a1 -> b2 positive control must be receiver-acked, got {receipt:?}"
    );
    let receipt = send_peer_text(&b2_runtime, a1_peer, "t-w4 positive control back")
        .await
        .expect("b2 -> a1 delivers before the unwire");
    assert!(peer_message_receipt_proves_admission(&receipt));

    controlling
        .handle
        .unwire(identity("a1"), identity("b2"))
        .await
        .expect("unwire the cross-host edge");

    // Graph fact: the edge is gone.
    let a1_entry = controlling
        .handle
        .get_member(&identity("a1"))
        .await
        .expect("get a1")
        .expect("a1 present");
    assert!(
        !a1_entry.wired_to.contains(&identity("b2")),
        "the unwired edge must leave the machine graph projection"
    );

    // Remove was synchronously ACKed before the durable unwire and never
    // entered the pending Install ledger — the machine is at rest.
    wait_until("route-install obligations to drain to rest", || {
        route_installs_at_rest(&controlling)
    })
    .await;

    // RemovePeerTrust realized both ends.
    wait_until("b2's machine trust row for a1 to be removed", || async {
        !fixture
            .member_trusts_peer(&b2_row.session_id, &a1_peer.to_string())
            .await
    })
    .await;
    assert!(
        !controlling
            .local_member_trusts_peer(&a1_session, &b2_peer.to_string())
            .await,
        "a1 no longer trusts b2 after the unwire"
    );

    // Post-unwire delivery rejected, bounded, both directions: the sender's
    // own router refuses the untrusted recipient (trust-before-send).
    let refused = tokio::time::timeout(
        SEND_ATTEMPT_BOUND,
        send_peer_text(&a1_runtime, b2_peer, "t-w4 refused"),
    )
    .await
    .expect("post-unwire refusal must be bounded");
    assert!(
        refused.is_err(),
        "a1's router must refuse the untrusted recipient, got {refused:?}"
    );
    let refused = tokio::time::timeout(
        SEND_ATTEMPT_BOUND,
        send_peer_text(&b2_runtime, a1_peer, "t-w4 refused back"),
    )
    .await
    .expect("post-unwire refusal must be bounded");
    assert!(
        refused.is_err(),
        "b2's router must refuse the untrusted recipient, got {refused:?}"
    );

    // Idempotent second unwire: Ok, and NO second durable unwire commit —
    // the runtime-observable twin of the machine's no-epoch-bump
    // `UnwireMembersAlreadyAbsent` arm (`member_session_bindings.rs` pins
    // stay the epoch authority).
    controlling
        .handle
        .unwire(identity("a1"), identity("b2"))
        .await
        .expect("second unwire is an idempotent no-op");
    let unwire_commits = controlling
        .storage_events
        .replay_all()
        .await
        .expect("replay durable mob events")
        .iter()
        .filter(|event| matches!(&event.kind, MobEventKind::MembersUnwired { .. }))
        .count();
    assert_eq!(
        unwire_commits, 1,
        "the idempotent unwire must not commit a second durable unwire"
    );

    fixture.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn remove_rejection_keeps_edge_wired_and_retry_commits_unwire() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scenario = scripted_converged_wiring_scenario("xhw-remove-reject").await;
    scenario.scripted.reject_next_remove_peer_trust(
        BridgeRejectionCause::Unavailable,
        "scripted pre-unwire remove rejection",
    );

    let error = scenario
        .controlling
        .handle
        .unwire(identity("a1"), identity("b2"))
        .await
        .expect_err("remote Remove rejection must abort before durable unwire");
    assert!(
        error.to_string().contains("Unavailable")
            || error
                .to_string()
                .contains("scripted pre-unwire remove rejection"),
        "typed bridge rejection surfaces: {error}"
    );
    let a1 = scenario
        .controlling
        .handle
        .get_member(&identity("a1"))
        .await
        .expect("query a1")
        .expect("a1 survives");
    assert!(
        a1.wired_to.contains(&identity("b2")),
        "a rejected pre-commit Remove must leave the durable graph wired"
    );
    assert!(
        scenario
            .controlling
            .storage_events
            .replay_all()
            .await
            .expect("events after rejection")
            .iter()
            .all(|event| !matches!(event.kind, MobEventKind::MembersUnwired { .. })),
        "no durable unwire may publish before every remote Remove ACK"
    );

    scenario
        .controlling
        .handle
        .unwire(identity("a1"), identity("b2"))
        .await
        .expect("retry consumes the scripted rejection and commits");
    let a1 = scenario
        .controlling
        .handle
        .get_member(&identity("a1"))
        .await
        .expect("query a1 after retry")
        .expect("a1 survives");
    assert!(!a1.wired_to.contains(&identity("b2")));
    assert_eq!(
        scenario.scripted.remove_peer_trust_count(),
        2,
        "one rejected preflight plus one successful retry"
    );
    scenario.scripted.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn same_host_second_remove_rejection_reinstalls_first_lane_before_return() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("xhw-second-remove-host").await;
    let b2 = Arc::new(spawn_peer_comms_endpoint("xhw-second-remove-b2", true, None).await);
    let c3 = Arc::new(spawn_peer_comms_endpoint("xhw-second-remove-c3", true, None).await);
    scripted.script_member_identity("b2", member_identity_of(&b2));
    scripted.script_member_identity("c3", member_identity_of(&c3));
    scripted.bind_member_endpoint("b2", Arc::clone(&b2));
    scripted.bind_member_endpoint("c3", Arc::clone(&c3));
    let controlling = create_controlling_mob("xhw-second-remove").await;
    let report = controlling.bind_scripted(&scripted).await;
    controlling
        .spawn_placed("worker", "b2", &report.host_id)
        .await
        .expect("b2 placed");
    controlling
        .spawn_placed("worker", "c3", &report.host_id)
        .await
        .expect("c3 placed");
    controlling
        .handle
        .wire(identity("b2"), identity("c3"))
        .await
        .expect("same-host edge converges");
    let installs_before = scripted.install_peer_trust_count();

    // Canonical edge order sends Remove to b2 first, then c3. Rejecting c3
    // proves the already-ACKed b2 removal is compensated before Err returns.
    scripted.reject_remove_peer_trust_for(
        "c3",
        BridgeRejectionCause::Unavailable,
        "reject the second same-host remove lane",
    );
    controlling
        .handle
        .unwire(identity("b2"), identity("c3"))
        .await
        .expect_err("second Remove rejection aborts the unwire transaction");
    let b2_member = controlling
        .handle
        .get_member(&identity("b2"))
        .await
        .expect("query b2")
        .expect("b2 survives");
    assert!(
        b2_member.wired_to.contains(&identity("c3")),
        "graph remains wired after the failed pre-commit transaction"
    );
    let remove_targets = scripted
        .received_remove_peer_trust_payloads()
        .into_iter()
        .map(|payload| payload.agent_identity)
        .collect::<Vec<_>>();
    assert_eq!(remove_targets, vec!["b2", "c3"]);
    assert_eq!(
        scripted.install_peer_trust_count(),
        installs_before + 2,
        "compensation reinstalls both host lanes, including the first removed lane"
    );

    let b2_runtime: Arc<dyn meerkat_core::agent::CommsRuntime> = b2.runtime.clone();
    let c3_runtime: Arc<dyn meerkat_core::agent::CommsRuntime> = c3.runtime.clone();
    let forward = send_peer_text(
        &b2_runtime,
        c3.self_descriptor().peer_id,
        "first removed lane was restored",
    )
    .await
    .expect("b2 still trusts c3 after compensation");
    assert!(peer_message_receipt_proves_admission(&forward));
    let reverse = send_peer_text(
        &c3_runtime,
        b2.self_descriptor().peer_id,
        "second lane stayed/restored",
    )
    .await
    .expect("c3 still trusts b2 after compensation");
    assert!(peer_message_receipt_proves_admission(&reverse));

    controlling
        .handle
        .unwire(identity("b2"), identity("c3"))
        .await
        .expect("retry commits after the scripted rejection is consumed");
    scripted.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
#[cfg(feature = "test-support")]
async fn members_unwired_no_write_transient_latest_cursor_failure_compensates() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scenario = scripted_converged_wiring_scenario("xhw-unwire-no-write-transient").await;
    let installs_before = scenario.scripted.install_peer_trust_count();
    scenario
        .controlling
        .storage_events_in_memory
        .fail_reconciliation_latest_cursor_reads_after_next_members_unwired_error(1);
    scenario
        .controlling
        .storage_events_in_memory
        .fail_next_members_unwired_before_append();

    let error = scenario
        .controlling
        .handle
        .unwire(identity("a1"), identity("b2"))
        .await
        .expect_err("proved absence returns the original append failure after compensation");
    assert!(error.to_string().contains("failure before append"));
    let a1 = scenario
        .controlling
        .handle
        .get_member(&identity("a1"))
        .await
        .expect("query a1")
        .expect("a1 survives");
    assert!(a1.wired_to.contains(&identity("b2")));
    assert_eq!(
        scenario.scripted.install_peer_trust_count(),
        installs_before + 1,
        "one transient ceiling-read failure must retry, prove no write, and compensate"
    );
    assert!(route_installs_at_rest(&scenario.controlling).await);
    scenario.scripted.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
#[cfg(feature = "test-support")]
async fn members_unwired_lost_ack_transient_poll_failure_keeps_committed_unwire() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scenario = scripted_converged_wiring_scenario("xhw-unwire-lost-ack-transient").await;
    let installs_before = scenario.scripted.install_peer_trust_count();
    scenario
        .controlling
        .storage_events_in_memory
        .fail_reconciliation_poll_reads_after_next_members_unwired_error(1);
    scenario
        .controlling
        .storage_events_in_memory
        .fail_next_members_unwired_after_append();

    scenario
        .controlling
        .handle
        .unwire(identity("a1"), identity("b2"))
        .await
        .expect("exact post-floor MembersUnwired occurrence reconciles lost ACK");
    let a1 = scenario
        .controlling
        .handle
        .get_member(&identity("a1"))
        .await
        .expect("query a1")
        .expect("a1 survives");
    assert!(!a1.wired_to.contains(&identity("b2")));
    assert_eq!(
        scenario.scripted.install_peer_trust_count(),
        installs_before,
        "wrote-then-error must not compensate a durably committed unwire with Install"
    );
    assert_eq!(scenario.scripted.remove_peer_trust_count(), 1);
    assert_eq!(
        scenario
            .controlling
            .storage_events
            .replay_all()
            .await
            .expect("replay committed unwire")
            .iter()
            .filter(|event| matches!(event.kind, MobEventKind::MembersUnwired { .. }))
            .count(),
        1,
        "lost acknowledgement still stores exactly one structural carrier"
    );
    scenario.scripted.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
#[cfg(feature = "test-support")]
async fn members_unwired_no_write_restart_repairs_routes_on_authenticated_host_status() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scenario = scripted_converged_wiring_scenario("xhw-unwire-no-write-outage").await;
    let ScriptedWiringScenario {
        controlling,
        scripted,
        probe,
        host_id: _,
    } = scenario;
    let pre_restart_supervisor = controlling
        .handle
        .routable_supervisor_peer()
        .await
        .expect("read the live controller callback before inducing fail-stop");
    assert_eq!(
        pre_restart_supervisor.address.transport(),
        meerkat_core::comms::PeerTransport::Tcp,
        "the host must retain a stale TCP callback for this recovery test"
    );
    let installs_before = scripted.install_peer_trust_count();
    let removes_before = scripted.remove_peer_trust_count();
    controlling
        .storage_events_in_memory
        .fail_reconciliation_latest_cursor_reads_after_next_members_unwired_error(2);
    controlling
        .storage_events_in_memory
        .fail_next_members_unwired_before_append();

    let error = controlling
        .handle
        .unwire(identity("a1"), identity("b2"))
        .await
        .expect_err("persistent reconciliation outage must fail-stop");
    assert!(error.to_string().contains("cold replay is required"));
    assert_eq!(
        scripted.install_peer_trust_count(),
        installs_before,
        "an uncertain append must never compensate before cold replay"
    );
    assert_eq!(
        scripted.remove_peer_trust_count(),
        removes_before + 1,
        "the pre-commit Remove reached b2 before the injected durable no-write outcome"
    );
    let follow_up = controlling
        .handle
        .wire(identity("a1"), identity("b2"))
        .await
        .expect_err("the fail-stop boundary must reject follow-up work");
    assert_actor_fail_stopped(&follow_up);
    assert_eq!(scripted.install_peer_trust_count(), installs_before);
    assert!(
        controlling
            .storage_events
            .replay_all()
            .await
            .expect("replay no-write outcome")
            .iter()
            .all(|event| !matches!(event.kind, MobEventKind::MembersUnwired { .. })),
        "the injected pre-write failure must leave no durable unwire"
    );

    let status_count_before_restart = scripted.host_status_count();
    let controlling = controlling
        .restart_after_actor_fail_stop_with_distinct_callback(
            pre_restart_supervisor.address.clone(),
        )
        .await;
    let post_restart_supervisor = controlling
        .handle
        .routable_supervisor_peer()
        .await
        .expect("read the replacement controller callback after cold restart");
    assert_eq!(
        post_restart_supervisor.peer_id, pre_restart_supervisor.peer_id,
        "cold restart must retain the durable supervisor identity"
    );
    assert_eq!(
        post_restart_supervisor.pubkey, pre_restart_supervisor.pubkey,
        "cold restart must retain the durable supervisor signing key"
    );
    assert_ne!(
        post_restart_supervisor.address, pre_restart_supervisor.address,
        "the replacement callback must be provably fresh so stale host trust cannot answer HostStatus"
    );
    let a1 = controlling
        .handle
        .get_member(&identity("a1"))
        .await
        .expect("query recovered a1")
        .expect("a1 survives cold replay");
    assert!(
        a1.wired_to.contains(&identity("b2")),
        "cold replay of the no-write outcome restores the durable wired graph"
    );
    // a1 holds no work, but it is wired to b2 on another host, which reaches
    // it only through its live comms runtime (the acceptor's reverse lane):
    // the start's boot verdict wakes it, with no touch.
    wait_until(
        "the start to wake a1, wired to a member on another host",
        || async {
            controlling
                .handle
                .member_materialization_for_test(&identity("a1"))
                == Some(meerkat_mob::machines::mob_machine::MemberMaterializationPhase::Live)
        },
    )
    .await;
    // Controller-only restart: the host and its materialized b2 runtime stay
    // live throughout. Recovery re-derives the pending Install before the
    // replacement actor starts; the next authenticated periodic HostStatus
    // must drain it without an operator `drive_route_installs` call.
    wait_until(
        "authenticated HostStatus to drain the cold-recovered route install",
        || async {
            scripted.host_status_count() > status_count_before_restart
                && scripted.install_peer_trust_count() == installs_before + 1
                && route_installs_at_rest(&controlling).await
        },
    )
    .await;
    assert_eq!(scripted.install_peer_trust_count(), installs_before + 1);
    assert!(route_installs_at_rest(&controlling).await);
    let a1_session = controlling.member_session_id(&identity("a1")).await;
    let a1_runtime = controlling.member_comms_runtime(&a1_session).await;
    let a1_peer = a1_runtime.peer_id().expect("recovered a1 peer id");
    assert_eq!(
        scripted
            .received_install_peer_trust_payloads()
            .last()
            .expect("periodic recovery install payload")
            .peer
            .peer_id,
        a1_peer.to_string(),
        "the recovered obligation installs the replacement controller's exact local a1 route"
    );
    let b2_runtime: Arc<dyn meerkat_core::agent::CommsRuntime> = probe.runtime.clone();
    let receipt = send_peer_text(
        &b2_runtime,
        a1_peer,
        "host b2 reaches controller-local a1 after cold recovery",
    )
    .await
    .expect("periodic HostStatus repairs the reverse b2 -> local a1 route");
    assert!(peer_message_receipt_proves_admission(&receipt));
    scripted.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
#[cfg(feature = "test-support")]
async fn fail_stop_joins_inflight_placed_delivery_before_publishing_actor_closure() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scenario = scripted_converged_wiring_scenario("xhw-fail-stop-delivery-barrier").await;
    let ScriptedWiringScenario {
        controlling,
        scripted,
        probe,
        host_id: _,
    } = scenario;
    let responder = spawn_scripted_member_turn_responder(Arc::clone(&probe));
    // The first request reaches the remote endpoint but is held before member
    // admission and before any reply. Without actor task ownership, the
    // provisioner's timeout path would remain alive after fail-stop and issue
    // its exact resend.
    responder.silence_next_deliveries_before_admission(2);
    let placed = controlling
        .handle
        .member(&identity("b2"))
        .await
        .expect("placed member handle");
    let delivery = tokio::spawn(async move {
        placed
            .send("held across fail-stop", HandlingMode::Queue)
            .await
    });
    wait_until("first placed delivery held before admission", || async {
        responder.received_deliveries().len() == 1
    })
    .await;
    assert_eq!(responder.admitted_delivery_count(), 0);

    controlling
        .storage_events_in_memory
        .fail_reconciliation_latest_cursor_reads_after_next_members_unwired_error(2);
    controlling
        .storage_events_in_memory
        .fail_next_members_unwired_before_append();
    let error = controlling
        .handle
        .unwire(identity("a1"), identity("b2"))
        .await
        .expect_err("persistent reconciliation outage must fail-stop");
    assert!(error.to_string().contains("cold replay is required"));

    // Command-channel closure is the externally observable join barrier. The
    // follow-up cannot return until actor I/O, pumps, and listeners are gone.
    let follow_up = controlling
        .handle
        .wire(identity("a1"), identity("b2"))
        .await
        .expect_err("the fail-stop boundary must reject follow-up work");
    assert_actor_fail_stopped(&follow_up);
    let delivery_error = tokio::time::timeout(Duration::from_secs(1), delivery)
        .await
        .expect("placed delivery task must be canceled before actor closure")
        .expect("delivery caller task joins")
        .expect_err("aborted actor-owned delivery cannot report success");
    assert_actor_fail_stopped(&delivery_error);
    tokio::task::yield_now().await;
    assert_eq!(
        responder.received_deliveries().len(),
        1,
        "joined delivery ownership forbids a post-latch resend"
    );
    assert_eq!(
        responder.admitted_delivery_count(),
        0,
        "no remote input may become durable after fail-stop"
    );

    // A cold replacement may bind immediately once closure is visible; it
    // must not race any old listener/task ownership.
    let controlling = controlling.restart_after_actor_fail_stop().await;
    assert!(
        controlling
            .handle
            .get_member(&identity("b2"))
            .await
            .expect("query cold-recovered b2")
            .is_some()
    );
    responder.shutdown();
    scripted.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
#[cfg(feature = "test-support")]
async fn members_unwired_written_persistent_poll_outage_fail_stops_then_cold_commits() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scenario = scripted_converged_wiring_scenario("xhw-unwire-written-outage").await;
    let ScriptedWiringScenario {
        controlling,
        scripted,
        probe,
        host_id: _,
    } = scenario;
    let installs_before = scripted.install_peer_trust_count();
    controlling
        .storage_events_in_memory
        .fail_reconciliation_poll_reads_after_next_members_unwired_error(2);
    controlling
        .storage_events_in_memory
        .fail_next_members_unwired_after_append();

    let error = controlling
        .handle
        .unwire(identity("a1"), identity("b2"))
        .await
        .expect_err("persistent post-write reconciliation outage must fail-stop");
    assert!(error.to_string().contains("cold replay is required"));
    assert_eq!(
        scripted.install_peer_trust_count(),
        installs_before,
        "an uncertain wrote-then-error outcome must not compensate"
    );
    let follow_up = controlling
        .handle
        .wire(identity("a1"), identity("b2"))
        .await
        .expect_err("the fail-stop boundary must reject follow-up work");
    assert_actor_fail_stopped(&follow_up);
    assert_eq!(scripted.install_peer_trust_count(), installs_before);
    assert_eq!(
        controlling
            .storage_events
            .replay_all()
            .await
            .expect("replay wrote-then-error outcome")
            .iter()
            .filter(|event| matches!(event.kind, MobEventKind::MembersUnwired { .. }))
            .count(),
        1,
        "the lost acknowledgement still left one durable unwire carrier"
    );

    let controlling = controlling.restart_after_actor_fail_stop().await;
    let a1 = controlling
        .handle
        .get_member(&identity("a1"))
        .await
        .expect("query recovered a1")
        .expect("a1 survives cold replay");
    assert!(
        !a1.wired_to.contains(&identity("b2")),
        "cold replay of the written outcome keeps the edge unwired"
    );
    controlling
        .handle
        .drive_route_installs()
        .await
        .expect("unwired recovery has no Install work");
    assert_eq!(
        scripted.install_peer_trust_count(),
        installs_before,
        "cold replay of committed unwire must not compensate"
    );
    assert!(route_installs_at_rest(&controlling).await);
    let a1_session = controlling.member_session_id(&identity("a1")).await;
    // The member holds no work, so the start leaves it dormant: its wake
    // builds the comms runtime the row sends from.
    controlling
        .handle
        .ensure_member_live(&identity("a1"))
        .await
        .expect("wake a1");
    let a1_runtime = controlling.member_comms_runtime(&a1_session).await;
    assert_send_not_admitted(
        &a1_runtime,
        probe.self_descriptor().peer_id,
        "committed unwire remains disconnected after cold replay",
    )
    .await;
    scripted.shutdown();
}

/// #1269: a freshly placed member publishes its host-acknowledged transport
/// key next to its peer id (what a cross-mob host's `member_peer_info`
/// needs), a wired local member trusts it at its real remote address, and
/// retiring it removes that trust through the real endpoint, never an
/// `inproc://` descriptor synthesized from the roster.
#[tokio::test(flavor = "multi_thread")]
async fn placed_member_publishes_its_transport_key_and_retires_at_its_real_address() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture =
        spawn_host_daemon_fixture(HostFixtureOptions::named("xhw-1269-host").with_member_build())
            .await
            .expect("spawn member-build host fixture");
    let controlling = create_controlling_mob("xhw-1269").await;
    let report = controlling.bind_fixture(&fixture).await;
    let mob_id = controlling.mob_id.to_string();

    spawn_local_worker(&controlling, "a1").await;
    controlling
        .spawn_placed("worker", "b2", &report.host_id)
        .await
        .expect("b2 materializes on host B");
    controlling
        .handle
        .wire(identity("a1"), identity("b2"))
        .await
        .expect("cross-host wire converges");

    let b2_row = fixture
        .host_binding_record(&mob_id)
        .await
        .materialized
        .get("b2")
        .cloned()
        .expect("b2 materialized row on host B");
    let b2_runtime = fixture.member_comms_runtime(&b2_row.session_id).await;
    let b2_peer = b2_runtime.peer_id().expect("b2 peer id");
    let b2_key = b2_runtime.public_key().expect("b2 transport key");

    // Meta-style member_peer_info: peer id plus a decodable key that
    // derives that same peer id.
    let entry = controlling
        .handle
        .get_member(&identity("b2"))
        .await
        .expect("get b2")
        .expect("b2 present");
    assert_eq!(entry.peer_id(), Some(b2_peer));
    assert_eq!(
        entry.transport_public_key(),
        Some(b2_key.as_str()),
        "a placed member publishes its host-acknowledged transport key at spawn"
    );
    let decoded = meerkat_comms::PubKey::from_pubkey_string(
        entry.transport_public_key().expect("published key"),
    )
    .expect("published key decodes");
    assert_eq!(decoded.to_peer_id(), b2_peer);

    // The public durable-endpoint read carries the member's real remote
    // address and key: what a cross-process host dials for a placed member.
    let endpoint = controlling
        .handle
        .member_peer_endpoint(&identity("b2"))
        .await
        .expect("query b2 endpoint")
        .expect("a placed member has a durable endpoint");
    assert_eq!(endpoint.owner, meerkat_mob::MobMemberEndpointOwner::Host);
    let endpoint = endpoint.descriptor;
    assert_eq!(endpoint.peer_id, b2_peer);
    assert_eq!(endpoint.pubkey, *decoded.as_bytes());
    assert_ne!(
        endpoint.address.transport(),
        meerkat_core::comms::PeerTransport::Inproc,
        "a placed member's durable endpoint is its real remote address"
    );

    let a1_session = controlling.member_session_id(&identity("a1")).await;
    let a1_runtime = controlling.member_comms_runtime(&a1_session).await;
    let b2_in_a1 = a1_runtime
        .peers()
        .await
        .into_iter()
        .find(|peer| peer.peer_id == b2_peer)
        .expect("a1 trusts b2 after the wire");
    assert_ne!(
        b2_in_a1.address.transport(),
        meerkat_core::comms::PeerTransport::Inproc,
        "a placed member is trusted at its real remote address"
    );

    controlling
        .handle
        .retire(identity("b2"))
        .await
        .expect("retire the placed member");
    assert!(
        controlling
            .handle
            .get_member(&identity("b2"))
            .await
            .expect("query b2")
            .is_none(),
        "the retired placed member leaves the roster"
    );
    assert!(
        controlling
            .handle
            .member_peer_endpoint(&identity("b2"))
            .await
            .expect("query retired b2 endpoint")
            .is_none(),
        "a retired placed member publishes no endpoint"
    );
    wait_until(
        "a1's trust row for the retired placed member to go",
        || async {
            !controlling
                .local_member_trusts_peer(&a1_session, &b2_peer.to_string())
                .await
        },
    )
    .await;

    fixture.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn placed_retirement_removes_only_surviving_placed_target_trust() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("xhw-retire-survivor-host").await;
    let b2 = Arc::new(spawn_peer_comms_endpoint("xhw-retire-b2", true, None).await);
    let c3 = Arc::new(spawn_peer_comms_endpoint("xhw-retire-c3", true, None).await);
    scripted.script_member_identity("b2", member_identity_of(&b2));
    scripted.script_member_identity("c3", member_identity_of(&c3));
    scripted.bind_member_endpoint("b2", Arc::clone(&b2));
    scripted.bind_member_endpoint("c3", Arc::clone(&c3));

    let controlling = create_controlling_mob("xhw-retire-survivor").await;
    let report = controlling.bind_scripted(&scripted).await;
    controlling
        .spawn_placed("worker", "b2", &report.host_id)
        .await
        .expect("b2 placed");
    controlling
        .spawn_placed("worker", "c3", &report.host_id)
        .await
        .expect("c3 placed");
    controlling
        .handle
        .wire(identity("b2"), identity("c3"))
        .await
        .expect("same-host placed edge converges");

    // If retirement incorrectly targets b2's unavailable runtime, this
    // one-shot rejection fires and deadlocks before ReleaseMember. Survivor
    // c3 must be the only Remove target.
    scripted.reject_remove_peer_trust_for(
        "b2",
        BridgeRejectionCause::Unavailable,
        "retiring runtime intentionally unavailable",
    );
    let b2_responder = spawn_scripted_member_turn_responder(Arc::clone(&b2));
    controlling
        .handle
        .retire(identity("b2"))
        .await
        .expect("survivor cleanup succeeds and exact host release retires b2");
    let removals = scripted.received_remove_peer_trust_payloads();
    assert_eq!(removals.len(), 1, "one surviving placed lane gates retire");
    assert_eq!(removals[0].agent_identity, "c3");
    assert!(
        removals
            .iter()
            .all(|payload| payload.agent_identity != "b2"),
        "the retiring placed target's trust store dies with ReleaseMember"
    );
    assert_eq!(scripted.release_count(), 1, "release remains reachable");
    assert!(
        controlling
            .handle
            .get_member(&identity("c3"))
            .await
            .expect("query survivor")
            .is_some(),
        "survivor remains in the roster"
    );
    let b2_runtime: Arc<dyn meerkat_core::agent::CommsRuntime> = b2.runtime.clone();
    assert_send_not_admitted(
        &b2_runtime,
        c3.self_descriptor().peer_id,
        "retired b2 must no longer be admitted by c3",
    )
    .await;
    b2_responder.shutdown();
    scripted.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn placed_retirement_unwire_failure_retains_non_routable_retry_anchor() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("xhw-retire-unwire-failure-host").await;
    let b2 = Arc::new(spawn_peer_comms_endpoint("xhw-retire-unwire-failure-b2", true, None).await);
    let c3 = Arc::new(spawn_peer_comms_endpoint("xhw-retire-unwire-failure-c3", true, None).await);
    scripted.script_member_identity("b2", member_identity_of(&b2));
    scripted.script_member_identity("c3", member_identity_of(&c3));
    scripted.bind_member_endpoint("b2", Arc::clone(&b2));
    scripted.bind_member_endpoint("c3", Arc::clone(&c3));

    let controlling = create_controlling_mob("xhw-retire-unwire-failure").await;
    let report = controlling.bind_scripted(&scripted).await;
    controlling
        .spawn_placed("worker", "b2", &report.host_id)
        .await
        .expect("b2 placed");
    controlling
        .spawn_placed("worker", "c3", &report.host_id)
        .await
        .expect("c3 placed");
    controlling
        .handle
        .wire(identity("b2"), identity("c3"))
        .await
        .expect("same-host placed edge converges");

    // Retirement must first publish the machine-owned Retiring marker. The
    // surviving c3 lane then fails its one-shot synchronous Remove, leaving a
    // retry anchor rather than a durable-start/live-running split.
    scripted.reject_remove_peer_trust_for(
        "c3",
        BridgeRejectionCause::Unavailable,
        "injected survivor remove failure",
    );
    let b2_responder = spawn_scripted_member_turn_responder(Arc::clone(&b2));
    let unwire_error = controlling
        .handle
        .retire(identity("b2"))
        .await
        .expect_err("placed edge cleanup failure must surface");
    assert!(
        unwire_error
            .to_string()
            .contains("injected survivor remove failure"),
        "fixture must fail in the post-admission survivor unwire path, got: {unwire_error}"
    );
    assert_eq!(
        controlling
            .storage_events
            .replay_all()
            .await
            .expect("replay failed retirement")
            .iter()
            .filter(|event| matches!(
                &event.kind,
                MobEventKind::MemberRetirementStarted { agent_identity, .. }
                    if agent_identity == &identity("b2")
            ))
            .count(),
        1,
        "fallible unwire must run behind the one durable retirement-start anchor"
    );
    assert_eq!(
        scripted.release_count(),
        0,
        "host release must remain behind surviving-edge cleanup"
    );

    let retained = controlling
        .handle
        .list_members_including_retiring()
        .await
        .into_iter()
        .find(|member| member.agent_identity == identity("b2"))
        .expect("failed retirement retains the exact member anchor");
    assert_eq!(
        retained.status,
        meerkat_mob::MobMemberStatus::Retiring,
        "fallible topology cleanup must observe committed Retiring authority"
    );
    assert!(
        controlling
            .handle
            .list_members()
            .await
            .iter()
            .all(|member| member.agent_identity != identity("b2")),
        "the retained retry anchor must not remain active/routable"
    );
    let retiring_member = controlling
        .handle
        .member(&identity("b2"))
        .await
        .expect("retiring member remains inspectable for status and retry");
    let work_error = retiring_member
        .send("must not route through retiring b2", HandlingMode::Queue)
        .await
        .expect_err("MobMachine must reject new work for a Retiring member");
    assert!(
        matches!(work_error, MobError::MemberNotFound(missing) if missing == identity("b2")),
        "work admission must reject the non-active retirement anchor"
    );

    controlling
        .handle
        .redrive_retirement(identity("b2"))
        .await
        .expect("one-shot unwire failure retries from the Retiring anchor");
    assert_eq!(
        scripted.release_count(),
        1,
        "retry reaches exact host release"
    );
    assert!(
        controlling
            .handle
            .get_member(&identity("b2"))
            .await
            .expect("query retired member")
            .is_none(),
        "retry completes terminal removal"
    );
    b2_responder.shutdown();
    scripted.shutdown();
}

// ==========================================================================
// Placed-member external edges: a placed member wired to an external peer
// (another process's comms endpoint), realized on its host.
// ==========================================================================

/// A placed member's durable endpoint, as a cross-process host dials it.
async fn placed_member_descriptor(
    controlling: &ControllingMob,
    member: &str,
) -> meerkat_core::comms::TrustedPeerDescriptor {
    controlling
        .handle
        .member_peer_endpoint(&identity(member))
        .await
        .expect("query placed endpoint")
        .expect("placed member publishes its durable endpoint")
        .descriptor
}

async fn external_route_installs_at_rest(controlling: &ControllingMob) -> bool {
    let installs = controlling
        .handle
        .route_installs()
        .await
        .expect("route installs projection");
    installs.complete && installs.outstanding_external.is_empty()
}

struct PlacedExternalScenario {
    controlling: ControllingMob,
    fixture: support::HostDaemonFixture,
    host_id: String,
    external: Arc<PeerCommsEndpoint>,
    external_runtime: Arc<dyn meerkat_core::agent::CommsRuntime>,
    b2_session: String,
}

async fn placed_external_scenario(label: &str) -> PlacedExternalScenario {
    let fixture = spawn_host_daemon_fixture(
        HostFixtureOptions::named(&format!("{label}-host")).with_member_build(),
    )
    .await
    .expect("spawn member-build host fixture");
    let controlling = create_controlling_mob(label).await;
    let report = controlling.bind_fixture(&fixture).await;
    controlling
        .spawn_placed("worker", "b2", &report.host_id)
        .await
        .expect("b2 materializes on the host");
    let external = Arc::new(spawn_peer_comms_endpoint(&format!("{label}-ext"), true, None).await);
    controlling
        .handle
        .wire(
            identity("b2"),
            meerkat_mob::PeerTarget::External(external.self_descriptor()),
        )
        .await
        .expect("a placed member wires an external peer through its host");
    assert!(
        external_route_installs_at_rest(&controlling).await,
        "the external route install is realized on the host"
    );
    // The external process trusts the placed member at its durable endpoint.
    external
        .trust(placed_member_descriptor(&controlling, "b2").await)
        .await;
    let b2_session = fixture
        .host_binding_record(controlling.mob_id.as_ref())
        .await
        .materialized
        .get("b2")
        .cloned()
        .expect("b2 materialized row")
        .session_id;
    let external_runtime: Arc<dyn meerkat_core::agent::CommsRuntime> = external.runtime.clone();
    PlacedExternalScenario {
        controlling,
        fixture,
        host_id: report.host_id,
        external,
        external_runtime,
        b2_session,
    }
}

async fn assert_placed_external_delivers_both_ways(scenario: &PlacedExternalScenario, label: &str) {
    let b2_runtime = scenario
        .fixture
        .member_comms_runtime(&scenario.b2_session)
        .await;
    let b2_peer = b2_runtime.peer_id().expect("b2 peer id");
    let external_peer = scenario.external.self_descriptor().peer_id;
    let receipt = send_peer_text(
        &scenario.external_runtime,
        b2_peer,
        &format!("{label} ext->b2"),
    )
    .await
    .expect("the external peer delivers to the placed member");
    assert!(
        peer_message_receipt_proves_admission(&receipt),
        "ext -> b2 must be admitted by the placed member's host runtime: {receipt:?}"
    );
    let receipt = send_peer_text(&b2_runtime, external_peer, &format!("{label} b2->ext"))
        .await
        .expect("the placed member delivers to the external peer");
    assert!(
        peer_message_receipt_proves_admission(&receipt),
        "b2 -> ext must be admitted by the external peer: {receipt:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn placed_member_external_edge_delivers_both_ways_and_unwire_refuses_both_ways() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scenario = placed_external_scenario("xhw-pext-wire").await;
    assert!(
        scenario
            .fixture
            .member_trusts_peer(
                &scenario.b2_session,
                &scenario.external.self_descriptor().peer_id.to_string()
            )
            .await,
        "the host member trusts the external peer after the wire"
    );
    assert_placed_external_delivers_both_ways(&scenario, "wired").await;

    let external_name = meerkat_core::comms::PeerName::new(
        scenario
            .external
            .self_descriptor()
            .name
            .as_str()
            .to_string(),
    )
    .expect("external peer name");
    scenario
        .controlling
        .handle
        .unwire(
            identity("b2"),
            meerkat_mob::PeerTarget::External(scenario.external.self_descriptor()),
        )
        .await
        .expect("unwire removes the host row before committing");
    assert!(
        !scenario
            .fixture
            .member_trusts_peer(
                &scenario.b2_session,
                &scenario.external.self_descriptor().peer_id.to_string()
            )
            .await,
        "the host member no longer trusts the external peer"
    );
    let b2_runtime = scenario
        .fixture
        .member_comms_runtime(&scenario.b2_session)
        .await;
    let b2_peer = b2_runtime.peer_id().expect("b2 peer id");
    assert_send_not_admitted(&scenario.external_runtime, b2_peer, "unwired ext->b2").await;
    assert_send_not_admitted(
        &b2_runtime,
        scenario.external.self_descriptor().peer_id,
        "unwired b2->ext",
    )
    .await;
    let unwired = scenario
        .controlling
        .storage_events
        .replay_all()
        .await
        .expect("replay mob events")
        .into_iter()
        .filter(|event| {
            matches!(
                &event.kind,
                MobEventKind::ExternalPeerUnwired { local, peer_name }
                    if local.as_str() == "b2" && peer_name == &external_name
            )
        })
        .count();
    assert_eq!(
        unwired, 1,
        "the unwire commits exactly one ExternalPeerUnwired"
    );
    scenario.fixture.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn placed_member_external_edge_retirement_converges() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scenario = placed_external_scenario("xhw-pext-retire").await;
    assert_placed_external_delivers_both_ways(&scenario, "before retire").await;
    let b2_peer = placed_member_descriptor(&scenario.controlling, "b2")
        .await
        .peer_id;
    scenario
        .controlling
        .handle
        .retire(identity("b2"))
        .await
        .expect("retire a placed member with an external edge");
    assert!(
        scenario
            .controlling
            .handle
            .get_member(&identity("b2"))
            .await
            .expect("query retired b2")
            .is_none(),
        "the retired member leaves the roster"
    );
    assert!(external_route_installs_at_rest(&scenario.controlling).await);
    assert!(
        scenario
            .controlling
            .handle
            .member_peer_endpoint(&identity("b2"))
            .await
            .expect("query retired endpoint")
            .is_none()
    );
    assert_send_not_admitted(&scenario.external_runtime, b2_peer, "retired ext->b2").await;
    scenario.fixture.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn placed_member_external_edge_is_reestablished_after_member_host_restart() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scenario = placed_external_scenario("xhw-pext-host-restart").await;
    assert_placed_external_delivers_both_ways(&scenario, "before the host restart").await;
    let PlacedExternalScenario {
        controlling,
        fixture,
        host_id,
        external,
        external_runtime,
        b2_session,
    } = scenario;
    // Public readiness includes comms reachability, a member event-pump
    // observation, and that pump is demand-driven: it polls, and records
    // reachability, only while a consumer holds it. Without one, readiness
    // was never signalled and this row timed out on every run. Keep the
    // public placed-member event subscription alive across the restart, the
    // same real consumer host_restart_reinstalls_wired_peer_trust_without_manual_drive
    // holds.
    let b2_events = controlling
        .handle
        .subscribe_agent_events(&identity("b2"))
        .await
        .expect("subscribe to b2 events through the public API");
    // The revived member holds no volatile trust rows: the new host
    // incarnation re-derives and reinstalls the external route without a
    // manual drive.
    let fixture = fixture.partition().await.restore().await;
    wait_until("public readiness after the member-host restart", || async {
        public_remote_member_ready(&controlling, "b2", &host_id, &b2_session, &b2_events).await
    })
    .await;
    wait_until(
        "the host member to trust the external peer again",
        || async {
            fixture
                .member_trusts_peer(&b2_session, &external.self_descriptor().peer_id.to_string())
                .await
        },
    )
    .await;
    let scenario = PlacedExternalScenario {
        controlling,
        fixture,
        host_id,
        external,
        external_runtime,
        b2_session,
    };
    assert_placed_external_delivers_both_ways(&scenario, "after the host restart").await;
    scenario.fixture.shutdown().await;
}

/// Base64 text of the eight bytes of the file the attachment rows store.
const ATTACHED_FILE_DATA: &str = "iVBORw0KGgo=";

/// A member client that makes the member's own `send_message` call to the
/// peer `to` with one attachment, the stored blob `blob_id`, as a reference
/// or, with `inline`, carried in the message, and then completes.
/// `requests` holds what the model was asked, call by call.
fn member_client_sending_one_attachment(
    to: &str,
    blob_id: &meerkat_core::BlobId,
    inline: bool,
    requests: Arc<std::sync::Mutex<Vec<Vec<meerkat_core::Message>>>>,
) -> Arc<dyn meerkat_client::LlmClient> {
    let entry = if inline {
        serde_json::json!({ "blob_id": blob_id.as_str(), "name": "chart.png", "inline": true })
    } else {
        serde_json::json!({ "blob_id": blob_id.as_str(), "name": "chart.png" })
    };
    scripted_member_client_calling_tool_then_completing(
        "send_message",
        serde_json::json!({
            "peer_id": to,
            "body": "the chart is attached",
            "handling_mode": "queue",
            "attachments": [entry],
        }),
        "attachment-sent",
        requests,
    )
}

/// The result of the one tool call a member's turn made, as its model was
/// shown it in the request that followed: whether it is an error, and its
/// text. The request holds the session's whole transcript, so the turn's
/// results are the last results message of it.
async fn the_tool_result_the_member_was_shown(
    requests: &Arc<std::sync::Mutex<Vec<Vec<meerkat_core::Message>>>>,
) -> (bool, String) {
    wait_until("the member's model to be shown its tool result", || async {
        requests.lock().expect("member request log").len() >= 2
    })
    .await;
    let requests = requests.lock().expect("member request log");
    let results = requests[1]
        .iter()
        .rev()
        .find_map(|message| match message {
            meerkat_core::Message::ToolResults { results, .. } => Some(results),
            _ => None,
        })
        .expect("the request after the tool call holds its results");
    assert_eq!(results.len(), 1, "the turn made exactly one tool call");
    (results[0].is_error, results[0].text_content())
}

/// A placed member's own `send_message` with one attachment was made, not
/// refused: `sent` is the result the member's model was shown. Returns the
/// send tool's result.
fn assert_the_send_was_made(sent: &(bool, String), when: &str) -> serde_json::Value {
    let (is_error, text) = sent;
    assert!(
        !is_error,
        "{when}: a placed member's send with an attachment is not refused: {text}"
    );
    let result: serde_json::Value =
        serde_json::from_str(text).expect("the send tool's result is JSON");
    assert_eq!(result["status"], "sent", "{when}: {result}");
    result
}

/// A placed member's own `send_message` with one attachment is sent, and
/// the receiving peer's queue entry holds the reference: `sent` is the
/// result the member's model was shown, `taken` the marks the peer has
/// taken so far, of which this message's are entry `nth` (from one).
fn assert_the_attachment_reached_the_peer(
    sent: &(bool, String),
    taken: &[meerkat_core::comms::PeerMessageMarks],
    nth: usize,
    blob_id: &meerkat_core::BlobId,
    when: &str,
) {
    assert_the_send_was_made(sent, when);
    assert_eq!(
        taken.len(),
        nth,
        "{when}: the peer took one marked message per send: {taken:?}"
    );
    assert_eq!(
        taken[nth - 1].attachments,
        Some(vec![meerkat_core::comms::PeerAttachment::blob(
            Some("chart.png".to_string()),
            "image/png",
            8,
            blob_id.clone(),
        )]),
        "{when}: the peer's queue entry holds the reference"
    );
}

/// The member `b2` placed on a member host whose runtime is persistent,
/// wired to an external peer that trusts it.
struct PlacedAttachScenario {
    controlling: ControllingMob,
    fixture: support::HostDaemonFixture,
    host_id: String,
    b2_session: String,
}

/// Place `b2` on a member host daemon built over `realm`, with
/// `member_client` as the member's model, and wire it to `external`.
async fn placed_member_wired_to_an_external_peer(
    label: &str,
    realm: &Arc<support::MemberRealm>,
    external: &PeerCommsEndpoint,
    member_client: Arc<dyn meerkat_client::LlmClient>,
) -> PlacedAttachScenario {
    let mut opts = HostFixtureOptions::named(&format!("{label}-host")).with_member_build();
    opts.member_realm = Some(Arc::clone(realm));
    opts.member_llm_client = Some(member_client);
    let fixture = spawn_host_daemon_fixture(opts)
        .await
        .expect("spawn member-build host fixture");
    let controlling = create_controlling_mob(label).await;
    let report = controlling.bind_fixture(&fixture).await;
    controlling
        .spawn_placed("worker", "b2", &report.host_id)
        .await
        .expect("b2 materializes on the host");
    controlling
        .handle
        .wire(
            identity("b2"),
            meerkat_mob::PeerTarget::External(external.self_descriptor()),
        )
        .await
        .expect("a placed member wires an external peer through its host");
    assert!(
        external_route_installs_at_rest(&controlling).await,
        "the external route install is realized on the host"
    );
    external
        .trust(placed_member_descriptor(&controlling, "b2").await)
        .await;
    let b2_session = fixture
        .host_binding_record(controlling.mob_id.as_ref())
        .await
        .materialized
        .get("b2")
        .cloned()
        .expect("b2 materialized row")
        .session_id;
    PlacedAttachScenario {
        controlling,
        fixture,
        host_id: report.host_id,
        b2_session,
    }
}

/// Make the placed member `b2` take one turn on `prompt`.
async fn b2_takes_a_turn(controlling: &ControllingMob, prompt: &str) {
    controlling
        .handle
        .member(&identity("b2"))
        .await
        .expect("b2 handle")
        .send(prompt, HandlingMode::Queue)
        .await
        .expect("the turn admits");
}

/// A member placed on a member host attaches a file of that host realm's
/// blob store to its own send, as a member built in its mob's own process
/// does: the send is made and the receiving peer's queue entry holds the
/// reference. Both paths that build a placed member's comms runtime are
/// driven: the materialize, and the revival after the host restarts.
#[tokio::test(flavor = "multi_thread")]
async fn a_placed_member_attaches_a_file_of_its_hosts_store_before_and_after_a_host_restart() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    // The host realm's blob store holds the file before the daemon starts,
    // and keeps it across the restart.
    let realm = member_realm();
    let blob = realm
        .blob_store
        .put_image("image/png", ATTACHED_FILE_DATA)
        .await
        .expect("the host realm's store takes the file");
    let external = Arc::new(spawn_peer_comms_endpoint("xhw-attach-ext", true, None).await);
    let external_peer = external.self_descriptor().peer_id.to_string();

    let first_requests = Arc::new(std::sync::Mutex::new(Vec::new()));
    let PlacedAttachScenario {
        controlling,
        fixture,
        host_id,
        b2_session,
    } = placed_member_wired_to_an_external_peer(
        "xhw-attach",
        &realm,
        &external,
        member_client_sending_one_attachment(
            &external_peer,
            &blob.blob_id,
            false,
            Arc::clone(&first_requests),
        ),
    )
    .await;

    // The member as the materialize built it.
    b2_takes_a_turn(&controlling, "attach-turn-one").await;
    let sent = the_tool_result_the_member_was_shown(&first_requests).await;
    wait_until("the peer to take the first send", || async {
        sent.0 || !external.message_marks_taken().is_empty()
    })
    .await;
    assert_the_attachment_reached_the_peer(
        &sent,
        &external.message_marks_taken(),
        1,
        &blob.blob_id,
        "the member as the materialize built it",
    );
    reply_rows(&controlling, "b2", "attach-turn-one").await;

    // The member as the revival built it, after the host restarted.
    let b2_events = controlling
        .handle
        .subscribe_agent_events(&identity("b2"))
        .await
        .expect("subscribe to b2 events through the public API");
    let second_requests = Arc::new(std::sync::Mutex::new(Vec::new()));
    let fixture = fixture
        .partition()
        .await
        .restore_with_member_llm_client(member_client_sending_one_attachment(
            &external_peer,
            &blob.blob_id,
            false,
            Arc::clone(&second_requests),
        ))
        .await;
    wait_until("public readiness after the member-host restart", || async {
        public_remote_member_ready(&controlling, "b2", &host_id, &b2_session, &b2_events).await
    })
    .await;
    wait_until(
        "the host member to trust the external peer again",
        || async {
            fixture
                .member_trusts_peer(&b2_session, &external_peer)
                .await
        },
    )
    .await;
    b2_takes_a_turn(&controlling, "attach-turn-two").await;
    let sent = the_tool_result_the_member_was_shown(&second_requests).await;
    wait_until("the peer to take the second send", || async {
        sent.0 || external.message_marks_taken().len() >= 2
    })
    .await;
    assert_the_attachment_reached_the_peer(
        &sent,
        &external.message_marks_taken(),
        2,
        &blob.blob_id,
        "the member as the revival built it",
    );

    fixture.shutdown().await;
}

/// A member placed on a member host attaches an image of that host realm's
/// blob store with `"inline": true`: the image travels in the message
/// itself, read from the host's store before transport, and the receiving
/// peer takes its bytes. Nothing of it travels as a delivery mark.
#[tokio::test(flavor = "multi_thread")]
async fn a_placed_member_attaches_an_image_inline_from_its_hosts_store() {
    use meerkat_core::types::{ContentBlock, ImageData};

    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let realm = member_realm();
    let blob = realm
        .blob_store
        .put_image("image/png", ATTACHED_FILE_DATA)
        .await
        .expect("the host realm's store takes the image");
    let external = Arc::new(spawn_peer_comms_endpoint("xhw-inline-ext", true, None).await);
    let external_peer = external.self_descriptor().peer_id.to_string();

    let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
    let PlacedAttachScenario {
        controlling,
        fixture,
        ..
    } = placed_member_wired_to_an_external_peer(
        "xhw-inline",
        &realm,
        &external,
        member_client_sending_one_attachment(
            &external_peer,
            &blob.blob_id,
            true,
            Arc::clone(&requests),
        ),
    )
    .await;

    b2_takes_a_turn(&controlling, "attach-inline-turn").await;
    let sent = the_tool_result_the_member_was_shown(&requests).await;
    wait_until("the peer to take the message with the image", || async {
        sent.0 || !external.message_blocks_taken().is_empty()
    })
    .await;
    let result = assert_the_send_was_made(&sent, "an inline image");
    assert!(
        result.get("attachments_left_out").is_none(),
        "an image of eight bytes is not left out: {result}"
    );
    let taken = external.message_blocks_taken();
    assert_eq!(
        taken.len(),
        1,
        "the peer took one message with blocks: {taken:?}"
    );
    let images: Vec<_> = taken[0]
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Image {
                media_type, data, ..
            } => Some((media_type.as_str(), data)),
            _ => None,
        })
        .collect();
    assert_eq!(
        images,
        vec![(
            "image/png",
            &ImageData::Inline {
                data: ATTACHED_FILE_DATA.to_string(),
            },
        )],
        "the message the peer took carries the image's bytes"
    );
    assert!(
        external
            .message_marks_taken()
            .iter()
            .all(|marks| marks.attachments.is_none()),
        "an image carried in the message is no attachment mark"
    );
    reply_rows(&controlling, "b2", "attach-inline-turn").await;

    fixture.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn placed_member_external_unwire_on_a_confirmed_revoked_host_commits_without_removal() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scenario = placed_external_scenario("xhw-pext-revoked").await;
    scenario
        .controlling
        .handle
        .revoke_host(&scenario.host_id)
        .await
        .expect("revoke the host");
    // A wire to another peer is refused typed: the host is not bound.
    let other = spawn_peer_comms_endpoint("xhw-pext-revoked-other", true, None).await;
    let refused = scenario
        .controlling
        .handle
        .wire(
            identity("b2"),
            meerkat_mob::PeerTarget::External(other.self_descriptor()),
        )
        .await;
    assert!(
        matches!(
            refused,
            Err(MobError::BridgeCommandRejected {
                cause: BridgeRejectionCause::NotBound,
                ..
            })
        ),
        "a wire on a revoked host is refused typed before the edge commits, got {refused:?}"
    );
    // The revoked host's trust store is gone, so the existing edge unwires
    // without a removal ACK and without retiring the member.
    scenario
        .controlling
        .handle
        .unwire(
            identity("b2"),
            meerkat_mob::PeerTarget::External(scenario.external.self_descriptor()),
        )
        .await
        .expect("unwire commits on a confirmed-revoked host");
    assert!(external_route_installs_at_rest(&scenario.controlling).await);
    let unwired = scenario
        .controlling
        .storage_events
        .replay_all()
        .await
        .expect("replay mob events")
        .into_iter()
        .filter(|event| {
            matches!(
                &event.kind,
                MobEventKind::ExternalPeerUnwired { local, .. } if local.as_str() == "b2"
            )
        })
        .count();
    assert_eq!(unwired, 1);
    scenario.fixture.shutdown().await;
}

struct ScriptedExternalScenario {
    controlling: ControllingMob,
    scripted: ScriptedHostPeer,
    external_descriptor: meerkat_core::comms::TrustedPeerDescriptor,
}

async fn scripted_external_scenario(label: &str) -> ScriptedExternalScenario {
    let scripted = spawn_scripted_host_peer(&format!("{label}-host")).await;
    let probe = Arc::new(spawn_peer_comms_endpoint(&format!("{label}-b2"), true, None).await);
    scripted.script_member_identity("b2", member_identity_of(&probe));
    scripted.bind_member_endpoint("b2", Arc::clone(&probe));
    let controlling = create_controlling_mob(label).await;
    let report = controlling.bind_scripted(&scripted).await;
    controlling
        .spawn_placed("worker", "b2", &report.host_id)
        .await
        .expect("b2 placed on the scripted host");
    let external = spawn_peer_comms_endpoint(&format!("{label}-ext"), true, None).await;
    let external_descriptor = external.self_descriptor();
    controlling
        .handle
        .wire(
            identity("b2"),
            meerkat_mob::PeerTarget::External(external_descriptor.clone()),
        )
        .await
        .expect("wire the placed member to the external peer");
    assert!(external_route_installs_at_rest(&controlling).await);
    ScriptedExternalScenario {
        controlling,
        scripted,
        external_descriptor,
    }
}

fn installs_for(scripted: &ScriptedHostPeer, peer_id: &str) -> usize {
    scripted
        .received_install_peer_trust_payloads()
        .iter()
        .filter(|payload| payload.agent_identity == "b2" && payload.peer.peer_id == peer_id)
        .count()
}

async fn b2_wired_to(controlling: &ControllingMob, name: &str) -> bool {
    controlling
        .handle
        .get_member(&identity("b2"))
        .await
        .expect("get b2")
        .is_some_and(|entry| entry.wired_to.iter().any(|peer| peer.as_str() == name))
}

#[tokio::test(flavor = "multi_thread")]
async fn placed_member_external_route_is_rederived_after_a_controller_restart() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scenario = scripted_external_scenario("xhw-pext-ctl-restart").await;
    let peer_id = scenario.external_descriptor.peer_id.to_string();
    let before = installs_for(&scenario.scripted, &peer_id);
    let controlling = scenario.controlling.restart().await;
    // Cold recovery re-derives the external route from durable facts; the
    // drain realizes it again on the host (a fresh InstallPeerTrust).
    controlling
        .handle
        .drive_route_installs()
        .await
        .expect("drive the recovered ledger");
    wait_until(
        "the recovered external route to be reinstalled on the host",
        || async { installs_for(&scenario.scripted, &peer_id) > before },
    )
    .await;
    assert!(external_route_installs_at_rest(&controlling).await);
    assert!(b2_wired_to(&controlling, scenario.external_descriptor.name.as_str()).await);
    scenario.scripted.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn placed_member_external_removal_timeout_keeps_the_edge_and_reinstalls_trust() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scenario = scripted_external_scenario("xhw-pext-remove-timeout").await;
    let peer_id = scenario.external_descriptor.peer_id.to_string();
    let before = installs_for(&scenario.scripted, &peer_id);
    // Drop the removal reply and its one resend: the outcome is unknown.
    scenario.scripted.drop_next_remove_peer_trust_replies(2);
    let timed_out = scenario
        .controlling
        .handle
        .unwire(
            identity("b2"),
            meerkat_mob::PeerTarget::External(scenario.external_descriptor.clone()),
        )
        .await;
    assert!(
        timed_out.is_err(),
        "a timed-out removal is an unwire failure"
    );
    assert!(
        b2_wired_to(
            &scenario.controlling,
            scenario.external_descriptor.name.as_str()
        )
        .await,
        "the edge stays wired"
    );
    wait_until("the host row to be reinstalled", || async {
        installs_for(&scenario.scripted, &peer_id) > before
    })
    .await;
    assert!(
        external_route_installs_at_rest(&scenario.controlling).await,
        "complete only once the reinstall is acknowledged"
    );
    scenario.scripted.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn placed_member_duplicate_external_peer_id_is_refused_typed() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scenario = scripted_external_scenario("xhw-pext-dup").await;
    let mut alias = scenario.external_descriptor.clone();
    alias.name =
        meerkat_core::comms::PeerName::new("xhw-pext-dup-alias".to_string()).expect("alias name");
    let refused = scenario
        .controlling
        .handle
        .wire(identity("b2"), meerkat_mob::PeerTarget::External(alias))
        .await;
    assert!(
        matches!(refused, Err(MobError::WiringError(_))),
        "a second name for the same peer id is refused typed, got {refused:?}"
    );
    assert!(!b2_wired_to(&scenario.controlling, "xhw-pext-dup-alias").await);
    scenario.scripted.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn placed_member_external_install_and_removal_rejections_are_typed() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("xhw-pext-scripted-host").await;
    let probe = Arc::new(spawn_peer_comms_endpoint("xhw-pext-scripted-b2", true, None).await);
    scripted.script_member_identity("b2", member_identity_of(&probe));
    scripted.bind_member_endpoint("b2", Arc::clone(&probe));
    let controlling = create_controlling_mob("xhw-pext-scripted").await;
    let report = controlling.bind_scripted(&scripted).await;
    controlling
        .spawn_placed("worker", "b2", &report.host_id)
        .await
        .expect("b2 placed on the scripted host");
    let external = spawn_peer_comms_endpoint("xhw-pext-scripted-ext", true, None).await;
    let external_descriptor = external.self_descriptor();

    // A rejected host install never unwinds the committed edge: the
    // obligation is named by the projection until a retry drains it.
    scripted.reject_next_install_peer_trust(
        BridgeRejectionCause::Unavailable,
        "scripted external install rejection",
    );
    controlling
        .handle
        .wire(
            identity("b2"),
            meerkat_mob::PeerTarget::External(external_descriptor.clone()),
        )
        .await
        .expect("the wire commits the edge and records the obligation");
    let installs = controlling
        .handle
        .route_installs()
        .await
        .expect("route installs projection");
    assert!(
        !installs.complete,
        "an outstanding external install marks the projection incomplete"
    );
    assert_eq!(installs.outstanding_external.len(), 1);
    let obligation = &installs.outstanding_external[0];
    assert_eq!(obligation.local, "b2");
    assert_eq!(obligation.peer_id, external_descriptor.peer_id.to_string());
    assert_eq!(obligation.host.0, report.host_id);
    controlling
        .handle
        .drive_route_installs()
        .await
        .expect("drive the pending install");
    assert!(external_route_installs_at_rest(&controlling).await);
    let installed = scripted.received_install_peer_trust_payloads();
    let last = installed.last().expect("the host received the install");
    assert_eq!(last.agent_identity, "b2");
    assert_eq!(last.peer.peer_id, external_descriptor.peer_id.to_string());

    // A rejected host removal leaves the edge wired and returns the error;
    // the next unwire removes it for real.
    scripted.reject_remove_peer_trust_for(
        "b2",
        BridgeRejectionCause::Unavailable,
        "scripted external removal rejection",
    );
    let rejected = controlling
        .handle
        .unwire(
            identity("b2"),
            meerkat_mob::PeerTarget::External(external_descriptor.clone()),
        )
        .await;
    assert!(
        matches!(
            rejected,
            Err(MobError::BridgeCommandRejected {
                cause: BridgeRejectionCause::Unavailable,
                ..
            })
        ),
        "a rejected host removal is a typed unwire failure, got {rejected:?}"
    );
    assert!(
        b2_wired_to(&controlling, external_descriptor.name.as_str()).await,
        "the machine edge stays wired after a rejected removal"
    );
    let removals_before = scripted.received_remove_peer_trust_payloads().len();
    controlling
        .handle
        .unwire(
            identity("b2"),
            meerkat_mob::PeerTarget::External(external_descriptor.clone()),
        )
        .await
        .expect("the edge was still wired, so a second unwire removes it");
    assert_eq!(
        scripted.received_remove_peer_trust_payloads().len(),
        removals_before + 1,
        "the second unwire sent exactly one more RemovePeerTrust"
    );
    scripted.shutdown();
}

// ==========================================================================
// A new edge to a placed member wakes a Dormant local member
// ==========================================================================

/// A Dormant local member that a new edge joins to a member placed on
/// another host is woken by the wire itself: the placed member cannot use
/// the member's in-process wake route, so MobMachine's wire opens the
/// member's wake, and the member is Live with no touch. The placed member
/// then reaches it over the installed route.
#[tokio::test(flavor = "multi_thread")]
#[cfg(feature = "test-support")]
async fn wiring_a_dormant_member_to_a_placed_member_wakes_it_and_the_placed_member_reaches_it() {
    use meerkat_mob::machines::mob_machine::MemberMaterializationPhase;

    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = spawn_host_daemon_fixture(
        HostFixtureOptions::named("xhw-dormant-wire-host-b").with_member_build(),
    )
    .await
    .expect("spawn member-build host fixture");
    let controlling = create_controlling_mob("xhw-dormant-wire").await;
    let report = controlling.bind_fixture(&fixture).await;
    let mob_id = controlling.mob_id.to_string();
    spawn_local_worker(&controlling, "a1").await;
    controlling
        .spawn_placed("worker", "b2", &report.host_id)
        .await
        .expect("b2 materializes on host B");

    // a1 is made Dormant: its registration is released once it is quiescent
    // (a release is refused retryably until its runtime binding landed).
    wait_until("a1 to be released", || async {
        controlling
            .handle
            .release_member(&identity("a1"))
            .await
            .is_ok()
    })
    .await;
    wait_until("a1 to be Dormant", || async {
        controlling
            .handle
            .member_materialization_for_test(&identity("a1"))
            == Some(MemberMaterializationPhase::Dormant)
    })
    .await;

    controlling
        .handle
        .wire(identity("a1"), identity("b2"))
        .await
        .expect("wire the dormant a1 to the placed b2");
    wait_until("the wire to wake a1", || async {
        controlling
            .handle
            .member_materialization_for_test(&identity("a1"))
            == Some(MemberMaterializationPhase::Live)
    })
    .await;
    wait_until("the route installs to settle", || async {
        route_installs_at_rest(&controlling).await
    })
    .await;

    let b2_row = fixture
        .host_binding_record(&mob_id)
        .await
        .materialized
        .get("b2")
        .cloned()
        .expect("b2 materialized row on host B");
    let a1_session = controlling.member_session_id(&identity("a1")).await;
    let a1_runtime = controlling.member_comms_runtime(&a1_session).await;
    let a1_peer = a1_runtime.peer_id().expect("a1 peer id");
    wait_until("b2 to trust the woken a1", || async {
        fixture
            .member_trusts_peer(&b2_row.session_id, &a1_peer.to_string())
            .await
    })
    .await;
    let b2_runtime = fixture.member_comms_runtime(&b2_row.session_id).await;
    let receipt = send_peer_text(&b2_runtime, a1_peer, "b2 reaches a1, woken by the wire")
        .await
        .expect("b2 -> a1 delivers");
    assert!(
        peer_message_receipt_proves_admission(&receipt),
        "b2 -> a1 must be receiver-acked, got {receipt:?}"
    );
    assert_eq!(
        controlling
            .handle
            .member_materialization_for_test(&identity("a1")),
        Some(MemberMaterializationPhase::Live),
        "a1 stays Live: a member wired to a placed member is not released"
    );
    fixture.shutdown().await;
}

// ==========================================================================
// A placed member's queued peer message at its retirement: its answer is
// claimed while its sender still trusts the member
// ==========================================================================

/// A local member is wired to a placed member whose runtime the member host
/// holds. The placed member's run takes a first message and parks in its
/// model call; a second message queues behind that run. The mob retires the
/// placed member, and the answer for the queued message is held right after
/// its claim, where the member host ends the queued input.
///
/// - The answer for the queued message is claimed.
/// - At that claim the sender still trusts the placed member: a frame the
///   member sends then is not dropped as one from an untrusted sender.
/// - The retirement completes.
#[tokio::test(flavor = "multi_thread")]
async fn a_placed_members_queued_message_is_answered_while_its_sender_still_trusts_it() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let gate = StallGate::new();
    let mut opts = HostFixtureOptions::named("xhw-pq-host-b").with_member_build();
    opts.member_llm_client = Some(scripted_member_client_stalling(gate.clone()));
    let fixture = spawn_host_daemon_fixture(opts)
        .await
        .expect("spawn member-build host fixture");
    let controlling = create_controlling_mob("xhw-pq").await;
    let report = controlling.bind_fixture(&fixture).await;
    let mob_id = controlling.mob_id.to_string();

    spawn_local_worker(&controlling, "a1").await;
    controlling
        .spawn_placed("worker", "b2", &report.host_id)
        .await
        .expect("b2 materializes on host B");
    controlling
        .handle
        .wire_members_batch([("a1", "b2")])
        .await
        .expect("a1 and b2 are wired");
    wait_until("the route installs to be at rest", || {
        route_installs_at_rest(&controlling)
    })
    .await;

    let b2_row = fixture
        .host_binding_record(&mob_id)
        .await
        .materialized
        .get("b2")
        .cloned()
        .expect("b2 materialized row on host B");
    let b2_peer = fixture
        .member_comms_runtime(&b2_row.session_id)
        .await
        .peer_id()
        .expect("b2 peer id")
        .to_string();
    let a1_session = controlling.member_session_id(&identity("a1")).await;
    let trusted_before = controlling
        .local_member_trusts_peer(&a1_session, &b2_peer)
        .await;

    // The first message is taken by a run of b2, which parks in its model
    // call; the second one queues behind that run.
    controlling
        .handle
        .send_peer_message(
            identity("a1"),
            identity("b2"),
            "first: a run takes it",
            HandlingMode::Queue,
        )
        .await
        .expect("a1 -> b2 delivers the first message");
    tokio::time::timeout(WAIT, gate.wait_until_entered())
        .await
        .expect("b2's run parks in its model call");
    let second = controlling
        .handle
        .send_peer_message(
            identity("a1"),
            identity("b2"),
            "second: queued behind the run",
            HandlingMode::Queue,
        )
        .await
        .expect("a1 -> b2 delivers the second message");
    let held = meerkat_runtime::handles::end_answer_claim_hold::hold(
        meerkat_core::PeerCorrelationId::from_uuid(second.envelope_id),
    );

    let retiring = tokio::spawn({
        let handle = controlling.handle.clone();
        async move {
            handle
                .retire(identity("b2"))
                .await
                .map_err(|error| error.to_string())
        }
    });
    // The answer for the queued message is claimed where the member host
    // ends the queued input. Does its sender still trust the member then?
    let claimed = tokio::time::timeout(WAIT, held.reached()).await.is_ok();
    let trusted_at_the_claim = controlling
        .local_member_trusts_peer(&a1_session, &b2_peer)
        .await;
    held.release();
    gate.release();
    let retired = tokio::time::timeout(WAIT, retiring)
        .await
        .expect("the retirement returns")
        .expect("the retirement's task is not dropped");

    assert_eq!(
        (trusted_before, claimed, trusted_at_the_claim, retired),
        (true, true, true, Ok(())),
        "(the sender trusted the placed member before the retirement, the answer for the \
         queued message was claimed, the sender still trusted the member at that claim, the \
         retirement's answer)"
    );
    fixture.shutdown().await;
}

// ==========================================================================
// The quiesce of a retiring placed member on its host: what the controller
// asks, and the outcome MobMachine holds before the trust cleanups
// ==========================================================================

// These rows read MobMachine's entry through the handle's test accessor, so
// they and their helpers build only with the `test-support` feature.
#[cfg(feature = "test-support")]
use meerkat_mob::machines::mob_machine::PlacedRetirementQuiesce;
#[cfg(feature = "test-support")]
use meerkat_mob::runtime::bridge_protocol::HOST_FEATURE_RETIREMENT_QUIESCE;

/// What one retirement of a placed member showed about its host's quiesce.
#[cfg(feature = "test-support")]
#[derive(Debug, PartialEq, Eq)]
struct PlacedQuiesceObserved {
    /// The entries MobMachine held when the first drive had stopped behind
    /// the quiesce, at the first trust cleanup of a surviving peer.
    held_after_the_first_drive: Vec<PlacedRetirementQuiesce>,
    /// How many feature probes and quiesce commands the host received in
    /// the first drive.
    first_drive: (usize, usize),
    /// The same counts for the drive that took the retirement up again.
    second_drive: (usize, usize),
    /// The entries MobMachine holds once the retirement has ended.
    held_at_the_end: Vec<PlacedRetirementQuiesce>,
    /// How often the host was asked to release the member.
    releases: u64,
}

#[cfg(feature = "test-support")]
fn probes_and_quiesces(kinds: &[String]) -> (usize, usize) {
    (
        kinds.iter().filter(|kind| *kind == "host_features").count(),
        kinds
            .iter()
            .filter(|kind| *kind == "quiesce_member")
            .count(),
    )
}

/// Two members placed on one scripted host and wired; the host is told how
/// to answer the feature probe and the quiesce; the first drive of b2's
/// retirement is stopped at the trust cleanup of the surviving c3 (a stage
/// behind the quiesce), where MobMachine's entry is read; the retirement is
/// then taken up again and ends.
#[cfg(feature = "test-support")]
async fn retire_a_placed_member_on_a_scripted_host(
    label: &str,
    mode: support::ScriptedV7Mode,
    quiesce: Option<&'static str>,
) -> PlacedQuiesceObserved {
    let scripted = spawn_scripted_host_peer(&format!("{label}-host")).await;
    let b2 = Arc::new(spawn_peer_comms_endpoint(&format!("{label}-b2"), true, None).await);
    let c3 = Arc::new(spawn_peer_comms_endpoint(&format!("{label}-c3"), true, None).await);
    scripted.script_member_identity("b2", member_identity_of(&b2));
    scripted.script_member_identity("c3", member_identity_of(&c3));
    scripted.bind_member_endpoint("b2", Arc::clone(&b2));
    scripted.bind_member_endpoint("c3", Arc::clone(&c3));

    let controlling = create_controlling_mob(label).await;
    let report = controlling.bind_scripted(&scripted).await;
    controlling
        .spawn_placed("worker", "b2", &report.host_id)
        .await
        .expect("b2 placed");
    controlling
        .spawn_placed("worker", "c3", &report.host_id)
        .await
        .expect("c3 placed");
    controlling
        .handle
        .wire(identity("b2"), identity("c3"))
        .await
        .expect("same-host placed edge converges");

    scripted.serve_v7(mode);
    scripted.script_quiesce_outcome(quiesce);
    scripted.reject_remove_peer_trust_for(
        "c3",
        BridgeRejectionCause::Unavailable,
        "injected survivor remove failure",
    );
    let b2_responder = spawn_scripted_member_turn_responder(Arc::clone(&b2));
    let before = probes_and_quiesces(&scripted.received_command_kinds());
    controlling
        .handle
        .retire(identity("b2"))
        .await
        .expect_err("the first drive stops at the surviving peer's trust cleanup");
    let held_after_the_first_drive = controlling.handle.placed_retirement_quiesce_for_test();
    let after_first = probes_and_quiesces(&scripted.received_command_kinds());

    controlling
        .handle
        .redrive_retirement(identity("b2"))
        .await
        .expect("the retirement taken up again ends");
    let after_second = probes_and_quiesces(&scripted.received_command_kinds());
    let observed = PlacedQuiesceObserved {
        held_after_the_first_drive,
        first_drive: (after_first.0 - before.0, after_first.1 - before.1),
        second_drive: (
            after_second.0 - after_first.0,
            after_second.1 - after_first.1,
        ),
        held_at_the_end: controlling.handle.placed_retirement_quiesce_for_test(),
        releases: scripted.release_count(),
    };
    b2_responder.shutdown();
    scripted.shutdown();
    observed
}

/// A HOST THAT DOES NOT SERVE THE QUIESCE IS NEVER SENT IT. A host before
/// protocol V7 refuses the feature probe, and a V7 host that does not list
/// the feature answers it without the name: for both the controller sends no
/// `quiesce_member`, MobMachine holds `HostDoesNotServe` before the trust
/// cleanups, and the retirement goes on as it did before. A retirement taken
/// up again asks again. The entry is dropped where the retirement's archive
/// is observed.
#[tokio::test(flavor = "multi_thread")]
#[cfg(feature = "test-support")]
async fn a_host_that_does_not_serve_the_retirement_quiesce_is_never_sent_it() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    for (label, mode) in [
        ("xhw-pq-before-v7", support::ScriptedV7Mode::BeforeV7),
        (
            "xhw-pq-not-listed",
            support::ScriptedV7Mode::Features(vec!["prompt_context_fork".to_string()]),
        ),
    ] {
        let observed =
            retire_a_placed_member_on_a_scripted_host(label, mode, Some("settled")).await;
        assert_eq!(
            observed,
            PlacedQuiesceObserved {
                held_after_the_first_drive: vec![PlacedRetirementQuiesce::HostDoesNotServe],
                first_drive: (1, 0),
                second_drive: (1, 0),
                held_at_the_end: Vec::new(),
                releases: 1,
            },
            "{label}"
        );
    }
}

/// THE HOST'S ANSWER IS THE OUTCOME MOBMACHINE HOLDS. A host that lists the
/// feature is sent one `quiesce_member` in each drive of the retirement,
/// after one probe, and each of its three answers is the entry MobMachine
/// holds before the trust cleanups. The release still follows the trust
/// cleanups, once.
#[tokio::test(flavor = "multi_thread")]
#[cfg(feature = "test-support")]
async fn a_host_that_serves_the_retirement_quiesce_is_asked_once_in_each_drive() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    for (label, word, outcome) in [
        (
            "xhw-pq-settled",
            "settled",
            PlacedRetirementQuiesce::Settled,
        ),
        (
            "xhw-pq-outstanding",
            "sends_outstanding",
            PlacedRetirementQuiesce::SendsOutstanding,
        ),
        (
            "xhw-pq-not-live",
            "not_live",
            PlacedRetirementQuiesce::NotLive,
        ),
    ] {
        let observed = retire_a_placed_member_on_a_scripted_host(
            label,
            support::ScriptedV7Mode::Features(vec![HOST_FEATURE_RETIREMENT_QUIESCE.to_string()]),
            Some(word),
        )
        .await;
        assert_eq!(
            observed,
            PlacedQuiesceObserved {
                held_after_the_first_drive: vec![outcome],
                first_drive: (1, 1),
                second_drive: (1, 1),
                held_at_the_end: Vec::new(),
                releases: 1,
            },
            "{label}"
        );
    }
}

/// A HOST THAT NEVER ANSWERS THE QUIESCE HOLDS NO RETIREMENT. The host lists
/// the feature and never answers the command: the stage ends at its own
/// bound, MobMachine holds `HostUnavailable`, and the drive goes on to the
/// trust cleanups, where this row stops it. Taken up again against the same
/// silent host the retirement ends, with the member released.
#[tokio::test(flavor = "multi_thread")]
#[cfg(feature = "test-support")]
async fn a_host_that_never_answers_the_retirement_quiesce_holds_no_retirement() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let observed = retire_a_placed_member_on_a_scripted_host(
        "xhw-pq-silent",
        support::ScriptedV7Mode::Features(vec![HOST_FEATURE_RETIREMENT_QUIESCE.to_string()]),
        None,
    )
    .await;
    assert_eq!(
        observed,
        PlacedQuiesceObserved {
            held_after_the_first_drive: vec![PlacedRetirementQuiesce::HostUnavailable],
            first_drive: (1, 1),
            second_drive: (1, 1),
            held_at_the_end: Vec::new(),
            releases: 1,
        }
    );
}

/// A DESTROY THAT MARKED A PLACED MEMBER RETIRING AND NOT ITS WIRED PEER IS
/// FINISHED BY A SECOND ATTEMPT. Two members placed on one host and wired.
/// The first attempt marks b2 retiring and cannot record the start of c3's
/// retirement, so it ends incomplete with b2 retiring, c3 not, and no outcome
/// of b2's quiesce. The second attempt marks c3, asks the host for each
/// member before the first trust removal, releases both and completes.
#[tokio::test(flavor = "multi_thread")]
#[cfg(feature = "test-support")]
async fn a_destroy_that_marked_a_placed_member_and_not_its_wired_peer_is_finished_by_a_second_attempt()
 {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let label = "xhw-destroy-half";
    let scripted = spawn_scripted_host_peer(&format!("{label}-host")).await;
    let b2 = Arc::new(spawn_peer_comms_endpoint(&format!("{label}-b2"), true, None).await);
    let c3 = Arc::new(spawn_peer_comms_endpoint(&format!("{label}-c3"), true, None).await);
    scripted.script_member_identity("b2", member_identity_of(&b2));
    scripted.script_member_identity("c3", member_identity_of(&c3));
    scripted.bind_member_endpoint("b2", Arc::clone(&b2));
    scripted.bind_member_endpoint("c3", Arc::clone(&c3));

    let controlling = create_controlling_mob(label).await;
    let report = controlling.bind_scripted(&scripted).await;
    controlling
        .spawn_placed("worker", "b2", &report.host_id)
        .await
        .expect("b2 placed");
    controlling
        .spawn_placed("worker", "c3", &report.host_id)
        .await
        .expect("c3 placed");
    controlling
        .handle
        .wire(identity("b2"), identity("c3"))
        .await
        .expect("same-host placed edge converges");
    scripted.serve_v7(support::ScriptedV7Mode::Features(vec![
        HOST_FEATURE_RETIREMENT_QUIESCE.to_string(),
    ]));
    scripted.script_quiesce_outcome(Some("settled"));
    let b2_responder = spawn_scripted_member_turn_responder(Arc::clone(&b2));
    let c3_responder = spawn_scripted_member_turn_responder(Arc::clone(&c3));
    controlling
        .storage_events_in_memory
        .fail_next_retirement_started_append_of(&identity("c3"));

    let first = controlling
        .handle
        .destroy()
        .await
        .expect_err("the first attempt cannot record the start of c3's retirement");
    let first = match first {
        meerkat_mob::MobDestroyError::Incomplete { report } => report,
        other => panic!("expected an incomplete destroy, got {other:?}"),
    };
    assert!(
        first
            .errors
            .iter()
            .any(|error| error.contains("c3: destroy retire admission failed")),
        "the first attempt stops at c3's admission: {first:?}"
    );
    let retiring = controlling
        .handle
        .list_members_including_retiring()
        .await
        .into_iter()
        .filter(|member| matches!(member.status, meerkat_mob::MobMemberStatus::Retiring))
        .map(|member| member.agent_identity)
        .collect::<Vec<_>>();
    assert_eq!(
        (
            retiring,
            controlling.handle.placed_retirement_quiesce_for_test()
        ),
        (vec![identity("b2")], Vec::new()),
        "b2 alone is retiring and its quiesce has no outcome"
    );

    let from = scripted.received_command_kinds().len();
    controlling
        .handle
        .destroy()
        .await
        .expect("the second attempt finishes the destroy");
    let second = scripted.received_command_kinds()[from..].to_vec();
    let at = |kind: &str| second.iter().position(|k| k == kind);
    assert_eq!(
        (
            second.iter().filter(|k| *k == "quiesce_member").count(),
            scripted.release_count(),
        ),
        (2, 2),
        "each member's host is asked once and each member is released: {second:?}"
    );
    assert!(
        at("quiesce_member").is_some()
            && at("remove_peer_trust").is_none_or(|removal| at("quiesce_member") < Some(removal)),
        "the first quiesce stands before the first trust removal: {second:?}"
    );
    b2_responder.shutdown();
    c3_responder.shutdown();
    scripted.shutdown();
}
