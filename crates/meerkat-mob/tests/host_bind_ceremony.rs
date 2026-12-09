//! Multi-host mobs phase 2 — §7.2 host bind ceremony, end-to-end at the
//! harness level (design §W4.1 ceremony rows + §W4.3 failure matrix +
//! the §11 mixed-demux row).
//!
//! TDD-first: written against the Lane W0..W3 shapes; compiles once those
//! lanes land. Covers, over the two-hosts-in-one-process fixture family
//! (`tests/support/mod.rs`):
//!   * full bind ceremony: descriptor → `MobHandle::bind_host` → host-side
//!     `MobHostBindingAuthority` accept → capabilities capture →
//!     `CommitHostBind` machine facts → durable records both sides →
//!     descriptor re-mint (token single-use, DEC-P2-4);
//!   * token single-use across mobs (A14 multi-tenant daemon);
//!   * sender-mismatch / address-mismatch observation assembly, wire-round-
//!     tripped (raw doctored payloads; templates comms_drain.rs:6497/:6600);
//!   * the FLAG-2 rebind ladder: idempotent replay ack at the recorded
//!     epoch, StaleSupervisor below it, accept + capability re-declaration
//!     above it, sender guard, NotBound for unbound mobs;
//!   * the consumed-token crash window: exact bound replay authenticates the
//!     recorded supervisor/epoch/generation/sender/address tuple and does not
//!     require a refreshed descriptor after T0 was consumed into T1;
//!   * `revoke_host` clearing machine facts + durable record, and a fresh
//!     re-bind succeeding after revoke;
//!   * mixed demux on one acceptor (host + two member identities): routing
//!     by `to`, per-identity ack signing (the sender-side router
//!     `ack.from == sent_to` check IS the assertion), misaddressed and
//!     registered-then-removed rejects, owner-gated registry mutation;
//!   * controlling-side ceremony failure matrix against a scripted host:
//!     garbled reply / reply peer-id mismatch ⇒ no `CommitHostBind`, live
//!     fail-stop, then cold exact retry; injected bind failure ⇒ bind window
//!     stays open, live retry idempotent (DEC-P2-10).
//!
//! Controlling-side committed facts are asserted through their PUBLIC
//! carriers — `HostBindReport` and the FLAG-3 durable
//! `MobHostAuthorityRecord` (written/deleted only under transition
//! witnesses). MobHandle exposes no public machine-state read; the
//! machine-map↔record/report equalities are pinned in-crate by the W3 rows
//! in `crates/meerkat-mob/src/runtime/tests.rs`.

#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::any::Any;
use std::sync::Arc;
use std::time::Duration;

use meerkat_comms::{HostAcceptorConfig, HostAcceptorIdentityRegistry, spawn_host_acceptor};
use meerkat_core::agent::CommsRuntime as _;
use meerkat_core::comms::TrustedPeerDescriptor;
use meerkat_core::{CommsCommand, HandlingMode, PeerRoute, SendReceipt};
use meerkat_mob::machines::mob_host_binding_authority::{
    MobHostBindingAuthorityAuthority, MobHostBindingAuthorityEffect, MobHostBindingAuthorityInput,
    MobHostBindingAuthorityMutator,
};
use meerkat_mob::runtime::bridge_protocol::{
    BridgeBootstrapToken, BridgeCommand, BridgeEventCursor, BridgeHostRebindPayload,
    BridgeHostRevokePayload, BridgeProtocolVersion, BridgeRejectionCause, BridgeReply,
    MaterializeLaunchMode,
};
use meerkat_mob::runtime::host_actor::{MobHostBindingRecord, MobHostRevocationReceipt};
use meerkat_mob::store::MobHostBindPhaseRecord;
use support::{
    HostFixtureOptions, HostPersistenceAckLossFault, REAL_COMMS_TEST_LOCK, bind_then_materialize,
    create_controlling_mob, descriptor_to_bind_request, member_descriptor_from_ack,
    member_incarnation_from_ack, raw_bind_host_command, raw_host_status_command,
    raw_poll_member_events_command, sample_materialize_payload, sample_portable_member_spec,
    spawn_host_daemon_fixture, spawn_peer_comms_endpoint, spawn_scripted_host_peer,
    supervisor_spec_for_endpoint,
};

const REPLY_TIMEOUT: Duration = Duration::from_secs(10);

#[test]
fn placement_fixture_uses_external_mob_authority_types() {
    fn function_type_id<F: 'static>(_: F) -> std::any::TypeId {
        std::any::TypeId::of::<F>()
    }
    assert_eq!(
        support::mob_authority_type_ids(),
        [
            std::any::TypeId::of::<meerkat_mob::runtime::host_actor::MobHostActorConfig>(),
            std::any::TypeId::of::<meerkat_mob::runtime::host_actor::MobHostActorHandle>(),
            std::any::TypeId::of::<meerkat_mob::runtime::HostBindRequest>(),
            function_type_id(meerkat_mob::runtime::host_actor::spawn_mob_host_actor),
            function_type_id(meerkat_mob::runtime::bridge_protocol::seal_host_bind_bootstrap_proof),
            function_type_id(meerkat_mob::runtime::bridge_protocol::seal_host_bind_bootstrap_proof),
        ],
    );
}

// ===========================================================================
// Full ceremony walk (§11: "full bind ceremony over the two-host fixture")
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn full_bind_ceremony_records_host_facts_and_reminted_descriptor() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = spawn_host_daemon_fixture(HostFixtureOptions {
        live_endpoint: Some("wss://host-b.test.invalid/live".to_string()),
        ..HostFixtureOptions::named("ceremony-host-b")
    })
    .await
    .expect("spawn host daemon fixture");
    let controlling = create_controlling_mob("ceremony-full").await;

    let d0 = fixture.current_descriptor();
    let request = descriptor_to_bind_request(&d0);
    let host_peer_id = request.expected_peer_id.to_string();

    let report = controlling
        .handle
        .bind_host(request)
        .await
        .expect("bind_host ceremony must succeed");
    assert_eq!(
        report.host_id, host_peer_id,
        "the host id is the canonical host peer id from the descriptor identity"
    );

    // Controlling-side capability capture (design §W4.1 capability-capture
    // row). `HostBindReport.capabilities` is the domain projection of the
    // CommitHostBind machine facts; the machine-map↔report equality itself is
    // pinned in-crate (runtime/tests.rs
    // test_bind_host_commits_machine_facts_and_persists_record — MobHandle
    // exposes no public machine-state read).
    assert!(
        report.capabilities.durable_sessions,
        "the daemon's durable-sessions fact must land in the captured capabilities"
    );
    assert!(
        report
            .capabilities
            .resolvable_providers
            .contains("anthropic"),
        "the injected presence-probe set must land in the captured capabilities"
    );
    assert!(
        !report.capabilities.engine_version.is_empty(),
        "engine_version is a mandatory capability fact (R8/§15)"
    );
    assert_eq!(
        report.capabilities.live_endpoint.as_deref(),
        Some("wss://host-b.test.invalid/live"),
        "advertised live endpoint captured as a bind fact (DL5)"
    );

    // Host-side durable record (R8: one row per mob in
    // runtime_mob_host_bindings; the record never contains the token).
    let rows = fixture
        .store
        .list_mob_host_bindings()
        .await
        .expect("list host-side binding rows");
    assert_eq!(rows.len(), 1, "exactly one binding row for the bound mob");
    let (row_mob_id, row_bytes) = &rows[0];
    assert_eq!(row_mob_id, &controlling.mob_id.to_string());
    let row_text = String::from_utf8_lossy(row_bytes);
    assert!(
        !row_text.contains(d0.bootstrap_token.as_str()),
        "the bootstrap token must never be persisted (D3/DEC-P2-4)"
    );

    // Controlling-side durable record (FLAG-3(a): MobHostAuthorityRecord
    // written on CommitHostBind under the transition witness — this is the
    // public carrier of the committed machine host facts).
    let records = controlling
        .storage_metadata
        .list_mob_host_authorities(&controlling.mob_id)
        .await
        .expect("list controlling-side host authority records");
    assert_eq!(
        records.len(),
        1,
        "one MobHostAuthorityRecord per bound host"
    );
    assert_eq!(records[0].host_id, host_peer_id);
    assert_eq!(records[0].bind_phase, MobHostBindPhaseRecord::Bound);
    assert_eq!(
        records[0].authority_epoch, report.epoch,
        "the record carries the supervisor authority epoch offered on BindHost (DEC-P2-9)"
    );
    assert_eq!(
        records[0].endpoint, d0.address,
        "the record carries the descriptor-advertised host endpoint"
    );
    assert!(records[0].capabilities.durable_sessions);
    assert!(
        records[0]
            .capabilities
            .resolvable_providers
            .contains("anthropic")
    );
    assert_eq!(
        records[0].live_endpoint.as_deref(),
        Some("wss://host-b.test.invalid/live")
    );

    // Descriptor re-mint: token consumed on HostBindAccepted, slot rewritten
    // with a fresh token at the same address (DEC-P2-4).
    let d1 = fixture.current_descriptor();
    assert_ne!(
        d1.bootstrap_token, d0.bootstrap_token,
        "the one-time token must be consumed + re-minted on successful bind"
    );
    assert_eq!(d1.address, d0.address);

    fixture.shutdown().await;
}

// ===========================================================================
// Token single-use across mobs (A14: one daemon, many mobs)
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn bootstrap_token_is_single_use_and_reminted_descriptor_binds_second_mob() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = spawn_host_daemon_fixture(HostFixtureOptions::named("single-use-host"))
        .await
        .expect("spawn host daemon fixture");
    let mob_a = create_controlling_mob("single-use-a").await;
    let mob_b = create_controlling_mob("single-use-b").await;

    let d0 = fixture.current_descriptor();
    mob_a
        .handle
        .bind_host(descriptor_to_bind_request(&d0))
        .await
        .expect("first bind consumes the token");

    // REPLAY of the consumed token for a second mob: the host observes
    // token_valid = false on an unbound mob ⇒ InvalidBootstrapToken,
    // wire-round-tripped into the caller's typed error.
    let stale = mob_b
        .handle
        .bind_host(descriptor_to_bind_request(&d0))
        .await
        .expect_err("a consumed bootstrap token must not bind a second mob");
    assert!(
        format!("{stale:?}").contains("InvalidBootstrapToken"),
        "typed cause must surface, got {stale:?}"
    );
    let rows = fixture
        .store
        .list_mob_host_bindings()
        .await
        .expect("list binding rows");
    assert_eq!(rows.len(), 1, "the rejected bind must not persist a row");

    // Fresh re-minted descriptor binds the second mob: the daemon stays
    // bindable without restart (A14), and the controlling machine's bind
    // window retries idempotently after the typed failure (DEC-P2-10).
    let d1 = fixture.current_descriptor();
    assert_ne!(d1.bootstrap_token, d0.bootstrap_token);
    mob_b
        .handle
        .bind_host(descriptor_to_bind_request(&d1))
        .await
        .expect("fresh descriptor binds the second mob");
    let rows = fixture
        .store
        .list_mob_host_bindings()
        .await
        .expect("list binding rows");
    assert_eq!(rows.len(), 2, "one binding row per bound mob (A14)");

    fixture.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn exact_bound_replay_accepts_original_consumed_token_without_descriptor_refresh() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = spawn_host_daemon_fixture(HostFixtureOptions::named("ack-loss-token-host"))
        .await
        .expect("spawn host daemon fixture");
    let supervisor = spawn_peer_comms_endpoint("ack-loss-token-supervisor", true, None).await;
    supervisor.trust(fixture.host_peer_descriptor()).await;

    let d0 = fixture.current_descriptor();
    let bind = raw_bind_host_command(&supervisor, "mob-ack-loss-token", &d0, 1);
    let first = supervisor
        .send_bridge_command_raw(&fixture.host_peer_descriptor(), &bind, REPLY_TIMEOUT)
        .await
        .expect("fresh bind reply");
    assert!(matches!(first, BridgeReply::BindHost(_)));
    let d1 = fixture.current_descriptor();
    assert_ne!(d1.bootstrap_token, d0.bootstrap_token);

    // Simulate loss after the host's durable accept: the controller retries
    // its byte-identical original T0 request, without re-reading D1.
    let replay = supervisor
        .send_bridge_command_raw(&fixture.host_peer_descriptor(), &bind, REPLY_TIMEOUT)
        .await
        .expect("exact consumed-token replay reply");
    assert!(
        matches!(replay, BridgeReply::BindHost(_)),
        "exact recorded authority must replay despite consumed T0, got {replay:?}",
    );
    assert_eq!(
        fixture.current_descriptor().bootstrap_token,
        d1.bootstrap_token,
        "replay must not consume or remint the current token",
    );

    fixture.shutdown().await;
}

