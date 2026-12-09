//! Multi-host mobs phase 3 — orphan reconciliation (design-revival W-E rows
//! T-10/T-11 == design-fold-ins T-L8; §9 row 2 / §21.2 one-poll-two-consumers).
//!
//! Two halves, honestly constructed:
//!   * HOST half (real member-build fixture, raw probe AS supervisor): the
//!     "materialized on host, commit lost" orphan, then the SWEEP CONTRACT
//!     driven verb-by-verb — HostStatus read → ReleaseMember at the
//!     HOST-REPORTED tuple → ReleaseAdmitted disposal → replay no-op. Nothing
//!     host-side special-cases reconciliation ("same admission, same reply").
//!   * CONTROLLING half (scripted host): the I7 timeout-exhausted orphan
//!     seed, then the (re)bind-triggered sweep releases at the stale tuple;
//!     a second sweep is a no-op; a CURRENT member is never released.
//!
//! T-11's unknown-mob_id-record leg (typed log + skip) is a controlling-side
//! in-crate row (A2 lane) — the scripted inventory cannot forge records for
//! another mob's key through the mob-keyed serving path.

#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::time::Duration;

use meerkat_mob::runtime::bridge_protocol::{
    BridgeCommand, BridgeProtocolVersion, BridgeReply, MaterializeLaunchMode,
    MemberSessionDisposal as WireMemberSessionDisposal,
};
use support::{
    HostFixtureOptions, REAL_COMMS_TEST_LOCK, create_controlling_mob, descriptor_to_bind_request,
    raw_bind_host_command, raw_host_status_command, raw_release_member_command,
    sample_materialize_payload, sample_portable_member_spec, spawn_host_daemon_fixture,
    spawn_peer_comms_endpoint, spawn_scripted_host_peer,
};

const REPLY_TIMEOUT: Duration = Duration::from_secs(30);

// ===========================================================================
// T-10 (host half) — orphan released at the host-reported stale tuple; the
// second sweep converges through the release-dedup replay
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn orphan_released_at_stale_fence() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture =
        spawn_host_daemon_fixture(HostFixtureOptions::named("orphan-host").with_member_build())
            .await
            .expect("member-build fixture");
    let probe = spawn_peer_comms_endpoint("orphan-supervisor", true, None).await;
    probe.trust(fixture.host_peer_descriptor()).await;

    // The orphan: materialized on the host, "commit lost" — no ladder ever
    // ran, no roster anywhere.
    let bind = raw_bind_host_command(&probe, "mob-orphan", &fixture.current_descriptor(), 1);
    let reply = probe
        .send_bridge_command_raw(&fixture.host_peer_descriptor(), &bind, REPLY_TIMEOUT)
        .await
        .expect("bind");
    assert!(matches!(reply, BridgeReply::BindHost(_)));
    let payload = sample_materialize_payload(
        &probe,
        1,
        sample_portable_member_spec("mob-orphan", "ghost", "worker"),
        4,
        7,
        MaterializeLaunchMode::Fresh {},
    );
    let reply = probe
        .send_bridge_command_raw(
            &fixture.host_peer_descriptor(),
            &BridgeCommand::MaterializeMember(payload),
            REPLY_TIMEOUT,
        )
        .await
        .expect("orphan materialize");
    let BridgeReply::MemberMaterialized(ack) = &reply else {
        panic!("expected MemberMaterialized, got {reply:?}");
    };

    // Sweep step 1: HostStatus reports the orphan row at ITS tuple.
    let reply = probe
        .send_bridge_command_raw(
            &fixture.host_peer_descriptor(),
            &raw_host_status_command(&probe, "mob-orphan", 1),
            REPLY_TIMEOUT,
        )
        .await
        .expect("host status");
    let BridgeReply::HostStatus(status) = &reply else {
        panic!("expected HostStatus, got {reply:?}");
    };
    let record = status
        .members
        .iter()
        .find(|member| member.agent_identity == "ghost")
        .expect("the orphan row is reported");
    assert_eq!((record.generation, record.fence_token), (4, 7));

    // Sweep step 2: ReleaseMember at the HOST-REPORTED tuple — the host's
    // ResolveReleaseAdmission admits exactly its recorded materialized tuple.
    let release = raw_release_member_command(
        &probe,
        "mob-orphan",
        1,
        "ghost",
        record.generation,
        record.fence_token,
    );
    let reply = probe
        .send_bridge_command_raw(&fixture.host_peer_descriptor(), &release, REPLY_TIMEOUT)
        .await
        .expect("orphan release");
    let BridgeReply::MemberReleased(released) = &reply else {
        panic!("expected MemberReleased, got {reply:?}");
    };
    assert_eq!(released.disposal, WireMemberSessionDisposal::Archived);

    // Host truth: session archived (not live), materialized region empty,
    // release-dedup row present; the next HostStatus reports zero members.
    let session_id = meerkat_core::SessionId::parse(&ack.session_id).expect("session id");
    assert!(
        !fixture
            .member_session_service()
            .has_live_session(&session_id)
            .await
            .unwrap_or(true),
        "the orphan session was disposed"
    );
    let record = fixture.host_binding_record("mob-orphan").await;
    assert!(record.materialized.is_empty());
    assert!(record.released.contains_key("ghost"));
    let reply = probe
        .send_bridge_command_raw(
            &fixture.host_peer_descriptor(),
            &raw_host_status_command(&probe, "mob-orphan", 1),
            REPLY_TIMEOUT,
        )
        .await
        .expect("post-release host status");
    let BridgeReply::HostStatus(status) = &reply else {
        panic!("expected HostStatus, got {reply:?}");
    };
    assert!(
        status.members.is_empty(),
        "zero members after reconciliation, got {:?}",
        status.members
    );

    // Second sweep is a no-op: the identical release converges through the
    // dedup replay with the recorded disposal.
    let reply = probe
        .send_bridge_command_raw(&fixture.host_peer_descriptor(), &release, REPLY_TIMEOUT)
        .await
        .expect("replayed orphan release");
    let BridgeReply::MemberReleased(replayed) = &reply else {
        panic!("expected replayed MemberReleased, got {reply:?}");
    };
    assert_eq!(replayed.disposal, released.disposal);

    fixture.shutdown().await;
}