// ===========================================================================
// Sender / address mismatch — raw doctored payloads, wire-round-tripped
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn bind_host_rejects_sender_mismatch_without_burning_the_token() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = spawn_host_daemon_fixture(HostFixtureOptions::named("sender-mismatch-host"))
        .await
        .expect("spawn host daemon fixture");
    let probe = spawn_peer_comms_endpoint("sender-mismatch-probe", true, None).await;
    probe.trust(fixture.host_peer_descriptor()).await;

    let d0 = fixture.current_descriptor();
    let mut command = raw_bind_host_command(&probe, "mob-sender-mismatch", &d0, 1);
    // Same display name, different canonical sender: the payload's supervisor
    // identity names a key that is NOT the envelope signer (the
    // `validate_bind_request_rejects_same_display_name_different_canonical_sender`
    // shape transplanted to the host responder).
    if let BridgeCommand::BindHost(payload) = &mut command {
        let victim = meerkat_comms::Keypair::generate();
        payload.supervisor.pubkey = *victim.public_key().as_bytes();
        payload.supervisor.peer_id = victim.public_key().to_peer_id().to_string();
    } else {
        panic!("raw_bind_host_command must build BindHost");
    }
    let reply = probe
        .send_bridge_command_raw(&fixture.host_peer_descriptor(), &command, REPLY_TIMEOUT)
        .await
        .expect("mismatched bind must produce a typed reply, not a drop");
    assert!(
        matches!(
            reply,
            BridgeReply::Rejected {
                cause: BridgeRejectionCause::SenderMismatch,
                ..
            }
        ),
        "expected SenderMismatch, got {reply:?}"
    );
    assert!(
        fixture
            .store
            .list_mob_host_bindings()
            .await
            .expect("list binding rows")
            .is_empty(),
        "a rejected bind must not persist"
    );

    // The reject consumed nothing: the SAME descriptor still binds honestly.
    let honest = raw_bind_host_command(&probe, "mob-sender-mismatch", &d0, 1);
    let reply = probe
        .send_bridge_command_raw(&fixture.host_peer_descriptor(), &honest, REPLY_TIMEOUT)
        .await
        .expect("honest bind reply");
    assert!(
        matches!(reply, BridgeReply::BindHost(_)),
        "honest bind after a reject must succeed (token unburned), got {reply:?}"
    );

    fixture.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn bind_host_rejects_address_mismatch_without_burning_the_token() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = spawn_host_daemon_fixture(HostFixtureOptions::named("address-mismatch-host"))
        .await
        .expect("spawn host daemon fixture");
    let probe = spawn_peer_comms_endpoint("address-mismatch-probe", true, None).await;
    probe.trust(fixture.host_peer_descriptor()).await;

    let d0 = fixture.current_descriptor();
    let mut command = raw_bind_host_command(&probe, "mob-address-mismatch", &d0, 1);
    if let BridgeCommand::BindHost(payload) = &mut command {
        payload.expected_address = "tcp://127.0.0.1:1".to_string();
    } else {
        panic!("raw_bind_host_command must build BindHost");
    }
    let reply = probe
        .send_bridge_command_raw(&fixture.host_peer_descriptor(), &command, REPLY_TIMEOUT)
        .await
        .expect("mismatched bind must produce a typed reply");
    assert!(
        matches!(
            reply,
            BridgeReply::Rejected {
                cause: BridgeRejectionCause::AddressMismatch,
                ..
            }
        ),
        "expected AddressMismatch, got {reply:?}"
    );

    let honest = raw_bind_host_command(&probe, "mob-address-mismatch", &d0, 1);
    let reply = probe
        .send_bridge_command_raw(&fixture.host_peer_descriptor(), &honest, REPLY_TIMEOUT)
        .await
        .expect("honest bind reply");
    assert!(
        matches!(reply, BridgeReply::BindHost(_)),
        "honest bind after a reject must succeed, got {reply:?}"
    );

    fixture.shutdown().await;
}

// ===========================================================================
// FLAG-2 rebind ladder: idempotent replay ack + strict monotonicity
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn rebind_replays_idempotently_at_recorded_epoch_and_advances_strictly() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = spawn_host_daemon_fixture(HostFixtureOptions::named("rebind-ladder-host"))
        .await
        .expect("spawn host daemon fixture");
    let supervisor = spawn_peer_comms_endpoint("rebind-supervisor", true, None).await;
    supervisor.trust(fixture.host_peer_descriptor()).await;

    let mob_id = "mob-rebind-ladder";
    let d0 = fixture.current_descriptor();
    let bind = raw_bind_host_command(&supervisor, mob_id, &d0, 3);
    let reply = supervisor
        .send_bridge_command_raw(&fixture.host_peer_descriptor(), &bind, REPLY_TIMEOUT)
        .await
        .expect("bind reply");
    assert!(matches!(reply, BridgeReply::BindHost(_)), "got {reply:?}");

    let rebind = |epoch: u64, sender: &support::PeerCommsEndpoint, mob: &str| {
        BridgeCommand::RebindHost(BridgeHostRebindPayload {
            supervisor: supervisor_spec_for_endpoint(sender, mob),
            epoch,
            binding_generation: 1,
            protocol_version: BridgeProtocolVersion::V4,
            mob_id: mob.to_string(),
            required_capabilities: Default::default(),
        })
    };

    // FLAG-2(ii): rebind at the RECORDED epoch from the recorded supervisor
    // is an idempotent replay ack — the rotation retry probe can converge.
    let replay = supervisor
        .send_bridge_command_raw(
            &fixture.host_peer_descriptor(),
            &rebind(3, &supervisor, mob_id),
            REPLY_TIMEOUT,
        )
        .await
        .expect("replay rebind reply");
    let BridgeReply::HostRebound(rebound) = &replay else {
        panic!("rebind at the recorded epoch must idempotently ack, got {replay:?}");
    };
    assert!(
        !rebound.capabilities.engine_version.is_empty(),
        "rebind re-declares capabilities (restart truthfulness, §14.5/D5)"
    );

    // Below the recorded epoch: StaleSupervisor.
    let stale = supervisor
        .send_bridge_command_raw(
            &fixture.host_peer_descriptor(),
            &rebind(2, &supervisor, mob_id),
            REPLY_TIMEOUT,
        )
        .await
        .expect("stale rebind reply");
    assert!(
        matches!(
            stale,
            BridgeReply::Rejected {
                cause: BridgeRejectionCause::StaleSupervisor,
                ..
            }
        ),
        "expected StaleSupervisor, got {stale:?}"
    );

    // Strictly higher epoch: accepted.
    let advanced = supervisor
        .send_bridge_command_raw(
            &fixture.host_peer_descriptor(),
            &rebind(4, &supervisor, mob_id),
            REPLY_TIMEOUT,
        )
        .await
        .expect("advancing rebind reply");
    assert!(
        matches!(advanced, BridgeReply::HostRebound(_)),
        "expected HostRebound at the advanced epoch, got {advanced:?}"
    );

    // Sender guard: even a self-consistent attacker payload carries no
    // rotation authority. The proposed next supervisor is data; the envelope
    // must be signed by the host's RECORDED current supervisor.
    let attacker = spawn_peer_comms_endpoint("rebind-attacker", true, None).await;
    attacker.trust(fixture.host_peer_descriptor()).await;
    let hijack = attacker
        .send_bridge_command_raw(
            &fixture.host_peer_descriptor(),
            &rebind(u64::MAX, &attacker, mob_id),
            REPLY_TIMEOUT,
        )
        .await
        .expect("self-consistent attacker receives typed rejection");
    assert!(
        matches!(
            hijack,
            BridgeReply::Rejected {
                cause: BridgeRejectionCause::SenderMismatch,
                ..
            }
        ),
        "self-authorized maximal-epoch takeover must be rejected: {hijack:?}"
    );

    // The hijack advanced nothing: the recorded supervisor still replay-acks
    // at the recorded epoch. (Had the hijack been accepted, epoch 5 would be
    // recorded and this rebind would be StaleSupervisor.)
    let post_hijack = supervisor
        .send_bridge_command_raw(
            &fixture.host_peer_descriptor(),
            &rebind(4, &supervisor, mob_id),
            REPLY_TIMEOUT,
        )
        .await
        .expect("post-hijack replay rebind reply");
    assert!(
        matches!(post_hijack, BridgeReply::HostRebound(_)),
        "the rejected hijack must not advance the recorded binding, got {post_hijack:?}"
    );

    // A real rotation is proposed by the next authority but signed by the
    // recorded current authority. Once committed, the next authority can
    // replay the exact tuple idempotently.
    let rotated = spawn_peer_comms_endpoint("rebind-rotated-supervisor", true, None).await;
    rotated.trust(fixture.host_peer_descriptor()).await;
    let rotate = rebind(5, &rotated, mob_id);
    let rotated_reply = supervisor
        .send_bridge_command_raw(&fixture.host_peer_descriptor(), &rotate, REPLY_TIMEOUT)
        .await
        .expect("old-authority-signed rotation reply");
    assert!(
        matches!(rotated_reply, BridgeReply::HostRebound(_)),
        "recorded current authority must be able to authorize the next: {rotated_reply:?}"
    );
    let rotated_replay = rotated
        .send_bridge_command_raw(&fixture.host_peer_descriptor(), &rotate, REPLY_TIMEOUT)
        .await
        .expect("new-authority exact replay reply");
    assert!(
        matches!(rotated_replay, BridgeReply::HostRebound(_)),
        "new authority must replay its recorded tuple: {rotated_replay:?}"
    );

    // Rebind for a mob this daemon never bound: typed NotBound.
    let unbound = supervisor
        .send_bridge_command_raw(
            &fixture.host_peer_descriptor(),
            &rebind(1, &supervisor, "mob-never-bound"),
            REPLY_TIMEOUT,
        )
        .await
        .expect("unbound rebind reply");
    assert!(
        matches!(
            unbound,
            BridgeReply::Rejected {
                cause: BridgeRejectionCause::NotBound,
                ..
            }
        ),
        "expected NotBound, got {unbound:?}"
    );

    fixture.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn rebind_commit_ack_loss_fail_stops_live_actor_and_restart_recovers_terminal() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = spawn_host_daemon_fixture(HostFixtureOptions {
        persistence_ack_loss: HostPersistenceAckLossFault::Rebind,
        ..HostFixtureOptions::named("rebind-uncertain-terminal-host")
    })
    .await
    .expect("spawn host daemon fixture");
    let current = spawn_peer_comms_endpoint("rebind-uncertain-current", true, None).await;
    let next = spawn_peer_comms_endpoint("rebind-uncertain-next", true, None).await;
    current.trust(fixture.host_peer_descriptor()).await;
    next.trust(fixture.host_peer_descriptor()).await;

    let mob_id = "mob-rebind-uncertain-terminal";
    let bind = raw_bind_host_command(&current, mob_id, &fixture.current_descriptor(), 1);
    assert!(matches!(
        current
            .send_bridge_command_raw(&fixture.host_peer_descriptor(), &bind, REPLY_TIMEOUT)
            .await
            .expect("initial bind reply"),
        BridgeReply::BindHost(_)
    ));

    let rotation = BridgeCommand::RebindHost(BridgeHostRebindPayload {
        supervisor: supervisor_spec_for_endpoint(&next, mob_id),
        epoch: 2,
        binding_generation: 1,
        protocol_version: BridgeProtocolVersion::V4,
        mob_id: mob_id.to_string(),
        required_capabilities: Default::default(),
    });
    assert!(matches!(
        current
            .send_bridge_command_raw(&fixture.host_peer_descriptor(), &rotation, REPLY_TIMEOUT,)
            .await
            .expect("ambiguous rebind reply"),
        BridgeReply::Rejected {
            cause: BridgeRejectionCause::Internal,
            ..
        }
    ));

    let committed = fixture.host_binding_record(mob_id).await;
    assert_eq!(
        committed.supervisor_peer_id,
        next.runtime.public_key().to_peer_id().to_string(),
        "the injected error happens after the exact next authority is durable"
    );
    assert_eq!(committed.epoch, 2);
    assert_eq!(committed.binding_generation, 1);

    let stopped = next
        .send_bridge_command_raw(&fixture.host_peer_descriptor(), &rotation, REPLY_TIMEOUT)
        .await
        .expect("fail-stopped actor reply");
    let BridgeReply::Rejected { cause, reason } = stopped else {
        panic!("uncertain durable terminal must reject later commands, got {stopped:?}");
    };
    assert_eq!(cause, BridgeRejectionCause::Internal);
    assert!(
        reason.contains("fail-stopped") && reason.contains("restart required"),
        "sticky rejection must identify the restart boundary: {reason}"
    );

    let fixture = fixture.restart().await;
    next.trust(fixture.host_peer_descriptor()).await;
    assert!(matches!(
        next.send_bridge_command_raw(&fixture.host_peer_descriptor(), &rotation, REPLY_TIMEOUT,)
            .await
            .expect("post-restart exact rebind replay"),
        BridgeReply::HostRebound(_)
    ));

    fixture.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn rebind_same_supervisor_identity_replaces_stale_address() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = spawn_host_daemon_fixture(
        HostFixtureOptions::named("rebind-address-host").with_member_build(),
    )
    .await
    .expect("spawn host daemon fixture");
    let keypair = meerkat_comms::Keypair::generate();
    let original =
        spawn_peer_comms_endpoint("rebind-address-supervisor", true, Some(keypair.clone())).await;
    original.trust(fixture.host_peer_descriptor()).await;
    let mob_id = "mob-rebind-address-refresh";
    let bind = raw_bind_host_command(&original, mob_id, &fixture.current_descriptor(), 7);
    assert!(matches!(
        original
            .send_bridge_command_raw(&fixture.host_peer_descriptor(), &bind, REPLY_TIMEOUT)
            .await
            .expect("initial bind reply"),
        BridgeReply::BindHost(_)
    ));
    let old_address = original.self_descriptor().address.to_string();
    let materialize = sample_materialize_payload(
        &original,
        7,
        sample_portable_member_spec(mob_id, "address-member", "worker"),
        1,
        1,
        MaterializeLaunchMode::Fresh {},
    );
    let materialized = original
        .send_bridge_command_raw(
            &fixture.host_peer_descriptor(),
            &BridgeCommand::MaterializeMember(materialize),
            REPLY_TIMEOUT,
        )
        .await
        .expect("materialize member before rebind");
    let BridgeReply::MemberMaterialized(materialized) = materialized else {
        panic!("expected materialized member")
    };

    // The predecessor is finished as a controller, so it RELEASES the
    // participant name it published. A live route is never taken over - not
    // even by this same authority key - and succession is admitted only on
    // evidence, so the release is the evidence. In deployment the successor is
    // a fresh process with an empty registry and nothing to release; this is
    // the in-process stand-in for that process exiting.
    //
    // ONLY the inproc route goes. The TCP listener below stays bound, so port 0
    // cannot be recycled and the stale address stays reachable - which is what
    // gives the new-address assertions their teeth.
    assert!(
        original.runtime.retire_inproc_route(),
        "the predecessor must still own the live generation it is releasing"
    );

    // Keep the old listener alive so port-0 cannot be recycled: the second
    // endpoint has the same signing identity/PeerId and a provably new route.
    let restarted =
        spawn_peer_comms_endpoint("rebind-address-supervisor", true, Some(keypair)).await;
    restarted.trust(fixture.host_peer_descriptor()).await;
    let new_descriptor = restarted.self_descriptor();
    assert_ne!(new_descriptor.address.to_string(), old_address);
    let rebind = BridgeCommand::RebindHost(BridgeHostRebindPayload {
        supervisor: supervisor_spec_for_endpoint(&restarted, mob_id),
        epoch: 8,
        binding_generation: 1,
        protocol_version: BridgeProtocolVersion::V4,
        mob_id: mob_id.to_string(),
        required_capabilities: Default::default(),
    });
    let rebind_reply = restarted
        .send_bridge_command_raw(&fixture.host_peer_descriptor(), &rebind, REPLY_TIMEOUT)
        .await
        .expect("same-identity address-refresh rebind reply");
    assert!(
        matches!(rebind_reply, BridgeReply::HostRebound(_)),
        "expected HostRebound for the same supervisor identity at its new address, got {rebind_reply:?}"
    );

    let peer_id = new_descriptor.peer_id.to_string();
    let matching = fixture
        .runtime
        .trusted_peers_shared()
        .entries()
        .into_iter()
        .filter(|peer| peer.peer_id.to_string() == peer_id)
        .collect::<Vec<_>>();
    assert_eq!(
        matching.len(),
        1,
        "host must project one endpoint per peer id"
    );
    assert_eq!(
        matching[0].address.to_string(),
        new_descriptor.address.to_string(),
        "host trust must move to the restarted controller's new address"
    );
    assert_ne!(matching[0].address.to_string(), old_address);

    let stored = fixture.host_binding_record(mob_id).await;
    assert_eq!(
        stored.materialized["address-member"].supervisor_address,
        new_descriptor.address.to_string(),
        "accepted rebind must durably refresh every materialized revival row"
    );

    // The already-live member must accept the new epoch/route before the host
    // ACKs rebind; durable refresh alone would leave it pinned to epoch 7.
    let member = member_descriptor_from_ack("address-member", &materialized);
    restarted.trust(member.clone()).await;
    let poll = raw_poll_member_events_command(
        &restarted,
        mob_id,
        8,
        member_incarnation_from_ack(&fixture, mob_id, "address-member", &materialized, 1, 1, 1),
        BridgeEventCursor::Tail,
        Some(1),
        Some(0),
    );
    assert!(matches!(
        restarted
            .send_bridge_command_raw(&member, &poll, REPLY_TIMEOUT)
            .await
            .expect("live member accepts refreshed supervisor"),
        BridgeReply::MemberEventsPage(_)
    ));

    // Exact replay from the refreshed endpoint proves responses route over
    // the replacement trust row rather than the stale address.
    assert!(matches!(
        restarted
            .send_bridge_command_raw(&fixture.host_peer_descriptor(), &rebind, REPLY_TIMEOUT)
            .await
            .expect("refreshed endpoint replay reply"),
        BridgeReply::HostRebound(_)
    ));

    // Restart boot revival combines binding key/epoch with the endpoint in
    // each materialized row. The refreshed controller must still receive the
    // member reply after zero-traffic revival.
    let fixture = fixture.restart().await;
    restarted.trust(fixture.host_peer_descriptor()).await;
    let status = restarted
        .send_bridge_command_raw(
            &fixture.host_peer_descriptor(),
            &raw_host_status_command(&restarted, mob_id, 8),
            REPLY_TIMEOUT,
        )
        .await
        .expect("host serves status after address-refresh revival");
    let BridgeReply::HostStatus(status) = status else {
        panic!("expected HostStatus serving barrier after address-refresh revival")
    };
    assert!(
        status
            .members
            .iter()
            .any(|member| { member.agent_identity == "address-member" && member.healthy }),
        "serving barrier must report the address-refresh member healthy: {status:?}",
    );
    assert!(matches!(
        restarted
            .send_bridge_command_raw(&member, &poll, REPLY_TIMEOUT)
            .await
            .expect("revived member routes to refreshed supervisor endpoint"),
        BridgeReply::MemberEventsPage(_)
    ));

    fixture.shutdown().await;
}