// ===========================================================================
// T-10 (controlling half) — a host-only orphan seed is reclaimed by the
// (re)bind-triggered sweep; the roster never showed the orphan
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn rebind_sweep_reclaims_the_lost_commit_orphan() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("orphan-scripted").await;
    let controlling = create_controlling_mob("orphan-sweep").await;
    controlling.bind_scripted(&scripted).await;

    // Seed the post-crash shape directly on the scripted host. The normal
    // failed-spawn path now synchronously releases/certifies absence before
    // returning, so it is not an honest way to retain an orphan for this
    // independently-owned rebind sweep.
    scripted.seed_orphan_member_row("ghost", 0, 1);
    assert_eq!(scripted.scripted_member_rows().len(), 1, "orphan row held");
    assert!(
        controlling.handle.list_members().await.is_empty(),
        "the roster NEVER shows a member the machine didn't commit"
    );

    // Trigger the sweep: re-bind (HostRebound absorption is a trigger site).
    controlling
        .handle
        .bind_host(descriptor_to_bind_request(&scripted.descriptor))
        .await
        .expect("re-bind converges and triggers the sweep");
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if scripted.scripted_member_rows().is_empty()
                && !scripted.received_release_payloads().is_empty()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("rebind-triggered reconciliation releases the host-only orphan");

    // The sweep read HostStatus and released the orphan at the HOST-REPORTED
    // (stale) tuple.
    let releases = scripted.received_release_payloads();
    assert_eq!(releases.len(), 1, "exactly one orphan release");
    assert_eq!(releases[0].agent_identity, "ghost");
    let (_, orphan_generation, orphan_fence) = {
        // The row was pruned on release; the release payload carries the
        // tuple the host reported.
        ("ghost", releases[0].generation, releases[0].fence_token)
    };
    // The release rides the exact host-reported fixture tuple.
    assert_eq!(orphan_generation, 0);
    assert_eq!(orphan_fence, 1);
    assert!(
        scripted.scripted_member_rows().is_empty(),
        "the host inventory is clean after the sweep"
    );

    // Second sweep is a no-op: another rebind sends NO further release.
    controlling
        .handle
        .bind_host(descriptor_to_bind_request(&scripted.descriptor))
        .await
        .expect("second re-bind");
    assert_eq!(
        scripted.received_release_payloads().len(),
        1,
        "an empty inventory sweeps to a no-op"
    );

    scripted.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn periodic_host_status_poll_reclaims_orphan_without_rebind() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("orphan-periodic-scripted").await;
    let controlling = create_controlling_mob("orphan-periodic").await;
    let report = controlling.bind_scripted(&scripted).await;

    // Create the host-only orphan after the eager bind sweep has already
    // completed. No later bind/rebind is allowed to rescue it.
    scripted.seed_orphan_member_row("ghost", 0, 1);
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if scripted.scripted_member_rows().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("periodic HostStatus/reconciliation loop must reclaim the orphan");
    assert_eq!(
        scripted.received_release_payloads().len(),
        1,
        "the shared periodic poll releases the orphan exactly once"
    );

    let hosts = controlling.handle.hosts().expect("host projection");
    let host = hosts
        .hosts
        .iter()
        .find(|host| host.host_id.0 == report.host_id)
        .expect("bound host row");
    assert_eq!(
        host.control_reachability,
        Some(meerkat_contracts::wire::WireReachability::Reachable)
    );
    assert!(host.last_seen_ms.is_some());
    assert_eq!(host.freshness_reason.as_deref(), Some("host_status_ack"));

    scripted.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn partitioned_periodic_host_poll_never_stalls_actor_commands() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("host-poll-partitioned").await;
    let controlling = create_controlling_mob("host-poll-nonblocking").await;
    controlling.bind_scripted(&scripted).await;

    // Bind performs an eager status read. Drop the next reply only after
    // that ceremony, then wait until the periodic driver has issued it. The
    // bridge request remains in flight for its 10s deadline.
    let baseline = scripted.host_status_count();
    scripted.drop_next_host_status_replies(1);
    tokio::time::timeout(Duration::from_secs(8), async {
        while scripted.host_status_count() == baseline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("periodic HostStatus request starts");

    // Actor-routed lifecycle reads remain prompt while that network wait is
    // outstanding. Running the poll inline on MobActor would block this for
    // the full bridge timeout.
    let phase = tokio::time::timeout(Duration::from_secs(1), controlling.handle.status())
        .await
        .expect("a partitioned host poll must not occupy the mob actor")
        .expect("mob phase read");
    assert_eq!(phase, meerkat_mob::MobState::Running);

    scripted.shutdown();
}

// ===========================================================================
// T-11 — the sweep never releases a CURRENT member (host tuple == machine
// live tuple ⇒ confirmed, nothing on the wire)
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn sweep_never_releases_a_current_member() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("current-scripted").await;
    let controlling = create_controlling_mob("current-sweep").await;
    let report = controlling.bind_scripted(&scripted).await;

    controlling
        .spawn_placed("worker", "b2", &report.host_id)
        .await
        .expect("placed spawn commits");

    let status = controlling
        .handle
        .member_status(&meerkat_mob::AgentIdentity::from("b2"))
        .await
        .expect("placed member status");
    assert_eq!(status.placement.as_deref(), Some(report.host_id.as_str()));
    assert_eq!(
        status.control_reachability,
        Some(meerkat_contracts::wire::WireReachability::Reachable)
    );
    assert_eq!(
        status.lifecycle_capabilities,
        Some(meerkat_contracts::wire::WireMemberLifecycleCapabilities {
            transcript_edits: false,
            revisions: false,
            resume_after_restart: true,
        })
    );
    assert_eq!(status.non_portable_disabled, Some(Vec::new()));

    // Trigger the sweep via re-bind: the host row tuple equals the machine's
    // live tuple ⇒ confirmed, NO ReleaseMember on the wire.
    controlling
        .handle
        .bind_host(descriptor_to_bind_request(&scripted.descriptor))
        .await
        .expect("re-bind triggers the sweep");
    assert_eq!(
        scripted.release_count(),
        0,
        "a current member must never be swept"
    );
    assert!(
        controlling
            .handle
            .list_members()
            .await
            .iter()
            .any(|entry| entry.agent_identity == "b2"),
        "the committed member survives the sweep"
    );

    scripted.shutdown();
}