// ===========================================================================
// DSL-level consumed-token crash-window pin.
// ===========================================================================

#[test]
fn consumed_token_exact_bind_replay_is_accepted_from_recorded_authority() {
    let mut authority = MobHostBindingAuthorityAuthority::new();
    let bind = |token_valid: bool| MobHostBindingAuthorityInput::ResolveHostBind {
        mob_id: meerkat_mob::machines::mob_host_binding_authority::MobId("mob-1".to_string()),
        supervisor_peer_id: meerkat_mob::machines::mob_host_binding_authority::PeerId(
            "supervisor-a".to_string(),
        ),
        supervisor_signing_key: meerkat_mob::machines::mob_host_binding_authority::PeerSigningKey(
            [1; 32],
        ),
        epoch: 3,
        binding_generation: 1,
        sender_matches_supervisor: true,
        address_matches: true,
        token_valid,
    };

    let accepted = MobHostBindingAuthorityMutator::apply(&mut authority, bind(true))
        .expect("fresh bind fires");
    assert!(matches!(
        accepted.effects().first(),
        Some(MobHostBindingAuthorityEffect::HostBindAccepted { .. })
    ));

    // Retry of the SAME tuple after the shell consumed + re-minted the token:
    // T0 is no longer valid for fresh admission, but the already-recorded
    // authority tuple authenticates exact replay.
    let stale_token_retry = MobHostBindingAuthorityMutator::apply(&mut authority, bind(false))
        .expect("bound-state retry fires replay transition");
    assert!(matches!(
        stale_token_retry.effects().first(),
        Some(MobHostBindingAuthorityEffect::HostBindAccepted {
            epoch: 3,
            binding_generation: 1,
            ..
        })
    ));

    // The same tuple WITH a valid current token converges as a replay accept.
    let replay = MobHostBindingAuthorityMutator::apply(&mut authority, bind(true))
        .expect("valid-token replay fires");
    assert!(matches!(
        replay.effects().first(),
        Some(MobHostBindingAuthorityEffect::HostBindAccepted { epoch: 3, .. })
    ));
    assert_eq!(
        authority.state().supervisor_epochs.get(
            &meerkat_mob::machines::mob_host_binding_authority::MobId("mob-1".to_string())
        ),
        Some(&3),
        "replay must not mutate the recorded binding"
    );
}

// ===========================================================================
// RevokeHost clears facts; a fresh descriptor re-binds (§W4.3)
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn revoke_host_clears_machine_facts_and_fresh_descriptor_rebinds() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = spawn_host_daemon_fixture(HostFixtureOptions::named("revoke-host"))
        .await
        .expect("spawn host daemon fixture");
    let controlling = create_controlling_mob("revoke-ceremony").await;

    let d0 = fixture.current_descriptor();
    let report = controlling
        .handle
        .bind_host(descriptor_to_bind_request(&d0))
        .await
        .expect("bind");
    let bound_epoch = fixture
        .host_binding_record(controlling.mob_id.as_str())
        .await
        .epoch;

    // RevokeHost clears the machine host facts fail-closed on the HostRevoked
    // mirror, and the deletion witness minted from that transition deletes
    // the durable record — the record deletion below can only happen if the
    // machine facts were cleared (the per-map clearing itself is pinned
    // in-crate: runtime/tests.rs
    // test_revoke_host_clears_machine_facts_and_deletes_record).
    controlling
        .handle
        .revoke_host(&report.host_id)
        .await
        .expect("revoke_host");
    assert!(
        controlling
            .storage_metadata
            .list_mob_host_authorities(&controlling.mob_id)
            .await
            .expect("host authority records after revoke")
            .is_empty(),
        "RevokeHost must delete the durable MobHostAuthorityRecord (FLAG-3)"
    );
    assert!(
        fixture
            .store
            .list_mob_host_bindings()
            .await
            .expect("host bindings after revoke")
            .is_empty(),
        "controller acknowledgement is gated on the host deleting its active binding"
    );
    let receipt: MobHostRevocationReceipt = serde_json::from_slice(
        &fixture
            .store
            .load_mob_host_revocation(controlling.mob_id.as_str())
            .await
            .expect("load host revoke receipt")
            .expect("host revoke receipt present"),
    )
    .expect("decode host revoke receipt");
    assert_eq!(receipt.epoch, bound_epoch);

    // Re-bind after revoke with the CURRENT (fresh, unconsumed) descriptor:
    // the host has no active binding and atomically clears the old revoke
    // receipt while installing the replacement binding.
    let d1 = fixture.current_descriptor();
    let report2 = controlling
        .handle
        .bind_host(descriptor_to_bind_request(&d1))
        .await
        .expect("re-bind after revoke with a fresh descriptor");
    assert_eq!(report2.host_id, report.host_id);
    let records = controlling
        .storage_metadata
        .list_mob_host_authorities(&controlling.mob_id)
        .await
        .expect("host authority records after re-bind");
    assert_eq!(records.len(), 1, "the re-bind re-records the host facts");
    assert_eq!(records[0].host_id, report.host_id);
    assert_eq!(records[0].bind_phase, MobHostBindPhaseRecord::Bound);
    assert!(
        fixture
            .store
            .load_mob_host_revocation(controlling.mob_id.as_str())
            .await
            .expect("load receipt after replacement bind")
            .is_none(),
        "a fresh bind must supersede and clear the old revoke receipt"
    );

    fixture.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn revoke_commit_ack_loss_fail_stops_live_actor_and_restart_recovers_receipt() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = spawn_host_daemon_fixture(HostFixtureOptions {
        persistence_ack_loss: HostPersistenceAckLossFault::Revoke,
        ..HostFixtureOptions::named("revoke-uncertain-terminal-host")
    })
    .await
    .expect("spawn host daemon fixture");
    let supervisor = spawn_peer_comms_endpoint("revoke-uncertain-supervisor", true, None).await;
    supervisor.trust(fixture.host_peer_descriptor()).await;

    let mob_id = "mob-revoke-uncertain-terminal";
    let epoch = 4;
    let bind = raw_bind_host_command(&supervisor, mob_id, &fixture.current_descriptor(), epoch);
    assert!(matches!(
        supervisor
            .send_bridge_command_raw(&fixture.host_peer_descriptor(), &bind, REPLY_TIMEOUT)
            .await
            .expect("initial bind reply"),
        BridgeReply::BindHost(_)
    ));

    let revoke = BridgeCommand::RevokeHost(BridgeHostRevokePayload {
        supervisor: supervisor_spec_for_endpoint(&supervisor, mob_id),
        epoch,
        binding_generation: 1,
        protocol_version: BridgeProtocolVersion::V4,
        mob_id: mob_id.to_string(),
    });
    assert!(matches!(
        supervisor
            .send_bridge_command_raw(&fixture.host_peer_descriptor(), &revoke, REPLY_TIMEOUT)
            .await
            .expect("ambiguous revoke reply"),
        BridgeReply::Rejected {
            cause: BridgeRejectionCause::Internal,
            ..
        }
    ));
    assert!(
        fixture
            .store
            .load_mob_host_binding(mob_id)
            .await
            .expect("load active binding after ambiguous revoke")
            .is_none(),
        "the active row was already atomically removed"
    );
    assert!(
        fixture
            .store
            .load_mob_host_revocation(mob_id)
            .await
            .expect("load receipt after ambiguous revoke")
            .is_some(),
        "the exact revoke receipt was already committed"
    );

    let stopped = supervisor
        .send_bridge_command_raw(&fixture.host_peer_descriptor(), &revoke, REPLY_TIMEOUT)
        .await
        .expect("fail-stopped actor reply");
    let BridgeReply::Rejected { cause, reason } = stopped else {
        panic!("uncertain durable terminal must reject later commands, got {stopped:?}");
    };
    assert_eq!(cause, BridgeRejectionCause::Internal);
    assert!(
        reason.contains("fail-stopped") && reason.contains("restart required"),
        "sticky rejection must identify the restart boundary: {reason}"
    );

    let fixture = fixture.restart().await;
    supervisor.trust(fixture.host_peer_descriptor()).await;
    let replay = supervisor
        .send_bridge_command_raw(&fixture.host_peer_descriptor(), &revoke, REPLY_TIMEOUT)
        .await
        .expect("post-restart exact revoke replay");
    let BridgeReply::HostRevoked(receipt) = replay else {
        panic!("restart must recover and replay the durable receipt, got {replay:?}");
    };
    assert_eq!(receipt.mob_id, mob_id);
    assert_eq!(receipt.epoch, epoch);
    assert_eq!(receipt.binding_generation, 1);

    fixture.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn revoke_receipt_replays_after_restart_and_old_authority_cannot_cross_replacement_bind() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = spawn_host_daemon_fixture(HostFixtureOptions::named("revoke-replay-host"))
        .await
        .expect("spawn host daemon fixture");
    let old = spawn_peer_comms_endpoint("revoke-old-supervisor", true, None).await;
    old.trust(fixture.host_peer_descriptor()).await;
    let mob_id = "mob-revoke-replay";
    let epoch = 7;
    let bind = raw_bind_host_command(&old, mob_id, &fixture.current_descriptor(), epoch);
    assert!(matches!(
        old.send_bridge_command_raw(&fixture.host_peer_descriptor(), &bind, REPLY_TIMEOUT)
            .await
            .expect("raw bind reply"),
        BridgeReply::BindHost(_)
    ));

    let old_revoke = BridgeCommand::RevokeHost(BridgeHostRevokePayload {
        supervisor: supervisor_spec_for_endpoint(&old, mob_id),
        epoch,
        binding_generation: 1,
        protocol_version: BridgeProtocolVersion::V4,
        mob_id: mob_id.to_string(),
    });
    let assert_revoked = |reply: BridgeReply| match reply {
        BridgeReply::HostRevoked(response) => {
            assert_eq!(response.mob_id, mob_id);
            assert_eq!(response.epoch, epoch);
        }
        other => panic!("expected durable HostRevoked receipt, got {other:?}"),
    };
    assert_revoked(
        old.send_bridge_command_raw(&fixture.host_peer_descriptor(), &old_revoke, REPLY_TIMEOUT)
            .await
            .expect("initial revoke reply"),
    );
    assert!(
        fixture
            .store
            .load_mob_host_binding(mob_id)
            .await
            .expect("load binding after revoke")
            .is_none()
    );
    assert!(
        fixture
            .store
            .load_mob_host_revocation(mob_id)
            .await
            .expect("load receipt after revoke")
            .is_some()
    );

    // Simulate reply loss by discarding the first acknowledgement: the exact
    // authenticated retry replays the durable receipt without a live binding.
    assert_revoked(
        old.send_bridge_command_raw(&fixture.host_peer_descriptor(), &old_revoke, REPLY_TIMEOUT)
            .await
            .expect("same-process exact revoke retry"),
    );

    let fixture = fixture.restart().await;
    old.trust(fixture.host_peer_descriptor()).await;
    assert!(
        fixture.host_binding_records().await.is_empty(),
        "boot recovery must not revive a revoked binding"
    );
    assert_revoked(
        old.send_bridge_command_raw(&fixture.host_peer_descriptor(), &old_revoke, REPLY_TIMEOUT)
            .await
            .expect("post-restart exact revoke retry"),
    );
    assert!(matches!(
        old.send_bridge_command_raw(
            &fixture.host_peer_descriptor(),
            &raw_host_status_command(&old, mob_id, epoch),
            REPLY_TIMEOUT,
        )
        .await
        .expect("post-restart status reply"),
        BridgeReply::Rejected {
            cause: BridgeRejectionCause::NotBound,
            ..
        }
    ));

    // A new controller authority may freshly bind the same mob. Its bind
    // atomically supersedes the old receipt; a delayed old-key revoke cannot
    // cross that replacement boundary.
    let replacement = spawn_peer_comms_endpoint("revoke-replacement-supervisor", true, None).await;
    replacement.trust(fixture.host_peer_descriptor()).await;
    let replacement_epoch = 8;
    let replacement_bind = support::raw_bind_host_command_for_generation(
        &replacement,
        mob_id,
        &fixture.current_descriptor(),
        replacement_epoch,
        2,
    );
    assert!(matches!(
        replacement
            .send_bridge_command_raw(
                &fixture.host_peer_descriptor(),
                &replacement_bind,
                REPLY_TIMEOUT,
            )
            .await
            .expect("replacement bind reply"),
        BridgeReply::BindHost(_)
    ));
    assert!(
        fixture
            .store
            .load_mob_host_revocation(mob_id)
            .await
            .expect("load superseded receipt")
            .is_none()
    );
    assert!(matches!(
        old.send_bridge_command_raw(&fixture.host_peer_descriptor(), &old_revoke, REPLY_TIMEOUT,)
            .await
            .expect("delayed old revoke reply"),
        BridgeReply::Rejected {
            cause: BridgeRejectionCause::SenderMismatch,
            ..
        }
    ));
    let active = fixture.host_binding_record(mob_id).await;
    assert_eq!(
        active.supervisor_peer_id,
        replacement.runtime.public_key().to_peer_id().to_string()
    );
    assert_eq!(active.epoch, replacement_epoch);
    assert_eq!(active.binding_generation, 2);

    fixture.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn revoke_cleanup_failure_keeps_binding_and_emits_no_receipt_then_retry_converges() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = spawn_host_daemon_fixture(
        HostFixtureOptions::named("revoke-cleanup-failure-host").with_member_build(),
    )
    .await
    .expect("spawn member-build host daemon fixture");
    let supervisor = spawn_peer_comms_endpoint("revoke-cleanup-supervisor", true, None).await;
    supervisor.trust(fixture.host_peer_descriptor()).await;
    let mob_id = "mob-revoke-cleanup-failure";
    let materialized = bind_then_materialize(&supervisor, &fixture, mob_id, "cleanup-worker").await;

    // Corrupt the durable cleanup address through the raw store seam. The
    // host must reject before its first teardown effect, leaving the active
    // binding as the retry anchor and installing no terminal receipt.
    let original_bytes = fixture
        .store
        .load_mob_host_binding(mob_id)
        .await
        .expect("load original binding")
        .expect("original binding present");
    let mut corrupt: MobHostBindingRecord =
        serde_json::from_slice(&original_bytes).expect("decode original binding");
    corrupt
        .materialized
        .get_mut("cleanup-worker")
        .expect("materialized row")
        .session_id = "not-a-session-id".to_string();
    let corrupt_bytes = serde_json::to_vec(&corrupt).expect("encode corrupt binding");
    assert!(
        fixture
            .store
            .compare_and_put_mob_host_binding(mob_id, &original_bytes, &corrupt_bytes)
            .await
            .expect("install corrupt cleanup row")
    );

    let revoke = BridgeCommand::RevokeHost(BridgeHostRevokePayload {
        supervisor: supervisor_spec_for_endpoint(&supervisor, mob_id),
        epoch: 1,
        binding_generation: 1,
        protocol_version: BridgeProtocolVersion::V4,
        mob_id: mob_id.to_string(),
    });
    assert!(matches!(
        supervisor
            .send_bridge_command_raw(&fixture.host_peer_descriptor(), &revoke, REPLY_TIMEOUT)
            .await
            .expect("failed cleanup revoke reply"),
        BridgeReply::Rejected {
            cause: BridgeRejectionCause::Internal,
            ..
        }
    ));
    assert_eq!(
        fixture
            .store
            .load_mob_host_binding(mob_id)
            .await
            .expect("binding after cleanup failure"),
        Some(corrupt_bytes.clone()),
        "cleanup failure must retain the exact active binding retry anchor"
    );
    assert!(
        fixture
            .store
            .load_mob_host_revocation(mob_id)
            .await
            .expect("receipt after cleanup failure")
            .is_none(),
        "cleanup failure must never mint a terminal receipt"
    );
    assert!(
        fixture
            .member_session_exists(&materialized.session_id)
            .await,
        "prevalidation failure must happen before member teardown"
    );

    assert!(
        fixture
            .store
            .compare_and_put_mob_host_binding(mob_id, &corrupt_bytes, &original_bytes)
            .await
            .expect("repair cleanup row")
    );
    let retry = supervisor
        .send_bridge_command_raw(&fixture.host_peer_descriptor(), &revoke, REPLY_TIMEOUT)
        .await
        .expect("repaired revoke retry");
    let BridgeReply::HostRevoked(receipt) = retry else {
        panic!("repaired revoke must converge, got {retry:?}");
    };
    assert_eq!(receipt.released_members, vec!["cleanup-worker"]);
    assert!(
        fixture
            .store
            .load_mob_host_binding(mob_id)
            .await
            .expect("binding after repaired revoke")
            .is_none()
    );
    assert!(
        fixture
            .store
            .load_mob_host_revocation(mob_id)
            .await
            .expect("receipt after repaired revoke")
            .is_some()
    );
    assert!(
        !fixture
            .member_session_exists(&materialized.session_id)
            .await,
        "successful retry must dispose the materialized member"
    );

    fixture.shutdown().await;
}

// ===========================================================================
// Mixed demux on one acceptor (§11 demux rows at the harness level)
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn mixed_demux_routes_by_to_with_per_identity_acks_and_typed_rejects() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;

    // The test owns the registry (the daemon drives this same seam through
    // MobHostActor; phase 3 adds member registration from materialization
    // transitions — the API and owner gate exist NOW).
    let registry = Arc::new(HostAcceptorIdentityRegistry::new());
    let owner: Arc<dyn Any + Send + Sync> = Arc::new(());
    registry
        .install_owner(Arc::clone(&owner))
        .expect("install registry owner");

    // Host identity + two member identities behind ONE acceptor.
    let mut identities = Vec::new();
    for name in ["demux-host", "demux-member-a", "demux-member-b"] {
        let keypair = meerkat_comms::Keypair::generate();
        let secret = keypair.secret_bytes();
        let endpoint = spawn_peer_comms_endpoint(name, false, Some(keypair)).await;
        registry
            .register_identity(
                &owner,
                endpoint.runtime.public_key(),
                Arc::new(meerkat_comms::Keypair::from_secret(secret)),
                endpoint
                    .runtime
                    .tool_material()
                    .router()
                    .inbox_sender()
                    .clone(),
            )
            .expect("register identity");
        identities.push(endpoint);
    }
    let acceptor = spawn_host_acceptor(HostAcceptorConfig {
        listen_tcp: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
        advertise_address: None,
        registry: Arc::clone(&registry),
        pairing: None,
        bounds: meerkat_comms::HostAcceptorBounds::default(),
    })
    .await
    .expect("spawn acceptor");
    let acceptor_address = format!("tcp://{}", acceptor.local_addr());

    let sender = spawn_peer_comms_endpoint("demux-sender", true, None).await;
    let mut targets = Vec::new();
    for endpoint in &identities {
        let descriptor = TrustedPeerDescriptor::unsigned_with_pubkey(
            endpoint.runtime.participant_name(),
            endpoint.runtime.public_key().to_peer_id().to_string(),
            *endpoint.runtime.public_key().as_bytes(),
            acceptor_address.clone(),
        )
        .expect("target descriptor at the acceptor address");
        sender.trust(descriptor.clone()).await;
        // Inbound admission on each registered identity uses ITS OWN
        // trusted-peers view (per-member classification survives demux).
        endpoint.trust(sender.self_descriptor()).await;
        targets.push(descriptor);
    }

    // Route by `to`: each identity receives exactly its own message, and the
    // ack is signed by THAT identity's keypair — the sender's router accepts
    // an ack only if `ack.from == sent_to`, so an Ok receipt IS the
    // per-identity ack-signing assertion.
    for (index, (endpoint, descriptor)) in identities.iter().zip(&targets).enumerate() {
        let body = format!("demux-hello-{index}");
        let receipt = sender
            .runtime
            .send(CommsCommand::PeerMessage {
                content_taint: None,
                to: PeerRoute::with_display_name(descriptor.peer_id, descriptor.name.clone()),
                body: body.clone(),
                blocks: None,
                handling_mode: HandlingMode::Queue,
                objective_id: None,
                in_reply_to: None,
            })
            .await
            .expect("demuxed send must be acked by the addressed identity");
        assert!(
            matches!(receipt, SendReceipt::PeerMessageSent { .. }),
            "unexpected receipt: {receipt:?}"
        );
        endpoint
            .wait_for_message_body(&body, REPLY_TIMEOUT)
            .await
            .expect("addressed identity receives its message");
        // No cross-delivery: the other identities never see this body.
        for (other_index, other) in identities.iter().enumerate() {
            if other_index != index {
                assert!(
                    other
                        .drain_message_bodies()
                        .await
                        .iter()
                        .all(|delivered| delivered != &body),
                    "identity {other_index} must not receive a message addressed to {index}"
                );
            }
        }
    }

    // Misaddressed: an envelope for a key never registered on this acceptor
    // is rejected without an ack — the sender sees the peer as offline.
    let stranger = meerkat_comms::Keypair::generate();
    let misaddressed = TrustedPeerDescriptor::unsigned_with_pubkey(
        "demux-stranger",
        stranger.public_key().to_peer_id().to_string(),
        *stranger.public_key().as_bytes(),
        acceptor_address.clone(),
    )
    .expect("stranger descriptor");
    sender.trust(misaddressed.clone()).await;
    let refused = sender
        .runtime
        .send(CommsCommand::PeerMessage {
            content_taint: None,
            to: PeerRoute::with_display_name(misaddressed.peer_id, misaddressed.name.clone()),
            body: "never-delivered".to_string(),
            blocks: None,
            handling_mode: HandlingMode::Queue,
            objective_id: None,
            in_reply_to: None,
        })
        .await;
    assert!(
        refused.is_err(),
        "a misaddressed envelope must not be acked: {refused:?}"
    );

    // Owner gate: removal under a foreign owner token fails and mutates
    // nothing; the identity stays deliverable.
    let foreign_owner: Arc<dyn Any + Send + Sync> = Arc::new(());
    let member_b = &identities[2];
    let member_b_key = member_b.runtime.public_key();
    assert!(
        registry
            .remove_identity(&foreign_owner, &member_b_key)
            .is_err(),
        "a foreign owner must not mutate the registry"
    );
    let receipt = sender
        .runtime
        .send(CommsCommand::PeerMessage {
            content_taint: None,
            to: PeerRoute::with_display_name(targets[2].peer_id, targets[2].name.clone()),
            body: "still-registered".to_string(),
            blocks: None,
            handling_mode: HandlingMode::Queue,
            objective_id: None,
            in_reply_to: None,
        })
        .await
        .expect("identity still registered after refused removal");
    assert!(matches!(receipt, SendReceipt::PeerMessageSent { .. }));
    member_b
        .wait_for_message_body("still-registered", REPLY_TIMEOUT)
        .await
        .expect("member-b delivery after refused removal");

    // Registered-then-removed (distinct from never-registered): same typed
    // reject surface, sender sees offline.
    assert!(
        registry
            .remove_identity(&owner, &member_b_key)
            .expect("owner-gated removal succeeds"),
        "removal under the installed owner must report the identity removed"
    );
    let after_removal = sender
        .runtime
        .send(CommsCommand::PeerMessage {
            content_taint: None,
            to: PeerRoute::with_display_name(targets[2].peer_id, targets[2].name.clone()),
            body: "after-removal".to_string(),
            blocks: None,
            handling_mode: HandlingMode::Queue,
            objective_id: None,
            in_reply_to: None,
        })
        .await;
    assert!(
        after_removal.is_err(),
        "a removed identity must reject like an unregistered one: {after_removal:?}"
    );

    acceptor.shutdown().await;
}