// ===========================================================================
// The poll's capability refresh, by the mob's phase
// ===========================================================================
//
// Every status answer declares the host's whole capability record, and the
// poll that asks runs in every phase of the mob. MobMachine takes a bound
// host's record (`RefreshHostCapabilities`) only while the mob runs. A host
// that declares another record than the recorded one (an upgraded host does:
// the record holds its release version) therefore meets a refusal in a mob
// that is stopped or completed. That refusal is an answer about the refresh
// alone: nothing was written, so the actor lives, the recorded record stays,
// the host stays reachable, and the first poll of a running mob takes the
// record.

/// The scripted host's protocol window without its newest version: the same
/// host under the same binding, declaring another capability record.
fn a_protocol_window_without_its_newest_version() -> Vec<BridgeProtocolVersion> {
    let mut versions = BridgeProtocolVersion::supported().to_vec();
    let newest = versions
        .iter()
        .copied()
        .max()
        .expect("the scripted host supports a protocol version");
    versions.retain(|version| *version != newest);
    assert!(
        !versions.is_empty(),
        "the window keeps a version once its newest is gone"
    );
    versions
}

/// The bound host's row in the controlling mob's host roster.
fn bound_host_row(
    controlling: &support::ControllingMob,
    host_id: &str,
) -> meerkat_contracts::wire::MobHostStatus {
    controlling
        .handle
        .hosts()
        .expect("host projection")
        .hosts
        .into_iter()
        .find(|host| host.host_id.0 == host_id)
        .expect("bound host row")
}