// ===========================================================================
// Controlling-side ceremony failure matrix (§W4.3) against a scripted host
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn bind_host_garbled_reply_fail_stops_until_cold_retry_converges() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("garble-host").await;
    let controlling = create_controlling_mob("garble-ceremony").await;
    let host_peer_id = scripted
        .descriptor
        .identity
        .resolve()
        .expect("scripted identity")
        .peer_id
        .to_string();

    scripted.garble_next_bind_reply();
    let error = controlling
        .handle
        .bind_host(descriptor_to_bind_request(&scripted.descriptor))
        .await
        .expect_err("a garbled reply must fail the ceremony typed");
    assert!(
        !format!("{error:?}").is_empty(),
        "decode failure must be a typed error"
    );

    // No commit happened: no durable record exists (records are written only
    // under a CommitHostBind transition witness). The post-send result is
    // nevertheless ambiguous, so the live actor retains Requested/trust and
    // fail-stops; only cold exact replay may continue.
    assert!(
        controlling
            .storage_metadata
            .list_mob_host_authorities(&controlling.mob_id)
            .await
            .expect("records after garbled reply")
            .is_empty()
    );

    let live_retry = controlling
        .handle
        .bind_host(descriptor_to_bind_request(&scripted.descriptor))
        .await
        .expect_err("post-send ambiguity must close the live actor");
    assert!(matches!(
        live_retry,
        meerkat_mob::MobError::ActorCommandChannelClosed
            | meerkat_mob::MobError::ActorReplyChannelClosed
    ));
    assert_eq!(
        scripted.bind_count(),
        1,
        "fail-stop forbids a same-process second BindHost"
    );

    // Fault cleared: cold replay reconstructs the Requested window and the
    // exact retry converges (DEC-P2-10).
    let controlling = controlling.restart_after_actor_fail_stop().await;
    let report = controlling
        .handle
        .bind_host(descriptor_to_bind_request(&scripted.descriptor))
        .await
        .expect("cold retry after cleared fault succeeds");
    assert_eq!(report.host_id, host_peer_id);
    assert_eq!(scripted.bind_count(), 2);

    scripted.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn recovered_started_rejection_cannot_abort_prior_uncertain_send_or_unblock_destroy() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("recovered-started-reject-host").await;
    let controlling = create_controlling_mob("recovered-started-reject").await;

    // The host serves the original T0 bind, but its terminal is garbled. The
    // durable controller truth is Started-only: the original send may still
    // have taken effect even after this process disappears.
    scripted.garble_next_bind_reply();
    controlling
        .handle
        .bind_host(descriptor_to_bind_request(&scripted.descriptor))
        .await
        .expect_err("ambiguous original bind must fail-stop");
    let controlling = controlling.restart_after_actor_fail_stop().await;

    // A retry presents a different token and receives a provably pre-write
    // rejection for THIS retry. It cannot retroactively prove the earlier T0
    // send had no effect, so the recovered Started anchor must stay open.
    let mut wrong_token = descriptor_to_bind_request(&scripted.descriptor);
    wrong_token.bootstrap_token = Some(BridgeBootstrapToken::from("different-retry-token"));
    controlling
        .handle
        .bind_host(wrong_token)
        .await
        .expect_err("recovered Started rejection remains quarantined");
    let controlling = controlling.restart_after_actor_fail_stop().await;

    let destroy = controlling.handle.destroy().await;
    let error = destroy.expect_err("unfinished original send must block destroy");
    assert!(
        matches!(&error, meerkat_mob::MobDestroyError::Mob(_))
            && format!("{error:?}").contains("unfinished"),
        "unfinished host-bind authority must block destroy with a typed mob error, got: {error:?}",
    );

    // The original exact request remains the only convergence path; once it
    // ACKs canonically the controller can confirm and complete the anchor.
    controlling
        .handle
        .bind_host(descriptor_to_bind_request(&scripted.descriptor))
        .await
        .expect("original exact bind request converges the retained anchor");

    scripted.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn bind_host_reply_peer_id_mismatch_never_commits() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("peer-id-mismatch-host").await;
    let controlling = create_controlling_mob("peer-id-mismatch").await;

    scripted.override_next_bind_peer_id("peer-somebody-else");
    let error = controlling
        .handle
        .bind_host(descriptor_to_bind_request(&scripted.descriptor))
        .await
        .expect_err("a reply naming an unexpected host identity must never commit");
    assert!(
        !format!("{error:?}").is_empty(),
        "canonical-identity mismatch must be a typed error"
    );
    assert_eq!(
        scripted.bind_count(),
        1,
        "the scripted host served the bind; the CONTROLLING side refused the commit"
    );

    // No CommitHostBind may fire on an identity-mismatched reply: the durable
    // record is written only under a CommitHostBind transition witness, so
    // its absence pins the missing commit (the machine-map absence itself is
    // pinned in-crate: runtime/tests.rs
    // test_bind_host_reply_identity_mismatch_quarantines_and_fail_stops).
    assert!(
        controlling
            .storage_metadata
            .list_mob_host_authorities(&controlling.mob_id)
            .await
            .expect("records after identity mismatch")
            .is_empty()
    );

    let live_retry = controlling
        .handle
        .bind_host(descriptor_to_bind_request(&scripted.descriptor))
        .await
        .expect_err("identity mismatch must fail-stop before another live bind");
    assert!(matches!(
        live_retry,
        meerkat_mob::MobError::ActorCommandChannelClosed
            | meerkat_mob::MobError::ActorReplyChannelClosed
    ));
    assert_eq!(
        scripted.bind_count(),
        1,
        "fail-stop forbids a same-process retry after identity mismatch"
    );

    let controlling = controlling.restart_after_actor_fail_stop().await;
    controlling
        .handle
        .bind_host(descriptor_to_bind_request(&scripted.descriptor))
        .await
        .expect("cold honest retry succeeds");
    assert_eq!(scripted.bind_count(), 2);

    scripted.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn bind_host_failure_leaves_window_requested_and_retry_is_idempotent() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("fail-once-host").await;
    let controlling = create_controlling_mob("fail-once").await;
    let host_peer_id = scripted
        .descriptor
        .identity
        .resolve()
        .expect("scripted identity")
        .peer_id
        .to_string();

    scripted.fail_next_bind();
    let error = controlling
        .handle
        .bind_host(descriptor_to_bind_request(&scripted.descriptor))
        .await
        .expect_err("an injected host failure surfaces typed");
    assert!(!format!("{error:?}").is_empty());

    // No commit on failure: no durable record may exist while the ceremony
    // has not committed.
    assert!(
        controlling
            .storage_metadata
            .list_mob_host_authorities(&controlling.mob_id)
            .await
            .expect("records after failed bind")
            .is_empty(),
        "a failed ceremony must not persist a host authority record"
    );

    // DEC-P2-10: a certified pre-write rejection leaves the bind window in
    // `Requested` — the retry
    // through the SAME window converging is the behavioral pin (the
    // `Requested` machine phase itself is pinned in-crate:
    // runtime/tests.rs test_bind_host_surfaces_typed_rejection_and_retries).
    let report = controlling
        .handle
        .bind_host(descriptor_to_bind_request(&scripted.descriptor))
        .await
        .expect("retry through the open window succeeds");
    assert_eq!(report.host_id, host_peer_id);
    assert_eq!(
        scripted.bind_count(),
        1,
        "exactly one successful bind serve"
    );

    scripted.shutdown();
}

// ===========================================================================
// A host whose address takes no connection: nothing was sent
// ===========================================================================
//
// A bind or a revoke whose send made no connection to the host's address (the
// dial was refused, or the address is one that is never dialled) cannot have
// reached the host. It is refused typed and the mob keeps running. A bind
// whose frame the host's address took stays what it was: its outcome is
// uncertain, and the mob's actor stops until a cold restart.

/// The bind phase the controlling mob's host roster shows for `host_id`.
fn host_bind_phase(
    controlling: &support::ControllingMob,
    host_id: &str,
) -> Option<meerkat_contracts::wire::WireHostBindPhase> {
    controlling
        .handle
        .hosts()
        .expect("host roster projection")
        .hosts
        .iter()
        .find(|row| row.host_id.0 == host_id)
        .map(|row| row.bind_phase)
}

/// A loopback address at which nothing listens: a dial to it is refused.
fn an_address_nothing_listens_on() -> String {
    format!("tcp://127.0.0.1:{}", support::reserve_loopback_port())
}

/// What a host command answers when the host's address took no connection:
/// the host-unavailable refusal naming the host, with the address in its
/// text.
fn assert_refused_as_unreachable(
    error: &meerkat_mob::MobError,
    host_id: &str,
    address: &str,
    what: &str,
) {
    let detail = error.wire_detail();
    assert!(
        matches!(
            &detail,
            Some(meerkat_contracts::wire::WireMobErrorDetail::HostUnavailable(unavailable))
                if unavailable.host.as_ref().map(|host| host.0.as_str()) == Some(host_id)
        ),
        "{what}: the host's address took no connection, so nothing was sent and the answer \
         is the host-unavailable refusal naming the host; got {detail:?} for: {error}"
    );
    assert!(
        error.to_string().contains(address),
        "{what}: the refusal names the address that took no connection ({address}): {error}"
    );
}

/// The mob's actor still answers, and the mob is running.
async fn assert_mob_running(controlling: &support::ControllingMob, after: &str) {
    let status = controlling.handle.status().await;
    assert!(
        matches!(status, Ok(meerkat_mob::MobState::Running)),
        "the mob keeps running after {after}; got {status:?}"
    );
}

/// What listens in place of a host and takes whole frames without ever
/// answering one: each connection is read to the end of its first frame and
/// closed with nothing written to it.
struct TakesFramesAndNeverAnswers {
    address: String,
    taken: Arc<std::sync::atomic::AtomicU64>,
    task: tokio::task::JoinHandle<()>,
}

impl TakesFramesAndNeverAnswers {
    async fn listening_at(socket: std::net::SocketAddr) -> Self {
        let listener = tokio::net::TcpListener::bind(socket)
            .await
            .expect("listen in place of the host");
        let address = format!(
            "tcp://{}",
            listener.local_addr().expect("the listener's address")
        );
        let taken = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let counter = Arc::clone(&taken);
        let task = tokio::spawn(async move {
            use tokio::io::AsyncReadExt as _;
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut prefix = [0u8; 4];
                if stream.read_exact(&mut prefix).await.is_err() {
                    continue;
                }
                let mut frame = vec![0u8; u32::from_be_bytes(prefix) as usize];
                if stream.read_exact(&mut frame).await.is_ok() {
                    counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
            }
        });
        Self {
            address,
            taken,
            task,
        }
    }

    fn frames_taken(&self) -> u64 {
        self.taken.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Stop listening: the address refuses every later dial.
    async fn stop(self) {
        self.task.abort();
        let _ = self.task.await;
    }
}

/// A bind to an address at which nothing listens sent nothing. It is refused
/// typed, its window stays requested and the mob keeps running; the same
/// bind is refused the same way again, and the host binds through the open
/// window at its real address, with no restart in between.
#[tokio::test(flavor = "multi_thread")]
async fn bind_host_to_an_address_nothing_listens_on_is_refused_and_the_mob_keeps_running() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = spawn_host_daemon_fixture(HostFixtureOptions::named("unreachable-bind-host"))
        .await
        .expect("spawn host daemon fixture");
    let controlling = create_controlling_mob("unreachable-bind").await;
    let honest = descriptor_to_bind_request(&fixture.current_descriptor());
    let host_peer_id = honest.expected_peer_id.to_string();

    // The descriptor the operator holds names an address at which nothing
    // listens.
    let wrong_address = an_address_nothing_listens_on();
    let mut wrong = honest.clone();
    wrong.address = wrong_address.clone();

    for attempt in ["first", "repeated"] {
        let error = controlling
            .handle
            .bind_host(wrong.clone())
            .await
            .expect_err("a bind to an address at which nothing listens cannot succeed");
        assert_refused_as_unreachable(
            &error,
            &host_peer_id,
            &wrong_address,
            &format!("the {attempt} bind to an address at which nothing listens"),
        );
        assert_mob_running(
            &controlling,
            &format!("the {attempt} bind to an address at which nothing listens"),
        )
        .await;
        assert_eq!(
            host_bind_phase(&controlling, &host_peer_id),
            Some(meerkat_contracts::wire::WireHostBindPhase::Requested),
            "the {attempt} refused bind leaves its window requested"
        );
        assert!(
            controlling
                .storage_metadata
                .list_mob_host_authorities(&controlling.mob_id)
                .await
                .expect("host authority records after a refused bind")
                .is_empty(),
            "the {attempt} refused bind persists no host authority record"
        );
    }
    assert!(
        fixture.host_binding_records().await.is_empty(),
        "nothing reached the host"
    );

    // The same host, at the address it really listens on, binds through the
    // open window.
    let report = controlling
        .handle
        .bind_host(honest)
        .await
        .expect("the host binds at its real address, with no restart in between");
    assert_eq!(report.host_id, host_peer_id);
    assert_eq!(
        host_bind_phase(&controlling, &host_peer_id),
        Some(meerkat_contracts::wire::WireHostBindPhase::Bound)
    );
    assert_eq!(
        fixture.host_binding_records().await.len(),
        1,
        "the host recorded exactly one binding"
    );

    fixture.shutdown().await;
}

/// An address that names no port is never dialled. The bind is refused the
/// same way, and a revoke clears the window it left requested.
#[tokio::test(flavor = "multi_thread")]
async fn bind_host_to_an_address_with_no_port_is_refused_and_a_revoke_clears_its_window() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("no-port-host").await;
    let controlling = create_controlling_mob("no-port-bind").await;
    let mut request = descriptor_to_bind_request(&scripted.descriptor);
    let host_peer_id = request.expected_peer_id.to_string();
    let no_port = "tcp://127.0.0.1".to_string();
    request.address = no_port.clone();

    let error = controlling
        .handle
        .bind_host(request)
        .await
        .expect_err("a bind to an address with no port cannot succeed");
    assert_refused_as_unreachable(
        &error,
        &host_peer_id,
        &no_port,
        "a bind to an address with no port",
    );
    assert_mob_running(&controlling, "a bind to an address with no port").await;
    assert_eq!(
        host_bind_phase(&controlling, &host_peer_id),
        Some(meerkat_contracts::wire::WireHostBindPhase::Requested)
    );
    assert_eq!(scripted.bind_count(), 0, "nothing reached the host");

    controlling
        .handle
        .revoke_host(&host_peer_id)
        .await
        .expect("a requested window that reached no host clears locally");
    assert_eq!(host_bind_phase(&controlling, &host_peer_id), None);
    assert_mob_running(&controlling, "the revoke of a requested window").await;

    scripted.shutdown();
}

/// A revoke of a bound host whose address takes no connection (the host is
/// down) sent nothing. It is refused typed, the binding stays as it was and
/// the mob keeps running. The refused revoke stays started: until it went
/// through, a bind of that host is refused. Once the host is back at its
/// address the same revoke goes through.
#[tokio::test(flavor = "multi_thread")]
async fn revoke_host_whose_address_takes_no_connection_is_refused_and_the_mob_keeps_running() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = spawn_host_daemon_fixture(HostFixtureOptions::named("unreachable-revoke-host"))
        .await
        .expect("spawn host daemon fixture");
    let controlling = create_controlling_mob("unreachable-revoke").await;
    let report = controlling.bind_fixture(&fixture).await;
    let address = fixture.advertised_address();
    let bind_again = descriptor_to_bind_request(&fixture.current_descriptor());

    // The host goes away: nothing listens at its address.
    let partitioned = fixture.partition().await;

    for attempt in ["first", "repeated"] {
        let error = controlling
            .handle
            .revoke_host(&report.host_id)
            .await
            .expect_err("a revoke that reaches no host cannot succeed");
        assert_refused_as_unreachable(
            &error,
            &report.host_id,
            &address,
            &format!("the {attempt} revoke of a host that is down"),
        );
        assert_mob_running(
            &controlling,
            &format!("the {attempt} revoke of a host that is down"),
        )
        .await;
        assert_eq!(
            host_bind_phase(&controlling, &report.host_id),
            Some(meerkat_contracts::wire::WireHostBindPhase::Bound),
            "the {attempt} refused revoke leaves the host bound"
        );
        assert_eq!(
            controlling
                .storage_metadata
                .list_mob_host_authorities(&controlling.mob_id)
                .await
                .expect("host authority records after a refused revoke")
                .len(),
            1,
            "the {attempt} refused revoke keeps the host authority record"
        );
    }

    // The refused revoke stays started. Until it went through, the host
    // cannot be bound again.
    let bind_behind_revoke = controlling
        .handle
        .bind_host(bind_again)
        .await
        .expect_err("a bind of a host whose revoke is unfinished is refused");
    assert!(
        bind_behind_revoke
            .to_string()
            .contains("unconfirmed revoke operation"),
        "a refused revoke stays started, and a bind of its host waits for it: {bind_behind_revoke}"
    );
    assert_mob_running(&controlling, "the bind refused behind a started revoke").await;

    // The host is back at its address: the revoke goes through.
    let fixture = partitioned.restore().await;
    controlling
        .handle
        .revoke_host(&report.host_id)
        .await
        .expect("the revoke goes through once the host answers at its address");
    assert_eq!(host_bind_phase(&controlling, &report.host_id), None);
    assert!(
        controlling
            .storage_metadata
            .list_mob_host_authorities(&controlling.mob_id)
            .await
            .expect("host authority records after the revoke")
            .is_empty()
    );
    assert_mob_running(&controlling, "the revoke that went through").await;

    fixture.shutdown().await;
}

/// A refused revoke stays started across a restart of the controlling mob,
/// which takes it up again with nobody asking. While the host is down its
/// tries are refused and the mob keeps running with the host bound; once the
/// host is back at its address the revoke goes through.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_revoke_is_retried_after_a_restart_and_goes_through_once_the_host_is_back() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = spawn_host_daemon_fixture(HostFixtureOptions::named("revoke-after-restart-host"))
        .await
        .expect("spawn host daemon fixture");
    let controlling = create_controlling_mob("revoke-after-restart").await;
    let report = controlling.bind_fixture(&fixture).await;
    let address = fixture.advertised_address();

    // The host goes away, and its revoke is refused: it stays started.
    let partitioned = fixture.partition().await;
    let error = controlling
        .handle
        .revoke_host(&report.host_id)
        .await
        .expect_err("a revoke that reaches no host cannot succeed");
    assert_refused_as_unreachable(
        &error,
        &report.host_id,
        &address,
        "the revoke of a host that is down",
    );

    // The controlling mob restarts with the host still down. It takes the
    // started revoke up again; its tries reach nobody and stop nothing.
    let controlling = controlling.restart().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_mob_running(
        &controlling,
        "a restart that took up the revoke of a host that is down",
    )
    .await;
    assert_eq!(
        host_bind_phase(&controlling, &report.host_id),
        Some(meerkat_contracts::wire::WireHostBindPhase::Bound),
        "the host stays bound while its revoke reaches nobody"
    );

    // The host is back at its address: the revoke goes through with nobody
    // asking for it.
    let fixture = partitioned.restore().await;
    tokio::time::timeout(Duration::from_secs(30), async {
        while host_bind_phase(&controlling, &report.host_id).is_some() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the restart's own retry revokes the host once it answers at its address");
    assert!(
        controlling
            .storage_metadata
            .list_mob_host_authorities(&controlling.mob_id)
            .await
            .expect("host authority records after the revoke")
            .is_empty()
    );
    assert!(
        fixture.host_binding_records().await.is_empty(),
        "the host holds no binding after the revoke"
    );
    assert_mob_running(&controlling, "the revoke that the restart finished").await;

    fixture.shutdown().await;
}

/// A destroy of a mob whose bound host is down sent the host nothing. It
/// answers incomplete with the refusal of the host's revoke, and the same
/// destroy goes through once the host is back at its address, with no
/// restart in between.
#[tokio::test(flavor = "multi_thread")]
async fn destroy_with_a_bound_host_that_is_down_is_incomplete_and_goes_through_once_it_is_back() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = spawn_host_daemon_fixture(HostFixtureOptions::named("unreachable-destroy-host"))
        .await
        .expect("spawn host daemon fixture");
    let controlling = create_controlling_mob("unreachable-destroy").await;
    controlling.bind_fixture(&fixture).await;
    let address = fixture.advertised_address();

    // The host goes away: nothing listens at its address.
    let partitioned = fixture.partition().await;
    let error = controlling
        .handle
        .destroy()
        .await
        .expect_err("a destroy whose host revoke reaches no host cannot complete");
    let meerkat_mob::MobDestroyError::Incomplete { report: incomplete } = &error else {
        panic!("a destroy whose bound host is down is incomplete, got {error:?}");
    };
    assert!(
        incomplete.errors.iter().any(|line| {
            line.contains("revoke during destroy failed")
                && line.contains("nothing was sent to it")
                && line.contains(&address)
        }),
        "the incomplete destroy names the host's revoke and the address that took no \
         connection: {incomplete:?}"
    );
    assert_eq!(
        controlling
            .storage_metadata
            .list_mob_host_authorities(&controlling.mob_id)
            .await
            .expect("host authority records after the incomplete destroy")
            .len(),
        1,
        "the incomplete destroy keeps the host authority record"
    );

    // The host is back at its address: the same destroy goes through.
    let fixture = partitioned.restore().await;
    controlling
        .handle
        .destroy()
        .await
        .expect("the destroy goes through once the host answers at its address");
    assert!(
        fixture.host_binding_records().await.is_empty(),
        "the host holds no binding after the destroy"
    );

    fixture.shutdown().await;
}

/// Once the host's address took the connection and the revoke's frame, the
/// revoke may have reached the host. Without an answer its outcome is
/// uncertain: the reply says which command, for which host, and that the
/// mob's actor stopped, which it does until a cold restart, as before.
#[tokio::test(flavor = "multi_thread")]
async fn revoke_host_whose_frame_was_taken_and_not_answered_still_stops_the_actor() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = spawn_host_daemon_fixture(HostFixtureOptions::named("frame-taken-revoke-host"))
        .await
        .expect("spawn host daemon fixture");
    let controlling = create_controlling_mob("frame-taken-revoke").await;
    let report = controlling.bind_fixture(&fixture).await;
    let socket: std::net::SocketAddr = fixture
        .advertised_address()
        .strip_prefix("tcp://")
        .expect("the host advertises a tcp address")
        .parse()
        .expect("the host advertises a socket address");

    // The host's daemon is away. What listens at its address takes the
    // revoke's frame and never answers.
    let partitioned = fixture.partition().await;
    let taker = TakesFramesAndNeverAnswers::listening_at(socket).await;

    let error = controlling
        .handle
        .revoke_host(&report.host_id)
        .await
        .expect_err("a revoke that got no answer cannot succeed");
    let text = error.to_string();
    assert!(
        text.contains("RevokeHost outcome for host") && text.contains("is uncertain"),
        "a revoke whose frame was taken and not answered has an uncertain outcome: {text}"
    );
    let Some(data) = error.structured_data() else {
        panic!("the reply of an uncertain revoke carries its kind as data: {error}");
    };
    assert_eq!(data["kind"], "mob_host_command_outcome_uncertain");
    assert_eq!(data["command"], "revoke_host");
    assert_eq!(data["host_id"], report.host_id.as_str());
    assert_eq!(data["actor_stopped"], true);
    assert_eq!(
        taker.frames_taken(),
        1,
        "the revoke's frame was taken whole"
    );

    let status = controlling.handle.status().await;
    assert!(
        status.is_err(),
        "an uncertain revoke stops the mob's actor until a cold restart, got {status:?}"
    );
    controlling
        .handle
        .revoke_host(&report.host_id)
        .await
        .expect_err("the stopped actor takes no second revoke");
    assert_eq!(
        taker.frames_taken(),
        1,
        "no second revoke left the stopped actor"
    );

    taker.stop().await;
    let fixture = partitioned.restore().await;
    fixture.shutdown().await;
}

/// THE WAY OUT OF A HOST THAT HANGS ON A REVOKE. A revoke whose frame was
/// taken and not answered stops the mob's actor, and the revoke stays
/// started. The hung host process is ended: nothing listens at its address.
/// The next start of the controlling process runs the mob with the host
/// still bound and takes the revoke up again; its tries are refused and stop
/// nothing. Once a host process answers at the address again, that start's
/// own retry finishes the revoke, with nobody asking for it.
#[tokio::test(flavor = "multi_thread")]
async fn a_revoke_a_hung_host_left_uncertain_is_finished_by_the_next_start_once_a_host_answers() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = spawn_host_daemon_fixture(HostFixtureOptions::named("hung-revoke-way-out-host"))
        .await
        .expect("spawn host daemon fixture");
    let controlling = create_controlling_mob("hung-revoke-way-out").await;
    let report = controlling.bind_fixture(&fixture).await;
    let socket: std::net::SocketAddr = fixture
        .advertised_address()
        .strip_prefix("tcp://")
        .expect("the host advertises a tcp address")
        .parse()
        .expect("the host advertises a socket address");

    // The host hangs: what listens at its address takes the revoke's frame
    // and never answers. The revoke's outcome is uncertain, and the mob's
    // actor stops.
    let partitioned = fixture.partition().await;
    let taker = TakesFramesAndNeverAnswers::listening_at(socket).await;
    let error = controlling
        .handle
        .revoke_host(&report.host_id)
        .await
        .expect_err("a revoke that got no answer cannot succeed");
    let Some(data) = error.structured_data() else {
        panic!("the reply of an uncertain revoke carries its kind as data: {error}");
    };
    assert_eq!(data["kind"], "mob_host_command_outcome_uncertain");
    assert_eq!(data["actor_stopped"], true);

    // The one act: the hung host process is ended, and its address refuses
    // connections. The next start runs the mob and takes the revoke up
    // again; its tries reach nobody and stop nothing.
    taker.stop().await;
    let controlling = controlling.restart_after_actor_fail_stop().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_mob_running(
        &controlling,
        "a start after the hung host process was ended",
    )
    .await;
    assert_eq!(
        host_bind_phase(&controlling, &report.host_id),
        Some(meerkat_contracts::wire::WireHostBindPhase::Bound),
        "the host stays bound while its revoke reaches nobody"
    );

    // A host process answers at the address again: the start's own retry
    // finishes the revoke.
    let fixture = partitioned.restore().await;
    tokio::time::timeout(Duration::from_secs(30), async {
        while host_bind_phase(&controlling, &report.host_id).is_some() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the start's own retry revokes the host once it answers at its address");
    assert!(
        controlling
            .storage_metadata
            .list_mob_host_authorities(&controlling.mob_id)
            .await
            .expect("host authority records after the revoke")
            .is_empty()
    );
    assert!(
        fixture.host_binding_records().await.is_empty(),
        "the host holds no binding after the revoke"
    );
    assert_mob_running(&controlling, "the revoke that the start finished").await;

    fixture.shutdown().await;
}

/// Once the host's address took the connection and the frame, the bind may
/// have reached the host. Without an answer its outcome is uncertain, and the
/// mob's actor stops until a cold restart, as before.
#[tokio::test(flavor = "multi_thread")]
async fn bind_host_whose_frame_was_taken_and_not_answered_still_stops_the_actor() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("frame-taken-host").await;
    let controlling = create_controlling_mob("frame-taken-bind").await;
    let taker =
        TakesFramesAndNeverAnswers::listening_at(std::net::SocketAddr::from(([127, 0, 0, 1], 0)))
            .await;
    let mut request = descriptor_to_bind_request(&scripted.descriptor);
    request.address = taker.address.clone();

    let error = controlling
        .handle
        .bind_host(request.clone())
        .await
        .expect_err("a bind that got no answer cannot succeed");
    assert!(
        error.to_string().contains("uncertain after request send"),
        "a bind whose frame was taken and not answered has an uncertain outcome: {error}"
    );
    let data = error.structured_data();
    assert_eq!(
        data.as_ref()
            .and_then(|data| data.get("kind"))
            .and_then(serde_json::Value::as_str),
        Some("mob_host_command_outcome_uncertain"),
        "the reply of an uncertain bind says so in its data: {data:?}"
    );
    assert_eq!(
        data.as_ref()
            .and_then(|data| data.get("actor_stopped"))
            .and_then(serde_json::Value::as_bool),
        Some(true),
        "the reply of an uncertain bind says that the actor stopped: {data:?}"
    );
    assert_eq!(taker.frames_taken(), 1, "the bind's frame was taken whole");

    let status = controlling.handle.status().await;
    assert!(
        status.is_err(),
        "an uncertain bind stops the mob's actor until a cold restart, got {status:?}"
    );
    controlling
        .handle
        .bind_host(request)
        .await
        .expect_err("the stopped actor takes no second bind");
    assert_eq!(
        taker.frames_taken(),
        1,
        "no second bind left the stopped actor"
    );

    taker.stop().await;
    scripted.shutdown();
}