/// The newest protocol version of the capability record the mob holds for
/// the bound host.
fn recorded_protocol_max(controlling: &support::ControllingMob, host_id: &str) -> u64 {
    bound_host_row(controlling, host_id)
        .capabilities
        .expect("a bound host's row carries its capability record")
        .protocol_max
}

async fn assert_mob_phase(
    controlling: &support::ControllingMob,
    expected: meerkat_mob::MobState,
    when: &str,
) {
    let status = controlling.handle.status().await;
    assert!(
        matches!(&status, Ok(found) if *found == expected),
        "the mob's actor answers {expected:?} {when}; it answered {status:?}"
    );
}

/// Read the mob's phase until the scripted host has answered `polls` whole
/// status polls from now on and the mob has finished with each answer.
///
/// The poll keeps one request per host in flight and sends the next only
/// once the mob is through with the answer before it, so the request after
/// the `polls`-th is the proof.
async fn through_status_polls(
    controlling: &support::ControllingMob,
    scripted: &support::ScriptedHostPeer,
    expected: meerkat_mob::MobState,
    polls: u64,
) {
    let baseline = scripted.host_status_count();
    let started = tokio::time::Instant::now();
    loop {
        let asked = scripted.host_status_count() - baseline;
        assert_mob_phase(
            controlling,
            expected,
            &format!("after {asked} status request(s) of this watch"),
        )
        .await;
        if asked > polls {
            return;
        }
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "the periodic poll asked the host {asked} time(s) in 60 s; {} wanted",
            polls + 1
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Wait until the mob's recorded capability record for the host names an
/// older newest protocol version than `bound_max`, the one it was bound
/// with: the record the host declares now.
async fn until_recorded_protocol_max_below(
    controlling: &support::ControllingMob,
    host_id: &str,
    bound_max: u64,
    expected: meerkat_mob::MobState,
) {
    let started = tokio::time::Instant::now();
    loop {
        assert_mob_phase(
            controlling,
            expected,
            "while its poll takes the host's record",
        )
        .await;
        if recorded_protocol_max(controlling, host_id) < bound_max {
            return;
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the mob still records protocol_max {bound_max} for the host after 30 s; \
             its poll should have taken the older window the host declares"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The control: a running mob takes the record its bound host declares at
/// the next poll and goes on.
#[tokio::test(flavor = "multi_thread")]
async fn a_running_mob_takes_the_record_its_bound_host_declares_at_the_next_poll() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("host-record-running-scripted").await;
    let controlling = create_controlling_mob("host-record-running").await;
    let report = controlling.bind_scripted(&scripted).await;
    let bound_max = recorded_protocol_max(&controlling, &report.host_id);

    scripted.advertise_protocol_versions(a_protocol_window_without_its_newest_version());
    until_recorded_protocol_max_below(
        &controlling,
        &report.host_id,
        bound_max,
        meerkat_mob::MobState::Running,
    )
    .await;
    through_status_polls(&controlling, &scripted, meerkat_mob::MobState::Running, 1).await;

    scripted.shutdown();
}

/// A stopped mob keeps its actor through the polls that meet another
/// declared record, keeps the record it holds, and takes the declared one
/// once it is resumed.
#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_mob_keeps_its_actor_while_its_bound_host_declares_another_record() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("host-record-stopped-scripted").await;
    let controlling = create_controlling_mob("host-record-stopped").await;
    let report = controlling.bind_scripted(&scripted).await;
    let bound_max = recorded_protocol_max(&controlling, &report.host_id);
    controlling.handle.stop().await.expect("stop the mob");

    scripted.advertise_protocol_versions(a_protocol_window_without_its_newest_version());
    through_status_polls(&controlling, &scripted, meerkat_mob::MobState::Stopped, 2).await;

    let host = bound_host_row(&controlling, &report.host_id);
    assert_eq!(
        host.capabilities
            .as_ref()
            .map(|capabilities| capabilities.protocol_max),
        Some(bound_max),
        "a stopped mob keeps the record it holds: nothing was written"
    );
    assert_eq!(
        host.control_reachability,
        Some(meerkat_contracts::wire::WireReachability::Reachable),
        "the host answered and authenticated: a refresh that waits is no failed observation"
    );
    assert_eq!(host.freshness_reason.as_deref(), Some("host_status_ack"));

    controlling.handle.resume().await.expect("resume the mob");
    until_recorded_protocol_max_below(
        &controlling,
        &report.host_id,
        bound_max,
        meerkat_mob::MobState::Running,
    )
    .await;

    scripted.shutdown();
}

/// A completed mob keeps its actor through the polls that meet another
/// declared record, and keeps the record it holds.
#[tokio::test(flavor = "multi_thread")]
async fn a_completed_mob_keeps_its_actor_while_its_bound_host_declares_another_record() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("host-record-completed-scripted").await;
    let controlling = create_controlling_mob("host-record-completed").await;
    let report = controlling.bind_scripted(&scripted).await;
    let bound_max = recorded_protocol_max(&controlling, &report.host_id);
    controlling
        .handle
        .complete()
        .await
        .expect("complete the mob");

    scripted.advertise_protocol_versions(a_protocol_window_without_its_newest_version());
    through_status_polls(&controlling, &scripted, meerkat_mob::MobState::Completed, 2).await;

    let host = bound_host_row(&controlling, &report.host_id);
    assert_eq!(
        host.capabilities
            .as_ref()
            .map(|capabilities| capabilities.protocol_max),
        Some(bound_max),
        "a completed mob keeps the record it holds: nothing was written"
    );
    assert_eq!(
        host.control_reachability,
        Some(meerkat_contracts::wire::WireReachability::Reachable),
        "the host answered and authenticated: a refresh that waits is no failed observation"
    );

    scripted.shutdown();
}

/// A bind of an already bound host goes through the same refresh. In a
/// stopped mob it is answered while the host declares the recorded record
/// and refused, as an ordinary refusal of that bind, once the host declares
/// another: the mob keeps its actor and its poll.
#[tokio::test(flavor = "multi_thread")]
async fn a_bind_replay_in_a_stopped_mob_is_refused_while_the_host_declares_another_record() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("host-record-replay-scripted").await;
    let controlling = create_controlling_mob("host-record-replay").await;
    let report = controlling.bind_scripted(&scripted).await;
    let bound_max = recorded_protocol_max(&controlling, &report.host_id);
    controlling.handle.stop().await.expect("stop the mob");

    controlling
        .handle
        .bind_host(descriptor_to_bind_request(&scripted.descriptor))
        .await
        .expect("a bind replay that meets the recorded record goes through in a stopped mob");

    // Right after a poll the next one is five seconds away: the replay
    // below, not the poll, is what meets the other record first.
    through_status_polls(&controlling, &scripted, meerkat_mob::MobState::Stopped, 0).await;
    scripted.advertise_protocol_versions(a_protocol_window_without_its_newest_version());
    let replay = controlling
        .handle
        .bind_host(descriptor_to_bind_request(&scripted.descriptor))
        .await;
    match replay {
        Err(meerkat_mob::MobError::WiringError(reason)) => {
            assert!(
                reason.contains(report.host_id.as_str()) && reason.contains("Stopped"),
                "the refusal names the host and the mob's phase: {reason}"
            );
        }
        other => panic!(
            "a bind replay that meets another declared record in a stopped mob is an \
             ordinary refusal of that bind; it answered {other:?}"
        ),
    }
    through_status_polls(&controlling, &scripted, meerkat_mob::MobState::Stopped, 1).await;
    assert_eq!(
        recorded_protocol_max(&controlling, &report.host_id),
        bound_max,
        "the refused replay wrote nothing"
    );

    scripted.shutdown();
}