/// A bind left uncertain keeps its anchor across the cold restart. A retry of
/// it that finds nothing listening at the host's address sent nothing: it is
/// refused typed and the mob keeps running, with the anchor as the restart
/// left it (a revoke is still refused as unfinished). Once the host answers
/// at that address, the same bind converges the anchor.
#[tokio::test(flavor = "multi_thread")]
async fn a_retry_of_an_uncertain_bind_that_finds_nothing_listening_keeps_the_mob_and_the_anchor() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = spawn_host_daemon_fixture(HostFixtureOptions::named("uncertain-then-down-host"))
        .await
        .expect("spawn host daemon fixture");
    let controlling = create_controlling_mob("uncertain-then-down").await;
    let request = descriptor_to_bind_request(&fixture.current_descriptor());
    let host_peer_id = request.expected_peer_id.to_string();
    let address = fixture.advertised_address();
    let socket: std::net::SocketAddr = address
        .strip_prefix("tcp://")
        .expect("the host advertises a tcp address")
        .parse()
        .expect("the host advertises a socket address");

    // The host's daemon is away. What listens at its address takes the
    // bind's frame and never answers: the first bind's outcome is uncertain.
    let partitioned = fixture.partition().await;
    let taker = TakesFramesAndNeverAnswers::listening_at(socket).await;
    let uncertain = controlling
        .handle
        .bind_host(request.clone())
        .await
        .expect_err("a bind that got no answer cannot succeed");
    assert!(
        uncertain
            .to_string()
            .contains("uncertain after request send"),
        "a bind whose frame was taken and not answered has an uncertain outcome: {uncertain}"
    );
    assert_eq!(taker.frames_taken(), 1, "the bind's frame was taken whole");
    let controlling = controlling.restart_after_actor_fail_stop().await;

    // Now nothing listens at the host's address at all.
    taker.stop().await;
    for attempt in ["first", "repeated"] {
        let error = controlling
            .handle
            .bind_host(request.clone())
            .await
            .expect_err("a retry that reaches no host cannot succeed");
        assert_refused_as_unreachable(
            &error,
            &host_peer_id,
            &address,
            &format!("the {attempt} retry of an uncertain bind that finds nothing listening"),
        );
        assert_mob_running(
            &controlling,
            &format!("the {attempt} retry of an uncertain bind that finds nothing listening"),
        )
        .await;
    }

    // The uncertain bind's anchor is as the restart left it.
    let revoke = controlling
        .handle
        .revoke_host(&host_peer_id)
        .await
        .expect_err("an unfinished bind still refuses a revoke");
    assert!(
        revoke.to_string().contains("unfinished"),
        "the uncertain bind's anchor stays open: {revoke}"
    );

    // The host answers at its address again: the bind converges the anchor.
    let fixture = partitioned.restore().await;
    let report = controlling
        .handle
        .bind_host(descriptor_to_bind_request(&fixture.current_descriptor()))
        .await
        .expect("the retained anchor converges once the host answers at its address");
    assert_eq!(report.host_id, host_peer_id);
    assert_eq!(
        host_bind_phase(&controlling, &host_peer_id),
        Some(meerkat_contracts::wire::WireHostBindPhase::Bound)
    );

    fixture.shutdown().await;
}

// ===========================================================================
// A host is revoked while its mob is stopped or completed
// ===========================================================================

/// How a row takes its mob out of Running.
#[derive(Clone, Copy)]
enum Halt {
    Stop,
    Complete,
}

impl Halt {
    /// Take the mob out of Running, and answer the state it is then in.
    async fn apply(self, controlling: &support::ControllingMob) -> meerkat_mob::MobState {
        match self {
            Self::Stop => {
                controlling.handle.stop().await.expect("stop the mob");
                meerkat_mob::MobState::Stopped
            }
            Self::Complete => {
                controlling
                    .handle
                    .complete()
                    .await
                    .expect("complete the mob");
                meerkat_mob::MobState::Completed
            }
        }
    }
}

/// The mob's actor still answers, and the mob is in `state`.
async fn assert_mob_in(
    controlling: &support::ControllingMob,
    state: meerkat_mob::MobState,
    after: &str,
) {
    let status = controlling.handle.status().await;
    assert!(
        matches!(&status, Ok(found) if *found == state),
        "the mob is {state:?} and its actor answers after {after}; got {status:?}"
    );
}

/// The controlling mob and the host hold nothing of the binding any more.
async fn assert_host_binding_gone(
    controlling: &support::ControllingMob,
    fixture: &support::HostDaemonFixture,
    after: &str,
) {
    assert!(
        controlling
            .storage_metadata
            .list_mob_host_authorities(&controlling.mob_id)
            .await
            .expect("host authority records")
            .is_empty(),
        "the mob keeps no host authority record after {after}"
    );
    assert!(
        fixture.host_binding_records().await.is_empty(),
        "the host holds no binding after {after}"
    );
}

/// The controlling mob and the host both hold the binding still.
async fn assert_host_still_bound(
    controlling: &support::ControllingMob,
    fixture: &support::HostDaemonFixture,
    host_id: &str,
    after: &str,
) {
    assert_eq!(
        host_bind_phase(controlling, host_id),
        Some(meerkat_contracts::wire::WireHostBindPhase::Bound),
        "the mob tracks the host as bound after {after}"
    );
    assert_eq!(
        controlling
            .storage_metadata
            .list_mob_host_authorities(&controlling.mob_id)
            .await
            .expect("host authority records")
            .len(),
        1,
        "the mob keeps its host authority record after {after}"
    );
    assert_eq!(
        fixture.host_binding_records().await.len(),
        1,
        "the host keeps its binding after {after}"
    );
}

/// How many revoke records of `host_id` the mob's journal holds: a started
/// revoke, a host's confirmation of one, and a completed one each count.
async fn journaled_revoke_records(controlling: &support::ControllingMob, host_id: &str) -> usize {
    use meerkat_mob::event::MobEventKind;
    controlling
        .storage_events
        .replay_all()
        .await
        .expect("journal events")
        .into_iter()
        .filter(|event| {
            event.mob_id == controlling.mob_id
                && matches!(
                    &event.kind,
                    MobEventKind::RemoteHostRevokeStarted { host_id: id, .. }
                    | MobEventKind::RemoteHostRevokeConfirmed { host_id: id, .. }
                    | MobEventKind::RemoteHostRevokeCompleted { host_id: id, .. }
                        if id == host_id
                )
        })
        .count()
}

/// A host of a stopped mob is revoked like a host of a running mob: the host
/// is asked, its receipt is taken, the mob drops every fact of the host, and
/// the mob's actor keeps answering, stopped. The mob's next start builds it
/// stopped with no host, and the mob resumes.
#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_mob_revokes_its_bound_host_and_resumes() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = spawn_host_daemon_fixture(HostFixtureOptions::named("stopped-revoke-host"))
        .await
        .expect("spawn host daemon fixture");
    let controlling = create_controlling_mob("stopped-revoke").await;
    let report = controlling.bind_fixture(&fixture).await;
    controlling.handle.stop().await.expect("stop the mob");

    let revoked = controlling.handle.revoke_host(&report.host_id).await;
    assert!(
        revoked.is_ok(),
        "a host of a stopped mob is revoked; got {revoked:?}"
    );
    assert_mob_in(
        &controlling,
        meerkat_mob::MobState::Stopped,
        "the revoke of its host",
    )
    .await;
    assert!(
        host_bind_phase(&controlling, &report.host_id).is_none(),
        "the mob tracks the host no more"
    );
    assert_host_binding_gone(&controlling, &fixture, "the revoke").await;

    // The mob's next start reads a journal that holds the revoke after the
    // record that stopped the mob. It builds the mob stopped, with no host.
    let controlling = controlling.restart().await;
    assert_mob_in(
        &controlling,
        meerkat_mob::MobState::Stopped,
        "a start after the revoke of its host",
    )
    .await;
    assert!(
        host_bind_phase(&controlling, &report.host_id).is_none(),
        "a start after the revoke tracks the host no more"
    );
    assert_host_binding_gone(&controlling, &fixture, "the start that followed the revoke").await;
    controlling
        .handle
        .resume()
        .await
        .expect("the stopped mob resumes after the revoke of its host");
    assert_mob_running(&controlling, "the resume that followed the revoke").await;

    fixture.shutdown().await;
}

/// A completed mob takes no revoke of its own. Its journal may hold no
/// revoke record after the completion (the mob's next start refuses such a
/// journal), so the revoke is refused before a record is written and before
/// the host is asked. The mob stays completed with its host bound, its next
/// start loads it so, and its destroy then revokes the host.
#[tokio::test(flavor = "multi_thread")]
async fn a_completed_mob_refuses_the_revoke_of_its_bound_host_and_its_destroy_revokes_it() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = spawn_host_daemon_fixture(HostFixtureOptions::named("completed-revoke-host"))
        .await
        .expect("spawn host daemon fixture");
    let controlling = create_controlling_mob("completed-revoke").await;
    let report = controlling.bind_fixture(&fixture).await;
    controlling
        .handle
        .complete()
        .await
        .expect("complete the mob");

    let error = controlling
        .handle
        .revoke_host(&report.host_id)
        .await
        .expect_err("a completed mob takes no revoke of its host outside its destroy");
    assert!(
        matches!(
            &error,
            meerkat_mob::MobError::InvalidTransition {
                from: meerkat_mob::MobState::Completed,
                to: meerkat_mob::MobState::Running,
            }
        ),
        "the revoke is refused as a command a completed mob does not take; got {error:?}"
    );
    assert_mob_in(
        &controlling,
        meerkat_mob::MobState::Completed,
        "the refused revoke",
    )
    .await;
    assert_host_still_bound(
        &controlling,
        &fixture,
        &report.host_id,
        "the refused revoke",
    )
    .await;
    assert_eq!(
        journaled_revoke_records(&controlling, &report.host_id).await,
        0,
        "the refused revoke wrote no revoke record, so nothing was sent for it"
    );

    // The mob's next start loads the completed mob with its host bound.
    let controlling = controlling.restart().await;
    assert_mob_in(
        &controlling,
        meerkat_mob::MobState::Completed,
        "a start after the refused revoke",
    )
    .await;
    assert_host_still_bound(
        &controlling,
        &fixture,
        &report.host_id,
        "a start after the refused revoke",
    )
    .await;

    // The destroy of the completed mob is what revokes its host.
    let destroyed = controlling.handle.destroy().await;
    assert!(
        destroyed.is_ok(),
        "the completed mob is destroyed with its bound host; got {destroyed:?}"
    );
    assert_host_binding_gone(&controlling, &fixture, "the destroy").await;

    fixture.shutdown().await;
}

/// The other way to free a completed mob's host: the mob is reset, which
/// keeps its bound host and makes it run again, and the host is revoked
/// then. The revoke's records stand after the reset in the mob's journal,
/// and the mob's next start loads it.
#[tokio::test(flavor = "multi_thread")]
async fn a_completed_mob_that_is_reset_revokes_its_bound_host() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture =
        spawn_host_daemon_fixture(HostFixtureOptions::named("completed-reset-revoke-host"))
            .await
            .expect("spawn host daemon fixture");
    let controlling = create_controlling_mob("completed-reset-revoke").await;
    let report = controlling.bind_fixture(&fixture).await;
    controlling
        .handle
        .complete()
        .await
        .expect("complete the mob");

    controlling
        .handle
        .reset()
        .await
        .expect("reset the completed mob");
    assert_mob_running(&controlling, "the reset").await;
    assert_host_still_bound(&controlling, &fixture, &report.host_id, "the reset").await;

    controlling
        .handle
        .revoke_host(&report.host_id)
        .await
        .expect("the reset mob revokes its bound host");
    assert!(
        host_bind_phase(&controlling, &report.host_id).is_none(),
        "the mob tracks the host no more"
    );
    assert_host_binding_gone(&controlling, &fixture, "the revoke").await;

    let controlling = controlling.restart().await;
    assert_mob_running(&controlling, "a start after the reset and the revoke").await;
    assert!(
        host_bind_phase(&controlling, &report.host_id).is_none(),
        "a start after the revoke tracks the host no more"
    );

    fixture.shutdown().await;
}

/// A mob that is not running is destroyed with its bound host: the destroy
/// revokes the host first, as a destroy of a running mob does, and goes
/// through in its one call. It leaves nothing of the mob for a later start
/// to take up.
async fn a_halted_mob_is_destroyed_with_its_bound_host(
    host_label: &'static str,
    mob_label: &'static str,
    halt: Halt,
) {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = spawn_host_daemon_fixture(HostFixtureOptions::named(host_label))
        .await
        .expect("spawn host daemon fixture");
    let controlling = create_controlling_mob(mob_label).await;
    controlling.bind_fixture(&fixture).await;
    let state = halt.apply(&controlling).await;

    let report = match controlling.handle.destroy().await {
        Ok(report) => report,
        Err(error) => {
            panic!("a mob that is {state:?} is destroyed with its bound host; got {error:?}")
        }
    };
    assert!(
        report.errors.is_empty()
            && report.namespace_cleaned
            && report.metadata_scrubbed
            && report.events_cleared,
        "the destroy finished every part of its cleanup: {report:?}"
    );
    assert_host_binding_gone(&controlling, &fixture, "the destroy").await;
    assert!(
        controlling
            .storage_events
            .replay_all()
            .await
            .expect("journal events")
            .iter()
            .all(|event| event.mob_id != controlling.mob_id),
        "the destroy left no journal record of the mob for a later start to take up"
    );

    fixture.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_mob_is_destroyed_with_its_bound_host() {
    a_halted_mob_is_destroyed_with_its_bound_host(
        "stopped-destroy-host",
        "stopped-destroy",
        Halt::Stop,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_completed_mob_is_destroyed_with_its_bound_host() {
    a_halted_mob_is_destroyed_with_its_bound_host(
        "completed-destroy-host",
        "completed-destroy",
        Halt::Complete,
    )
    .await;
}

/// A destroy of a completed mob that its host's absence interrupts is taken
/// up again by the mob's next start. The destroy answers incomplete with the
/// host's refused revoke, and the mob's journal then holds the destroy's
/// admission. With the host back at its address, the mob's next start
/// finishes the destroy by itself: it revokes the host in the completed mob,
/// whose destroy that start finds admitted, and ends the mob.
#[tokio::test(flavor = "multi_thread")]
async fn a_completed_mobs_destroy_that_its_host_interrupted_is_finished_by_its_next_start() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture =
        spawn_host_daemon_fixture(HostFixtureOptions::named("completed-destroy-restart-host"))
            .await
            .expect("spawn host daemon fixture");
    let controlling = create_controlling_mob("completed-destroy-restart").await;
    controlling.bind_fixture(&fixture).await;
    let address = fixture.advertised_address();
    controlling
        .handle
        .complete()
        .await
        .expect("complete the mob");

    // The host goes away: the destroy is admitted, and its revoke of the
    // host is refused.
    let partitioned = fixture.partition().await;
    let error = controlling
        .handle
        .destroy()
        .await
        .expect_err("a destroy whose host revoke reaches no host cannot complete");
    let meerkat_mob::MobDestroyError::Incomplete { report: incomplete } = &error else {
        panic!("a destroy whose bound host is down is incomplete, got {error:?}");
    };
    assert!(
        incomplete.errors.iter().any(|line| {
            line.contains("revoke during destroy failed") && line.contains(&address)
        }),
        "the incomplete destroy names the host's revoke and the address that took no \
         connection: {incomplete:?}"
    );

    // The host is back before the mob's next start, which takes the destroy
    // up with nobody asking. It ends either with the mob destroyed or, before
    // this was repaired, with the mob's actor gone.
    let fixture = partitioned.restore().await;
    let controlling = controlling.restart().await;
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let nothing_left = fixture.host_binding_records().await.is_empty()
                && controlling
                    .storage_events
                    .replay_all()
                    .await
                    .expect("journal events")
                    .iter()
                    .all(|event| event.mob_id != controlling.mob_id);
            if nothing_left || controlling.handle.status().await.is_err() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the start's own retry of the destroy reaches the host that answers");
    let status = controlling.handle.status().await;
    assert!(
        matches!(status, Ok(meerkat_mob::MobState::Destroyed)),
        "the start finished the destroy of the completed mob; got {status:?}"
    );
    assert_host_binding_gone(
        &controlling,
        &fixture,
        "the destroy that the start finished",
    )
    .await;
    assert!(
        controlling
            .storage_events
            .replay_all()
            .await
            .expect("journal events")
            .iter()
            .all(|event| event.mob_id != controlling.mob_id),
        "the destroy that the start finished left no journal record of the mob"
    );

    fixture.shutdown().await;
}

/// A revoke the host's absence refused stays started. The mob is then
/// stopped, and the host is back at its address before the mob's next
/// start. That start takes the started revoke up at once, before anyone
/// resumes the mob: the host answers, the stopped mob takes the revoke's
/// completion, and its actor keeps answering. The mob then resumes.
#[tokio::test(flavor = "multi_thread")]
async fn a_revoke_owed_by_a_stopped_mob_goes_through_at_its_next_start_with_the_host_up() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture =
        spawn_host_daemon_fixture(HostFixtureOptions::named("owed-revoke-stopped-start-host"))
            .await
            .expect("spawn host daemon fixture");
    let controlling = create_controlling_mob("owed-revoke-stopped-start").await;
    let report = controlling.bind_fixture(&fixture).await;
    let address = fixture.advertised_address();

    // The host goes away, and its revoke is refused: it stays started.
    let partitioned = fixture.partition().await;
    let error = controlling
        .handle
        .revoke_host(&report.host_id)
        .await
        .expect_err("a revoke that reaches no host cannot succeed");
    assert_refused_as_unreachable(
        &error,
        &report.host_id,
        &address,
        "the revoke of a host that is down",
    );

    // The mob is stopped, and the host is back before the mob's next start.
    controlling.handle.stop().await.expect("stop the mob");
    let fixture = partitioned.restore().await;

    // The start takes the started revoke up with nobody asking. It ends
    // either with the host revoked or, before this was repaired, with the
    // mob's actor gone.
    let controlling = controlling.restart().await;
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if host_bind_phase(&controlling, &report.host_id).is_none()
                || controlling.handle.status().await.is_err()
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the start's own retry reaches the host that answers at its address");
    assert_mob_in(
        &controlling,
        meerkat_mob::MobState::Stopped,
        "a start that took up a revoke which its host answered",
    )
    .await;
    assert!(
        host_bind_phase(&controlling, &report.host_id).is_none(),
        "the start's own retry revoked the host"
    );
    assert_host_binding_gone(&controlling, &fixture, "the revoke that the start finished").await;

    // One more start reads the journal in which the revoke completed while
    // the mob was stopped.
    let controlling = controlling.restart().await;
    assert_mob_in(
        &controlling,
        meerkat_mob::MobState::Stopped,
        "a start after the revoke completed in the stopped mob",
    )
    .await;
    assert!(
        host_bind_phase(&controlling, &report.host_id).is_none(),
        "a start after the revoke tracks the host no more"
    );
    assert_host_binding_gone(&controlling, &fixture, "the start that followed the revoke").await;

    controlling
        .handle
        .resume()
        .await
        .expect("the stopped mob resumes after its start revoked the host");
    assert_mob_running(&controlling, "the resume that followed").await;

    fixture.shutdown().await;
}

/// No completed mob is left owing a revoke. While a revoke of a host is
/// unfinished the mob is not completed: the complete is refused, and the mob
/// keeps running with the revoke still owed. Once the host answers, the
/// revoke is finished, and the mob completes with no host.
#[tokio::test(flavor = "multi_thread")]
async fn a_mob_that_owes_a_revoke_is_not_completed_until_the_revoke_is_finished() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = spawn_host_daemon_fixture(HostFixtureOptions::named("owed-revoke-complete-host"))
        .await
        .expect("spawn host daemon fixture");
    let controlling = create_controlling_mob("owed-revoke-complete").await;
    let report = controlling.bind_fixture(&fixture).await;
    let address = fixture.advertised_address();

    // The host goes away, and its revoke is refused: it stays started.
    let partitioned = fixture.partition().await;
    let error = controlling
        .handle
        .revoke_host(&report.host_id)
        .await
        .expect_err("a revoke that reaches no host cannot succeed");
    assert_refused_as_unreachable(
        &error,
        &report.host_id,
        &address,
        "the revoke of a host that is down",
    );

    let refused = controlling
        .handle
        .complete()
        .await
        .expect_err("a mob that owes a revoke is not completed");
    let text = refused.to_string();
    assert!(
        text.contains("cannot complete mob")
            && text.contains(&report.host_id)
            && text.contains("revoke operation"),
        "the complete is refused for the host's unfinished revoke: {text}"
    );
    assert_mob_running(&controlling, "the refused complete").await;
    assert!(
        controlling
            .storage_events
            .replay_all()
            .await
            .expect("journal events")
            .iter()
            .all(|event| !matches!(event.kind, meerkat_mob::event::MobEventKind::MobCompleted)),
        "the refused complete wrote no completion record"
    );

    // The host is back: the owed revoke is finished, and the mob completes.
    let fixture = partitioned.restore().await;
    controlling
        .handle
        .revoke_host(&report.host_id)
        .await
        .expect("the owed revoke goes through once its host answers");
    assert_host_binding_gone(&controlling, &fixture, "the revoke").await;
    controlling
        .handle
        .complete()
        .await
        .expect("the mob completes once it owes no revoke");

    // The mob's next start loads the completed mob: the revoke's records all
    // stand before the completion.
    let controlling = controlling.restart().await;
    assert_mob_in(
        &controlling,
        meerkat_mob::MobState::Completed,
        "a start after a revoke that was finished before the completion",
    )
    .await;
    assert!(
        host_bind_phase(&controlling, &report.host_id).is_none(),
        "the completed mob tracks the host no more"
    );

    fixture.shutdown().await;
}

// ===========================================================================
// A mob is resumed after the revoke of a host that holds a member
// ===========================================================================

/// What stands of a mob and of a member placed on a host once the host was
/// revoked and the mob was resumed.
#[derive(Debug, PartialEq, Eq)]
struct PlacedMemberAfterRevoke {
    /// The members the revoke's report names as released.
    released: Vec<String>,
    /// How the resume ended: `Ok`, or the refusal's variant.
    resume: String,
    /// The mob's state after the resume.
    mob: String,
    /// The member's status, whether it is final, and whether it carries an
    /// error; or the variant of the refusal of its status read.
    member: String,
    /// Whether the mob still tracks the host.
    host_tracked: bool,
}

/// The variant name of an error, without the ids it carries.
fn error_variant(error: &meerkat_mob::MobError) -> String {
    format!("{error:?}")
        .split(['(', '{', ' '])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// Bind a host, place a member on it, revoke the host and stop the mob in
/// the order asked, resume the mob, and answer what then stands.
async fn revoke_a_host_that_holds_a_member(
    host_label: &'static str,
    mob_label: &'static str,
    stop_before_the_revoke: bool,
) -> PlacedMemberAfterRevoke {
    let fixture =
        spawn_host_daemon_fixture(HostFixtureOptions::named(host_label).with_member_build())
            .await
            .expect("member-build fixture");
    let controlling = create_controlling_mob(mob_label).await;
    let report = controlling.bind_fixture(&fixture).await;
    controlling
        .spawn_placed("worker", "b2", &report.host_id)
        .await
        .expect("placed spawn commits");

    if stop_before_the_revoke {
        controlling.handle.stop().await.expect("stop the mob");
    }
    let revoked = match controlling.handle.revoke_host(&report.host_id).await {
        Ok(revoked) => revoked,
        Err(error) => panic!(
            "the host that holds a member is revoked (stopped first: \
             {stop_before_the_revoke}); got {error:?}"
        ),
    };
    if !stop_before_the_revoke {
        controlling.handle.stop().await.expect("stop the mob");
    }
    assert_host_binding_gone(&controlling, &fixture, "the revoke").await;

    let resume = match controlling.handle.resume().await {
        Ok(()) => "Ok".to_string(),
        Err(error) => error_variant(&error),
    };
    let mob = match controlling.handle.status().await {
        Ok(state) => format!("{state:?}"),
        Err(error) => error_variant(&error),
    };
    let member = match controlling
        .handle
        .member_status(&meerkat_mob::AgentIdentity::from("b2"))
        .await
    {
        Ok(snapshot) => format!(
            "{:?} final={} error={}",
            snapshot.status,
            snapshot.is_final,
            snapshot.error.is_some()
        ),
        Err(error) => error_variant(&error),
    };
    let after = PlacedMemberAfterRevoke {
        released: revoked
            .released_members
            .iter()
            .map(ToString::to_string)
            .collect(),
        resume,
        mob,
        member,
        host_tracked: host_bind_phase(&controlling, &report.host_id).is_some(),
    };

    fixture.shutdown().await;
    after
}

/// What stands in either order of the revoke and the stop: the revoke names
/// the member as released, the resume answers `Ok`, the mob runs and tracks
/// the host no more, and the member keeps its seat. A revoke does not unseat
/// a member placed on the host, so the member reads active with no error, as
/// it does after the revoke in a mob that was never stopped.
fn a_resumed_mob_after_the_revoke_of_a_host_that_holds_a_member() -> PlacedMemberAfterRevoke {
    PlacedMemberAfterRevoke {
        released: vec!["b2".to_string()],
        resume: "Ok".to_string(),
        mob: "Running".to_string(),
        member: "Active final=false error=false".to_string(),
        host_tracked: false,
    }
}

/// A MOB IS RESUMED AFTER THE REVOKE OF A HOST THAT HOLDS A MEMBER. A running
/// mob places a member on a bound host and revokes the host. The mob is
/// stopped and resumed by the same process. The resume answers `Ok`, the mob
/// runs, and the member reads as the revoke left it.
#[tokio::test(flavor = "multi_thread")]
async fn a_mob_is_resumed_after_the_revoke_of_a_host_that_holds_a_member() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let revoked_while_running = revoke_a_host_that_holds_a_member(
        "placed-revoke-running-host",
        "placed-revoke-running",
        false,
    )
    .await;

    assert_eq!(
        revoked_while_running,
        a_resumed_mob_after_the_revoke_of_a_host_that_holds_a_member(),
        "the mob whose host was revoked while it ran is resumed"
    );
}

/// A STOPPED MOB REVOKES A HOST THAT HOLDS A MEMBER AND IS RESUMED. The same
/// with the stop first: the mob is stopped, revokes the host and is resumed
/// by the same process. What stands is what stands in the other order.
#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_mob_is_resumed_after_the_revoke_of_a_host_that_holds_a_member() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let revoked_while_stopped = revoke_a_host_that_holds_a_member(
        "placed-revoke-stopped-host",
        "placed-revoke-stopped",
        true,
    )
    .await;

    assert_eq!(
        revoked_while_stopped,
        a_resumed_mob_after_the_revoke_of_a_host_that_holds_a_member(),
        "the mob whose host was revoked while it was stopped is resumed"
    );
}

/// A MEMBER PLACED ON A REVOKED HOST KEEPS ITS SEAT UNTIL IT IS RETIRED. A
/// running mob places a member on a bound host and revokes the host. The
/// member reads active with no error, and work sent to it is refused at
/// once. The controlling process restarts: the mob runs and the member reads
/// the same. A retire of the member goes through without its host, and the
/// roster lists it no more.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_placed_on_a_revoked_host_keeps_its_seat_until_it_is_retired() {
    async fn member_read(controlling: &support::ControllingMob) -> String {
        match controlling
            .handle
            .member_status(&meerkat_mob::AgentIdentity::from("b2"))
            .await
        {
            Ok(snapshot) => format!(
                "{:?} final={} error={}",
                snapshot.status,
                snapshot.is_final,
                snapshot.error.is_some()
            ),
            Err(error) => error_variant(&error),
        }
    }
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = spawn_host_daemon_fixture(
        HostFixtureOptions::named("placed-revoke-seat-host").with_member_build(),
    )
    .await
    .expect("member-build fixture");
    let controlling = create_controlling_mob("placed-revoke-seat").await;
    let report = controlling.bind_fixture(&fixture).await;
    controlling
        .spawn_placed("worker", "b2", &report.host_id)
        .await
        .expect("placed spawn commits");
    let placed = meerkat_mob::AgentIdentity::from("b2");

    let revoked = controlling
        .handle
        .revoke_host(&report.host_id)
        .await
        .expect("the host that holds a member is revoked");
    assert_eq!(
        revoked
            .released_members
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        ["b2"],
        "the revoke names the placed member as released"
    );
    assert_eq!(
        member_read(&controlling).await,
        "Active final=false error=false",
        "the member keeps its seat after the revoke"
    );

    // Work sent to the member is refused, and at once: nothing waits for a
    // host the mob no longer holds.
    let member = controlling
        .handle
        .member(&placed)
        .await
        .expect("the seated member's handle");
    let sent = tokio::time::timeout(
        Duration::from_secs(10),
        member.send("work after the revoke", HandlingMode::Queue),
    )
    .await
    .expect("work for a member on a revoked host is answered at once")
    .map(|_| ());
    assert!(
        sent.is_err(),
        "work for a member on a revoked host is refused; got {sent:?}"
    );

    // A restart of the controlling process leaves the same.
    let controlling = controlling.restart().await;
    assert_mob_running(&controlling, "a restart after the revoke").await;
    assert_eq!(
        member_read(&controlling).await,
        "Active final=false error=false",
        "the member keeps its seat across a restart"
    );

    // The seat is cleared by a retire, which needs no host.
    controlling
        .handle
        .retire(placed.clone())
        .await
        .expect("a member on a revoked host is retired without its host");
    let roster = controlling.handle.list_members().await;
    assert!(
        roster.iter().all(|entry| entry.agent_identity != "b2"),
        "the retired member is off the roster: {roster:?}"
    );

    fixture.shutdown().await;
}
