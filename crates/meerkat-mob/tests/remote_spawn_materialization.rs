//! Multi-host mobs phase 3 — CONTROLLING-side `RequestMemberMaterialization`
//! realization against a SCRIPTED host (design-spec-compiler-dispatch §1 rows
//! I1–I12, `MaterializeServeMode::Scripted`).
//!
//! TDD-first: written against the phase-3 shapes named by the designs +
//! ADJUDICATIONS (ADJ-1 budget single carrier, ADJ-4 exactly-one-resend,
//! ADJ-6 workgraph observation, ADJ-7 placement threading, ADJ-15 operator
//! authority record); compiles once wave lanes A1/A2 land.
//!
//! Consolidations recorded here (same behavior = one test):
//!   * F T-L12 (local arms untouched)            → `local_spawn_*` below (== I2)
//!   * F T-L5 scripted twin (digest/engine echo)  → I4
//!   * F T-L3 scripted twin (retry dedup)         → I6
//!   * F T-L11 placement-admission reject matrix  → I3 (extended)
//!   * F T-F1 wire pin (budget_seed DELETED)      → I12
//!
//! Spec-compiler output facts (S U1/U3/U4/U6) are pinned through the PUBLIC
//! carrier — the captured `BridgeMaterializePayload` — never through compiler
//! internals; the in-crate `spec_compiler` mod-test twins are the A2 lane's.
//!
//! The OwnerBridgeSessionAbsent denial leg (I3) and the trust-install
//! ORDERING leg (I8) have no honest fixture-level construction; both are
//! machine-kernel-pinned (phase-1 `multi_host_machine.rs`) and in-crate
//! (A2 lane) respectively.

#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::time::Duration;

use meerkat_mob::AgentIdentity;
use meerkat_mob::MobError;
use meerkat_mob::machines::mob_machine::MobSpawnMemberAdmissionKind;
// Only the rows that read MobMachine's quiesce entry through the handle's
// test accessor name this feature; they build with `test-support` only.
#[cfg(feature = "test-support")]
use meerkat_mob::runtime::bridge_protocol::HOST_FEATURE_RETIREMENT_QUIESCE;
use meerkat_mob::runtime::bridge_protocol::{
    BridgeAdoptedFirstTurn, BridgeDeliveryRejectionCause, BridgeProtocolVersion,
    BridgeRejectionCause, HOST_FEATURE_ADOPTED_FIRST_TURN, MaterializeLaunchMode,
    PortableSystemPrompt, portable_member_spec_digest,
};
use support::{
    REAL_COMMS_TEST_LOCK, create_controlling_mob,
    create_controlling_mob_with_customizer_definition_and_storage, member_identity_of,
    placed_spawn_spec, spawn_peer_comms_endpoint, spawn_scripted_host_peer,
    spawn_scripted_member_turn_responder,
};

const SETTLE: Duration = Duration::from_secs(10);

/// Zero-tool dispatcher: the per-spawn external-tool PRESENCE fact is what
/// the denial arm observes, not the tool set.
struct EmptyDispatcher;

#[async_trait::async_trait]
impl meerkat_core::agent::AgentToolDispatcher for EmptyDispatcher {
    fn tools(&self) -> std::sync::Arc<[std::sync::Arc<meerkat_core::ToolDef>]> {
        Vec::new().into()
    }

    async fn dispatch(
        &self,
        call: meerkat_core::ToolCallView<'_>,
    ) -> Result<meerkat_core::ops::ToolDispatchOutcome, meerkat_core::error::ToolError> {
        Err(meerkat_core::error::ToolError::not_found(call.name))
    }
}

// ===========================================================================
// I1 — happy path: placement walks MaterializePending → scripted ack →
// CommitSpawnMembershipRemote publishes the roster FROM THE ACK
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn placed_spawn_materializes_via_bridge_and_commits_from_ack() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("i1-scripted-host").await;
    let controlling = create_controlling_mob("i1-remote-spawn").await;
    let report = controlling.bind_scripted(&scripted).await;

    let spawned = controlling
        .spawn_placed("worker", "b2", &report.host_id)
        .await
        .expect("placed spawn must commit from the scripted ack");
    assert_eq!(spawned.agent_identity, AgentIdentity::from("b2"));

    // Exactly ONE MaterializeMember; its digest is the machine-recorded
    // resolved digest (recompute over the carried spec must agree), and the
    // spec decodes with never-Inherit prompt/policy (S U3/U4 public-carrier
    // pins).
    let payloads = scripted.received_materialize_payloads();
    assert_eq!(payloads.len(), 1, "exactly one materialize send");
    let payload = &payloads[0];
    assert_eq!(payload.spec.agent_identity, "b2");
    assert_eq!(
        payload.spec_digest,
        portable_member_spec_digest(&payload.spec).expect("received spec digest recomputes"),
        "the carried digest must be the canonical digest of the carried spec"
    );
    assert!(
        matches!(
            payload.spec.overlay.system_prompt,
            PortableSystemPrompt::Set { .. }
        ) || matches!(
            payload.spec.overlay.system_prompt,
            PortableSystemPrompt::Disable
        ),
        "R3: the compiled overlay prompt is Set/Disable — Inherit is unrepresentable"
    );
    assert_eq!(payload.spec.mob_id, controlling.mob_id.to_string());
    assert_eq!(payload.spec.profile_name, "worker");
    assert!(
        matches!(payload.launch, MaterializeLaunchMode::Fresh {}),
        "fresh spawn maps to launch Fresh"
    );

    // Roster entry is live and the member exists NOWHERE locally: the remote
    // session binding is machine truth from the ack, never a local session.
    let members = controlling.handle.list_members().await;
    assert!(
        members.iter().any(|entry| entry.agent_identity == "b2"),
        "committed placed member must appear in the roster"
    );

    scripted.shutdown();
}

// ===========================================================================
// I2 — local arms untouched: placement-less spawn feeds REAL observations,
// local commit carries no ack fields (== F T-L12)
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn local_spawn_with_honest_observations_still_walks_local_arms() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("i2-scripted-host").await;
    let controlling = create_controlling_mob("i2-local-regression").await;
    controlling.bind_scripted(&scripted).await;

    // Placement-less spawn on the SAME mob (a bound host exists, so any
    // accidental remote routing would be observable at the scripted peer).
    let spec = meerkat_mob::SpawnMemberSpec::new("worker", "local-1");
    controlling
        .handle
        .spawn_spec(spec)
        .await
        .expect("local spawn must keep working with honest observations threaded");

    assert_eq!(
        scripted.materialize_count(),
        0,
        "a local spawn must never send MaterializeMember"
    );
    let members = controlling.handle.list_members().await;
    assert!(
        members
            .iter()
            .any(|entry| entry.agent_identity == "local-1"),
        "local member committed through the local arms"
    );

    scripted.shutdown();
}

// ===========================================================================
// I3 — shell denial feed (the input-feed-gap lesson): typed
// SpawnMemberAdmissionDenied, NOTHING materializes (== F T-L11 / T-F5(i))
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn placement_admission_denials_are_typed_and_materialize_nothing() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("i3-scripted-host").await;
    let controlling = create_controlling_mob("i3-denials").await;
    let report = controlling.bind_scripted(&scripted).await;

    // (i) secret-bearing shell env → SecretBearingShellEnv.
    let mut spec = placed_spawn_spec("worker", "dirty-env", &report.host_id);
    spec.shell_env = Some(std::collections::HashMap::from([(
        "SECRET_TOKEN".to_string(),
        "hunter2".to_string(),
    )]));
    let denied = controlling
        .handle
        .spawn_spec(spec)
        .await
        .expect_err("secret-bearing shell env must deny a placed spawn");
    assert!(
        matches!(
            denied,
            MobError::SpawnMemberAdmissionDenied {
                admission: MobSpawnMemberAdmissionKind::SecretBearingShellEnv,
            }
        ),
        "expected SecretBearingShellEnv denial, got {denied:?}"
    );

    // (ii) EXPLICIT workgraph assertion → NonPortableWorkgraphTools (ADJ-6:
    // the observation is the explicit resolved profile fact only).
    let denied = controlling
        .spawn_placed("workgrapher", "wg-remote", &report.host_id)
        .await
        .expect_err("explicit workgraph tools must deny a placed spawn");
    assert!(
        matches!(
            denied,
            MobError::SpawnMemberAdmissionDenied {
                admission: MobSpawnMemberAdmissionKind::NonPortableWorkgraphTools,
            }
        ),
        "expected NonPortableWorkgraphTools denial, got {denied:?}"
    );

    // (iii) placement names an UNBOUND host → HostNotBound (typed denial,
    // never a panic — garbage id included).
    let denied = controlling
        .spawn_placed("worker", "nowhere", "peer-not-a-bound-host")
        .await
        .expect_err("unbound placement must deny");
    assert!(
        matches!(
            denied,
            MobError::SpawnMemberAdmissionDenied {
                admission: MobSpawnMemberAdmissionKind::HostNotBound,
            }
        ),
        "expected HostNotBound denial, got {denied:?}"
    );

    // (iv) per-spawn external tools → NonPortablePerSpawnExternalTools.
    let mut spec = placed_spawn_spec("worker", "ext-tools", &report.host_id);
    spec.external_tools = Some(std::sync::Arc::new(EmptyDispatcher));
    let denied = controlling
        .handle
        .spawn_spec(spec)
        .await
        .expect_err("per-spawn external tools must deny a placed spawn");
    assert!(
        matches!(
            denied,
            MobError::SpawnMemberAdmissionDenied {
                admission: MobSpawnMemberAdmissionKind::NonPortablePerSpawnExternalTools,
            }
        ),
        "expected NonPortablePerSpawnExternalTools denial, got {denied:?}"
    );

    // Every denial fired BEFORE any wire dispatch and left no roster residue.
    assert_eq!(
        scripted.materialize_count(),
        0,
        "denied spawns must never materialize"
    );
    let members = controlling.handle.list_members().await;
    assert!(
        members.is_empty(),
        "denied spawns must leave no roster entry, got {members:?}"
    );

    scripted.shutdown();
}

// ===========================================================================
// I3b — placement and explicit backend/binding are mutually exclusive
// (DEC-P3-3: typed WiringError BEFORE any machine input)
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn placement_with_explicit_backend_is_a_typed_wiring_error() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("i3b-scripted-host").await;
    let controlling = create_controlling_mob("i3b-wiring").await;
    let report = controlling.bind_scripted(&scripted).await;

    let mut spec = placed_spawn_spec("worker", "conflicted", &report.host_id);
    spec.backend = Some(meerkat_mob::MobBackendKind::External);
    let error = controlling
        .handle
        .spawn_spec(spec)
        .await
        .expect_err("placement + explicit backend must be mutually exclusive");
    assert!(
        matches!(error, MobError::WiringError(_)),
        "expected typed WiringError, got {error:?}"
    );
    assert_eq!(scripted.materialize_count(), 0);

    scripted.shutdown();
}

// ===========================================================================
// I4 — digest echo mismatch / engine-version mismatch refuse the commit
// (machine guards spec_digest_echo_matches / engine_version_matches_bound_host)
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn doctored_ack_digest_or_engine_version_never_commits() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("i4-scripted-host").await;
    let controlling = create_controlling_mob("i4-echo-mismatch").await;
    let report = controlling.bind_scripted(&scripted).await;

    scripted.echo_wrong_digest_next_materialize();
    let error = controlling
        .spawn_placed("worker", "b2", &report.host_id)
        .await
        .expect_err("a doctored spec_digest echo must refuse the commit");
    let rendered = format!("{error:?}");
    assert!(
        rendered.contains("digest"),
        "the typed error names the digest mismatch, got {rendered}"
    );
    assert!(
        controlling.handle.list_members().await.is_empty(),
        "no roster entry may exist after a refused commit"
    );
    assert!(
        scripted.scripted_member_rows().is_empty(),
        "digest mismatch compensation must release the exact host member before returning"
    );
    assert!(
        scripted
            .received_release_payloads()
            .iter()
            .any(|payload| payload.agent_identity == "b2"),
        "digest mismatch compensation must issue an exact host release"
    );
    assert!(
        controlling
            .storage_metadata
            .load_placed_spawn(&controlling.mob_id, "b2")
            .await
            .expect("load digest-mismatch carrier")
            .is_none(),
        "digest mismatch compensation must delete the exact Pending carrier"
    );

    // Engine-version twin (§15 R8: HostEngineVersionChanged-class failure).
    scripted.echo_engine_version_next_materialize("some-other-engine");
    let error = controlling
        .spawn_placed("worker", "b2-again", &report.host_id)
        .await
        .expect_err("an ack naming a different engine version must refuse the commit");
    let rendered = format!("{error:?}");
    assert!(
        rendered.contains("engine"),
        "the typed error names the engine-version mismatch, got {rendered}"
    );
    assert!(controlling.handle.list_members().await.is_empty());
    assert!(
        scripted.scripted_member_rows().is_empty(),
        "engine mismatch compensation must release the exact host member before returning"
    );
    assert!(
        scripted
            .received_release_payloads()
            .iter()
            .any(|payload| payload.agent_identity == "b2-again"),
        "engine mismatch compensation must issue an exact host release"
    );
    assert!(
        controlling
            .storage_metadata
            .load_placed_spawn(&controlling.mob_id, "b2-again")
            .await
            .expect("load engine-mismatch carrier")
            .is_none(),
        "engine mismatch compensation must delete the exact Pending carrier"
    );

    scripted.shutdown();
}

// ===========================================================================
// I5 — typed host reject: terminal class, NO resend, failure recorded from
// the wire cause tag (DEC-P3-7), abort clears the rung
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn typed_host_reject_aborts_without_resend_and_carries_the_cause() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("i5-scripted-host").await;
    let controlling = create_controlling_mob("i5-typed-reject").await;
    let report = controlling.bind_scripted(&scripted).await;

    scripted.reject_next_materialize(
        BridgeRejectionCause::ModelUnresolvable {
            model: "claude-haiku-4-5-20251001".to_string(),
        },
        "injected: model unknown on scripted host",
    );
    scripted.fail_next_release(
        BridgeRejectionCause::Unsupported,
        "unknown old-binding tuple",
    );
    let status_count_before_cleanup = scripted.host_status_count();
    let error = controlling
        .spawn_placed("worker", "b2", &report.host_id)
        .await
        .expect_err("a typed host reject must fail the spawn");
    let rendered = format!("{error:?}");
    assert!(
        rendered.contains("ModelUnresolvable") || rendered.contains("model_unresolvable"),
        "the spawner-visible error carries the wire cause, got {rendered}"
    );
    assert_eq!(
        scripted.materialize_count(),
        1,
        "a terminal-class reject must NOT be resent (ADJ-4: resend only on timeout/Unavailable)"
    );
    assert_eq!(
        scripted.release_count(),
        1,
        "UnknownMember cleanup rejection must not be retried before exact absence proof",
    );
    assert!(
        scripted.host_status_count() > status_count_before_cleanup,
        "authenticated Unsupported/UnknownMember must advance to HostStatus exact-absence certification",
    );
    assert!(controlling.handle.list_members().await.is_empty());

    scripted.shutdown();
}

// ===========================================================================
// I6 — reply-lost retry idempotence: exactly ONE resend at the SAME tuple,
// byte-identical payloads, dedup replay commits (ADJ-4)
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn dropped_reply_resends_once_at_the_same_idempotency_tuple() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("i6-scripted-host").await;
    let controlling = create_controlling_mob("i6-retry").await;
    let report = controlling.bind_scripted(&scripted).await;

    scripted.drop_next_materialize_replies(1);
    controlling
        .spawn_placed("worker", "b2", &report.host_id)
        .await
        .expect("the single resend must converge through the host dedup replay");

    let payloads = scripted.received_materialize_payloads();
    assert_eq!(payloads.len(), 2, "original send + exactly one resend");
    assert_eq!(
        payloads[0], payloads[1],
        "the resend rides the SAME (identity, generation, fence) tuple, digest and spec bytes"
    );
    let members = controlling.handle.list_members().await;
    assert_eq!(
        members
            .iter()
            .filter(|entry| entry.agent_identity == "b2")
            .count(),
        1,
        "exactly one roster entry despite two sends"
    );

    scripted.shutdown();
}

// ===========================================================================
// I7 — timeout exhaustion → RecordMemberMaterializationFailure + abort +
// documented orphan seed, then convergence through the shared HostStatus
// sweep (sibling row `host_orphan_reconciliation.rs`)
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn exhausted_resend_budget_aborts_typed_and_reconciles_the_orphan_seed() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("i7-scripted-host").await;
    let controlling = create_controlling_mob("i7-timeout").await;
    let report = controlling.bind_scripted(&scripted).await;

    // Both the original send and the single ADJ-4 resend lose their replies.
    scripted.drop_next_materialize_replies(2);
    let error = controlling
        .spawn_placed("worker", "b2", &report.host_id)
        .await
        .expect_err("exhausted resend budget must fail the spawn typed");
    let rendered = format!("{error:?}");
    assert!(
        rendered.contains("timeout") || rendered.contains("Timeout"),
        "the typed failure carries the materialize_timeout class, got {rendered}"
    );

    assert_eq!(
        scripted.materialize_count(),
        2,
        "exactly one resend before exhaustion (ADJ-4)"
    );
    let materialize = scripted.received_materialize_payloads();
    assert_eq!(materialize.len(), 2);
    assert_eq!(
        materialize[0], materialize[1],
        "the one resend preserves the exact idempotency tuple"
    );
    assert!(
        controlling.handle.list_members().await.is_empty(),
        "the aborted spawn must leave no roster entry"
    );
    // The host recorded the build, but the shared periodic sweep may reclaim
    // it before the 2x60s materialize timeout returns to this task. Prove the
    // orphan seed by the exact release receipt rather than a timing-sensitive
    // intermediate inventory row.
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
    .expect("the shared HostStatus sweep reconciles the orphan seed");
    let releases = scripted.received_release_payloads();
    assert_eq!(
        releases.len(),
        1,
        "the orphan seed is released exactly once"
    );
    assert_eq!(
        releases[0].agent_identity,
        materialize[0].spec.agent_identity
    );
    assert_eq!(releases[0].generation, materialize[0].generation);
    assert_eq!(releases[0].fence_token, materialize[0].fence_token);
    assert!(scripted.scripted_member_rows().is_empty());

    scripted.shutdown();
}

// ===========================================================================
// I9 — operator-authority projection: only the canonical COMMITTED carrier
// projects member authority; Pending/aborted attempts never grant.
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn operator_authority_record_written_for_mob_tools_and_cleared_on_abort() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("i9-scripted-host").await;
    let controlling = create_controlling_mob("i9-authority-record").await;
    let report = controlling.bind_scripted(&scripted).await;

    // tools.mob = true ("worker" profile) → record present after commit.
    controlling
        .spawn_placed("worker", "b2", &report.host_id)
        .await
        .expect("placed spawn commits");
    let b2_record = controlling
        .storage_metadata
        .load_committed_placed_member_operator_authority(&controlling.mob_id, "b2", 0)
        .await
        .expect("load committed member operator authority")
        .expect("tools.mob=true placed member must have a durable operator-authority record");
    // The record projects the MINTED context facts verbatim (plan §15.4;
    // design-S §3.2: mint via the build.rs resolve_profile_mob_operator_access
    // path). The frozen generated mint (`ResolveMobOperatorCreateAuthority`)
    // grants create + profile-mutation authority for `tools.mob = true`, and
    // the default spawn-profile grant covers the definition's profile names.
    assert!(
        b2_record.can_create_mobs && b2_record.can_mutate_profiles,
        "the record mirrors the generated create-authority mint"
    );
    assert!(
        b2_record
            .spawn_profile_scope
            .get(controlling.mob_id.as_str())
            .is_some_and(|profiles| profiles.contains("worker")),
        "the default spawn-profile grant covers the definition's profiles"
    );

    // tools.mob = false → NO record.
    controlling
        .spawn_placed("quiet-worker", "b3", &report.host_id)
        .await
        .expect("quiet placed spawn commits");
    let b3_record = controlling
        .storage_metadata
        .load_committed_placed_member_operator_authority(&controlling.mob_id, "b3", 0)
        .await
        .expect("load quiet member operator authority");
    assert!(
        b3_record.is_none(),
        "tools.mob=false must write no operator-authority record"
    );

    // Abort path deletes the record: a typed TERMINAL host reject on a
    // mob-tools spawn. (`Unavailable` is ADJ-4 resend-class — the single
    // resend would legitimately commit against the recovered host.)
    scripted.reject_next_materialize(BridgeRejectionCause::Internal, "injected reject");
    let _ = controlling
        .spawn_placed("worker", "b4", &report.host_id)
        .await
        .expect_err("rejected spawn aborts");
    let b4_record = controlling
        .storage_metadata
        .load_committed_placed_member_operator_authority(&controlling.mob_id, "b4", 0)
        .await
        .expect("load aborted member operator authority");
    assert!(
        b4_record.is_none(),
        "the abort path must leave the operator-authority record deleted"
    );

    scripted.shutdown();
}

// ===========================================================================
// I10 — cancellation: mob destroy with a materialize dispatch in flight
// aborts the pending spawn at the MaterializePending rung
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn destroy_with_materialize_in_flight_aborts_the_pending_spawn() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("i10-scripted-host").await;
    let controlling = create_controlling_mob("i10-cancel").await;
    let report = controlling.bind_scripted(&scripted).await;

    // Park the dispatch: both replies dropped, so the spawn sits in its
    // send/resend window while destroy runs.
    scripted.drop_next_materialize_replies(2);
    let handle = controlling.handle.clone();
    let host_id = report.host_id.clone();
    let spawn_task = tokio::spawn(async move {
        handle
            .spawn_spec(support::placed_spawn_spec("worker", "b2", &host_id))
            .await
    });
    // Give the dispatch a chance to leave (notify-driven would be better but
    // the scripted peer records receipt synchronously with serving).
    tokio::time::timeout(SETTLE, async {
        loop {
            if scripted.materialize_count() > 0 {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("materialize dispatch observed");

    controlling
        .handle
        .destroy()
        .await
        .expect("destroy with a spawn in flight must complete");
    let spawn_result = spawn_task.await.expect("spawn task joins");
    assert!(
        spawn_result.is_err(),
        "the in-flight spawn must fail typed on destroy, got {spawn_result:?}"
    );

    scripted.shutdown();
}

// ===========================================================================
// I11 — launch mapping: Resume{id} + placement rides the payload and skips
// the local resume fast-path; Fork + placement collapses to launch Fresh
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn launch_modes_map_to_wire_launch_without_local_probes() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("i11-scripted-host").await;
    let controlling = create_controlling_mob("i11-launch").await;
    let report = controlling.bind_scripted(&scripted).await;

    // Resume of a session id that exists NOWHERE on the controlling host:
    // had the local resume fast-path run, this spawn would fail on the local
    // probe — success + the payload shape IS the pin (validation is
    // realm-local to the member host, A6).
    let remote_session = meerkat_core::SessionId::new();
    let mut spec = support::placed_spawn_spec("worker", "resumer", &report.host_id);
    spec.launch_mode = meerkat_mob::launch::MemberLaunchMode::Resume {
        bridge_session_id: remote_session.clone(),
        resume_from_role: None,
    };
    controlling
        .handle
        .spawn_spec(spec)
        .await
        .expect("placed resume spawn must not consult the local session store");
    let payloads = scripted.received_materialize_payloads();
    let resume_payload = payloads
        .iter()
        .find(|payload| payload.spec.agent_identity == "resumer")
        .expect("resume materialize payload");
    assert!(
        matches!(
            &resume_payload.launch,
            MaterializeLaunchMode::Resume { session_id, .. } if *session_id == remote_session.to_string()
        ),
        "Resume launch rides the payload verbatim, got {:?}",
        resume_payload.launch
    );

    // Fork from a LOCAL source member collapses to launch Fresh on the wire
    // (§19.L2: fork is prompt text by the time it leaves the controlling
    // host; the rendered-fork-prompt content pin is the ladder file's).
    controlling
        .handle
        .spawn_spec(meerkat_mob::SpawnMemberSpec::new("worker", "fork-source"))
        .await
        .expect("local fork source spawns");
    let mut spec = support::placed_spawn_spec("worker", "forked", &report.host_id);
    spec.launch_mode = meerkat_mob::launch::MemberLaunchMode::Fork {
        source_member_id: AgentIdentity::from("fork-source"),
        fork_context: meerkat_mob::launch::ForkContext::default(),
    };
    controlling
        .handle
        .spawn_spec(spec)
        .await
        .expect("placed fork spawn commits");
    let payloads = scripted.received_materialize_payloads();
    let fork_payload = payloads
        .iter()
        .find(|payload| payload.spec.agent_identity == "forked")
        .expect("fork materialize payload");
    assert!(
        matches!(fork_payload.launch, MaterializeLaunchMode::Fresh {}),
        "Fork is unrepresentable on this wire — it collapses to Fresh, got {:?}",
        fork_payload.launch
    );

    scripted.shutdown();
}

// ===========================================================================
// I12 — budget single carrier (ADJ-1): the compiled overlay carries the spec
// budget; the payload struct has NO budget_seed (deny_unknown_fields reject)
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn budget_rides_the_digest_covered_overlay_and_nowhere_else() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("i12-scripted-host").await;
    // The label must not contain the "budget" token: the mob id is embedded
    // verbatim in the payload (spec.mob_id, authority-context scope key,
    // supervisor name) and would inflate the single-carrier substring count
    // below with non-budget matches.
    let controlling = create_controlling_mob("i12-single-carrier").await;
    let report = controlling.bind_scripted(&scripted).await;

    let limits = meerkat_core::BudgetLimits {
        max_tokens: None,
        max_duration: None,
        max_turn_duration: None,
        max_tool_calls: Some(1),
    };
    let mut spec = support::placed_spawn_spec("worker", "b2", &report.host_id);
    spec.budget_limits = Some(limits.clone());
    controlling
        .handle
        .spawn_spec(spec)
        .await
        .expect("budgeted placed spawn commits");

    let payloads = scripted.received_materialize_payloads();
    let payload = payloads
        .iter()
        .find(|payload| payload.spec.agent_identity == "b2")
        .expect("budgeted materialize payload");
    assert_eq!(
        payload.spec.overlay.budget_limits.as_ref(),
        Some(&limits),
        "the spec budget lands in the digest-covered overlay (single carrier)"
    );
    // The serialized payload carries NO second budget value anywhere outside
    // the overlay: the only "budget" token in the JSON is the overlay field.
    let raw = serde_json::to_value(payload).expect("payload serializes");
    let rendered = raw.to_string();
    assert_eq!(
        rendered.matches("budget").count(),
        1,
        "exactly one budget carrier on the wire, got payload {rendered}"
    );

    // ADJ-1 wire pin (the BudgetSplitPolicy absence-pin pattern): a payload
    // carrying the DELETED `budget_seed` field must fail decode.
    let mut smuggled = raw;
    smuggled.as_object_mut().expect("payload object").insert(
        "budget_seed".to_string(),
        serde_json::json!({ "max_tool_calls": 9 }),
    );
    let decode: Result<meerkat_mob::runtime::bridge_protocol::BridgeMaterializePayload, _> =
        serde_json::from_value(smuggled);
    assert!(
        decode.is_err(),
        "BridgeMaterializePayload must deny_unknown_fields-reject the deleted budget_seed"
    );

    scripted.shutdown();
}

// ===========================================================================
// A turn-driven placed spawn with an initial message delivers that message
// through the placed delivery lane an ordinary member send uses.
// ===========================================================================

/// A scripted member endpoint for `identity`: the scripted host's acks name
/// it, and its responder records and answers member-addressed deliveries.
async fn scripted_member(
    scripted: &support::ScriptedHostPeer,
    identity: &str,
    endpoint_name: &str,
) -> support::ScriptedMemberTurnResponder {
    let member_endpoint =
        std::sync::Arc::new(spawn_peer_comms_endpoint(endpoint_name, true, None).await);
    let responder = spawn_scripted_member_turn_responder(std::sync::Arc::clone(&member_endpoint));
    scripted.script_member_identity(identity, member_identity_of(&member_endpoint));
    scripted.bind_member_endpoint(identity, member_endpoint);
    responder
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_driven_placed_spawn_delivers_its_initial_message_once() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("turn-driven-initial-host").await;
    let member = scripted_member(&scripted, "td-initial", "turn-driven-initial-member").await;
    let controlling = create_controlling_mob("turn-driven-initial-message").await;
    let report = controlling.bind_scripted(&scripted).await;
    let message = "PLACED_INITIAL_MESSAGE token-sigma";

    let spec = placed_spawn_spec("worker", "td-initial", &report.host_id)
        .with_runtime_mode(meerkat_mob::MobRuntimeMode::TurnDriven)
        .with_initial_message(message.to_string());
    let spawned = tokio::time::timeout(SETTLE, controlling.handle.spawn_spec(spec))
        .await
        .expect("the placed spawn settles")
        .expect("a turn-driven placed spawn with an initial message commits");
    assert_eq!(spawned.agent_identity, AgentIdentity::from("td-initial"));

    let deliveries = member.received_deliveries();
    assert_eq!(
        deliveries.len(),
        1,
        "the initial message is delivered to the member exactly once"
    );
    let delivery = &deliveries[0];
    assert!(
        delivery.content.text_content().contains(message),
        "the delivery carries the initial message: {:?}",
        delivery.content
    );
    let materialized = scripted.received_materialize_payloads();
    let expected_member = delivery
        .expected_member
        .as_ref()
        .expect("a placed delivery names the exact member incarnation");
    assert_eq!(expected_member.generation, materialized[0].generation);
    assert_eq!(expected_member.fence_token, materialized[0].fence_token);
    assert_eq!(member.admitted_delivery_count(), 1);

    member.shutdown();
    scripted.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_initial_message_fails_the_turn_driven_placed_spawn_and_settles() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("turn-driven-refused-host").await;
    let member = scripted_member(&scripted, "td-refused", "turn-driven-refused-member").await;
    member.refuse_next_delivery("scripted delivery refusal");
    let controlling = create_controlling_mob("turn-driven-refused-message").await;
    let report = controlling.bind_scripted(&scripted).await;
    let message = "PLACED_INITIAL_MESSAGE token-rho";

    let spec = placed_spawn_spec("worker", "td-refused", &report.host_id)
        .with_runtime_mode(meerkat_mob::MobRuntimeMode::TurnDriven)
        .with_initial_message(message.to_string());
    let error = tokio::time::timeout(SETTLE, controlling.handle.spawn_spec(spec))
        .await
        .expect("the placed spawn settles")
        .expect_err("a refused initial message fails the spawn");
    assert!(
        matches!(
            &error,
            MobError::BridgeDeliveryRejected { cause, .. }
                if matches!(
                    cause.as_ref(),
                    BridgeDeliveryRejectionCause::Internal { detail }
                        if detail == "scripted delivery refusal"
                )
        ),
        "the spawn fails with the member's typed delivery refusal, got {error:?}"
    );
    let deliveries = member.received_deliveries();
    assert_eq!(
        deliveries.len(),
        1,
        "the refused initial message was delivered once and not resent"
    );
    assert!(deliveries[0].content.text_content().contains(message));

    // The spawn's compensation settles: the member leaves the roster and its
    // host releases the materialized member exactly once.
    tokio::time::timeout(SETTLE, async {
        loop {
            if scripted.scripted_member_rows().is_empty()
                && !scripted.received_release_payloads().is_empty()
                && controlling.handle.list_members().await.is_empty()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the failed spawn's compensation settles");
    let releases = scripted.received_release_payloads();
    assert_eq!(releases.len(), 1, "the member is released exactly once");
    assert_eq!(releases[0].agent_identity, "td-refused");

    // A graph-scoped lifecycle control proceeds after that settlement.
    tokio::time::timeout(SETTLE, controlling.handle.stop())
        .await
        .expect("stop proceeds after the compensation settled")
        .expect("stop succeeds");
    tokio::time::timeout(SETTLE, controlling.handle.resume())
        .await
        .expect("resume proceeds after the compensation settled")
        .expect("resume succeeds");

    // The identity can be spawned again, and its initial message is delivered.
    let again = "PLACED_INITIAL_MESSAGE token-rho-again";
    let spec = placed_spawn_spec("worker", "td-refused", &report.host_id)
        .with_runtime_mode(meerkat_mob::MobRuntimeMode::TurnDriven)
        .with_initial_message(again.to_string());
    tokio::time::timeout(SETTLE, controlling.handle.spawn_spec(spec))
        .await
        .expect("the second placed spawn settles")
        .expect("the identity can be spawned again");
    let deliveries = member.received_deliveries();
    assert_eq!(deliveries.len(), 2);
    assert!(deliveries[1].content.text_content().contains(again));
    assert_eq!(member.admitted_delivery_count(), 1);

    member.shutdown();
    scripted.shutdown();
}

/// A PLACED SPAWN THAT IS UNDONE ASKS THE MEMBER'S HOST TO QUIESCE IT, ONCE.
/// The undoing of a failed spawn retires the member, cleans its peers' trust
/// in phases of its own and enters the retirement's stages only at the
/// ingress detach, with no runtime quiesce before it. For a placed member
/// it asks the host for the quiesce before those trust phases and not again
/// at the detach: a host that lists the feature is sent exactly one
/// `quiesce_member`, before its `release_member`; a host that does not is
/// sent none and the undoing goes on; and in both cases the member leaves
/// the roster, is released once, and MobMachine keeps no entry for it.
#[tokio::test(flavor = "multi_thread")]
#[cfg(feature = "test-support")]
async fn a_placed_spawn_that_is_undone_asks_its_host_for_the_retirement_quiesce() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    for (label, mode, quiesces) in [
        (
            "undone-quiesce-served",
            support::ScriptedV7Mode::Features(vec![HOST_FEATURE_RETIREMENT_QUIESCE.to_string()]),
            1,
        ),
        (
            "undone-quiesce-unserved",
            support::ScriptedV7Mode::BeforeV7,
            0,
        ),
    ] {
        let scripted = spawn_scripted_host_peer(&format!("{label}-host")).await;
        let member = scripted_member(&scripted, "td-undone", &format!("{label}-member")).await;
        member.refuse_next_delivery("scripted delivery refusal");
        let controlling = create_controlling_mob(label).await;
        let report = controlling.bind_scripted(&scripted).await;
        scripted.serve_v7(mode);
        scripted.script_quiesce_outcome(Some("settled"));

        let spec = placed_spawn_spec("worker", "td-undone", &report.host_id)
            .with_runtime_mode(meerkat_mob::MobRuntimeMode::TurnDriven)
            .with_initial_message("PLACED_INITIAL_MESSAGE token-tau".to_string());
        tokio::time::timeout(SETTLE, controlling.handle.spawn_spec(spec))
            .await
            .expect("the placed spawn settles")
            .expect_err("a refused initial message fails the spawn");
        tokio::time::timeout(SETTLE, async {
            loop {
                if scripted.scripted_member_rows().is_empty()
                    && !scripted.received_release_payloads().is_empty()
                    && controlling.handle.list_members().await.is_empty()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{label}: the failed spawn's compensation settles"));

        let kinds = scripted.received_command_kinds();
        let asked: Vec<usize> = kinds
            .iter()
            .enumerate()
            .filter(|(_, kind)| *kind == "quiesce_member")
            .map(|(at, _)| at)
            .collect();
        assert_eq!(
            asked.len(),
            quiesces,
            "{label}: the commands the host received: {kinds:?}"
        );
        let released = kinds
            .iter()
            .position(|kind| kind == "release_member")
            .unwrap_or_else(|| panic!("{label}: the host was asked to release: {kinds:?}"));
        assert!(
            asked.iter().all(|at| *at < released),
            "{label}: the quiesce stands before the release: {kinds:?}"
        );
        assert_eq!(scripted.received_release_payloads().len(), 1, "{label}");
        assert_eq!(
            controlling.handle.placed_retirement_quiesce_for_test(),
            Vec::new(),
            "{label}: MobMachine keeps no entry for the undone member"
        );

        member.shutdown();
        scripted.shutdown();
    }
}

/// AN UNDONE PLACED SPAWN ASKS FOR THE QUIESCE BEFORE IT CLEANS ITS PEERS'
/// TRUST. The definition wires the spawned member to a placed peer, so the
/// spawn installs trust between the two before its first turn fails. The
/// undoing takes that trust away in phases of its own, before it reaches
/// the retirement's stages, so MobMachine marks the placed member retiring
/// ahead of them and the host is asked first: it is sent its one
/// `quiesce_member` after the trust was installed and before the first
/// `remove_peer_trust` and the `release_member`. The peer stays in the
/// roster, the member is released once, and MobMachine keeps no entry.
#[tokio::test(flavor = "multi_thread")]
#[cfg(feature = "test-support")]
async fn an_undone_placed_spawn_asks_for_the_quiesce_before_it_cleans_its_peers_trust() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("undone-wired-host").await;
    let peer = scripted_member(&scripted, "c3", "undone-wired-peer").await;
    let member = scripted_member(&scripted, "td-wired", "undone-wired-member").await;
    member.refuse_next_delivery("scripted delivery refusal");
    let controlling =
        support::create_controlling_mob_with_definition("undone-wired", |definition| {
            definition
                .wiring
                .role_wiring
                .push(meerkat_mob::definition::RoleWiringRule {
                    a: meerkat_mob::ProfileName::from("worker"),
                    b: meerkat_mob::ProfileName::from("quiet-worker"),
                });
        })
        .await;
    let report = controlling.bind_scripted(&scripted).await;
    controlling
        .spawn_placed("quiet-worker", "c3", &report.host_id)
        .await
        .expect("the peer is placed");
    scripted.serve_v7(support::ScriptedV7Mode::Features(vec![
        HOST_FEATURE_RETIREMENT_QUIESCE.to_string(),
    ]));
    scripted.script_quiesce_outcome(Some("settled"));
    let before = scripted.received_command_kinds().len();

    let spec = placed_spawn_spec("worker", "td-wired", &report.host_id)
        .with_runtime_mode(meerkat_mob::MobRuntimeMode::TurnDriven)
        .with_initial_message("PLACED_INITIAL_MESSAGE token-upsilon".to_string());
    tokio::time::timeout(SETTLE, controlling.handle.spawn_spec(spec))
        .await
        .expect("the placed spawn settles")
        .expect_err("a refused initial message fails the spawn");
    tokio::time::timeout(SETTLE, async {
        loop {
            let members = controlling.handle.list_members().await;
            if !scripted.received_release_payloads().is_empty()
                && members.len() == 1
                && members[0].agent_identity == AgentIdentity::from("c3")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the failed spawn's compensation settles and the peer stays");

    let kinds = scripted.received_command_kinds()[before..].to_vec();
    let at = |kind: &str| -> Vec<usize> {
        kinds
            .iter()
            .enumerate()
            .filter(|(_, received)| *received == kind)
            .map(|(at, _)| at)
            .collect()
    };
    let installed = at("install_peer_trust");
    let asked = at("quiesce_member");
    let removed = at("remove_peer_trust");
    let released = at("release_member");
    assert_eq!(
        (asked.len(), released.len()),
        (1, 1),
        "one quiesce and one release: {kinds:?}"
    );
    assert!(
        !installed.is_empty() && !removed.is_empty(),
        "the spawn wired the two members and its undoing unwires them: {kinds:?}"
    );
    assert!(
        installed[0] < asked[0] && asked[0] < removed[0] && asked[0] < released[0],
        "the quiesce stands after the trust was installed and before the first trust \
         removal and the release: {kinds:?}"
    );
    let releases = scripted.received_release_payloads();
    assert_eq!(releases.len(), 1);
    assert_eq!(releases[0].agent_identity, "td-wired");
    assert_eq!(
        controlling.handle.placed_retirement_quiesce_for_test(),
        Vec::new(),
        "MobMachine keeps no entry for the undone member"
    );

    member.shutdown();
    peer.shutdown();
    scripted.shutdown();
}

/// AN UNDOING WHOSE HOST DOES NOT ANSWER THE QUIESCE ENDS INCOMPLETE, AND A
/// RETIRE OF THE MEMBER FINISHES IT. The host lists the feature and never
/// answers the command. The undoing records no outcome and ends its attempt:
/// the spawn's error says the rollback stays owned, the host was sent one
/// `quiesce_member` and neither a `remove_peer_trust` nor a
/// `release_member`, and MobMachine holds the entry as requested. Once the
/// host answers, a retire of the member takes the undoing up again: the
/// host is asked, the peer's trust is removed, the member is released once
/// and the peer stays.
#[tokio::test(flavor = "multi_thread")]
#[cfg(feature = "test-support")]
async fn an_undone_placed_spawn_whose_host_does_not_answer_ends_incomplete_and_a_retire_finishes_it()
 {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("undone-silent-host").await;
    let peer = scripted_member(&scripted, "c3", "undone-silent-peer").await;
    let member = scripted_member(&scripted, "td-silent", "undone-silent-member").await;
    member.refuse_next_delivery("scripted delivery refusal");
    let controlling =
        support::create_controlling_mob_with_definition("undone-silent", |definition| {
            definition
                .wiring
                .role_wiring
                .push(meerkat_mob::definition::RoleWiringRule {
                    a: meerkat_mob::ProfileName::from("worker"),
                    b: meerkat_mob::ProfileName::from("quiet-worker"),
                });
        })
        .await;
    let report = controlling.bind_scripted(&scripted).await;
    controlling
        .spawn_placed("quiet-worker", "c3", &report.host_id)
        .await
        .expect("the peer is placed");
    scripted.serve_v7(support::ScriptedV7Mode::Features(vec![
        HOST_FEATURE_RETIREMENT_QUIESCE.to_string(),
    ]));
    scripted.script_quiesce_outcome(None);
    let before = scripted.received_command_kinds().len();
    let count = |kinds: &[String], kind: &str| kinds.iter().filter(|k| *k == kind).count();
    let long = Duration::from_secs(60);

    let spec = placed_spawn_spec("worker", "td-silent", &report.host_id)
        .with_runtime_mode(meerkat_mob::MobRuntimeMode::TurnDriven)
        .with_initial_message("PLACED_INITIAL_MESSAGE token-phi".to_string());
    let error = tokio::time::timeout(long, controlling.handle.spawn_spec(spec))
        .await
        .expect("the placed spawn settles")
        .expect_err("a refused initial message fails the spawn");
    let text = error.to_string();
    assert!(
        text.contains("rollback remains owned for retry")
            && text.contains("did not answer the retirement quiesce"),
        "the spawn's error says the undoing is incomplete and why: {text}"
    );
    let first = scripted.received_command_kinds()[before..].to_vec();
    assert_eq!(
        (
            count(&first, "quiesce_member"),
            count(&first, "remove_peer_trust"),
            count(&first, "release_member"),
        ),
        (1, 0, 0),
        "the first attempt asked once and cleaned nothing: {first:?}"
    );
    assert_eq!(
        controlling.handle.placed_retirement_quiesce_for_test(),
        vec![meerkat_mob::machines::mob_machine::PlacedRetirementQuiesce::Requested],
        "MobMachine holds no outcome for the member"
    );

    scripted.script_quiesce_outcome(Some("settled"));
    let second_from = scripted.received_command_kinds().len();
    tokio::time::timeout(
        long,
        controlling.handle.retire(AgentIdentity::from("td-silent")),
    )
    .await
    .expect("the retire settles")
    .expect("a retire of the member finishes the undoing");
    tokio::time::timeout(long, async {
        loop {
            let members = controlling.handle.list_members().await;
            if !scripted.received_release_payloads().is_empty()
                && members.len() == 1
                && members[0].agent_identity == AgentIdentity::from("c3")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the undoing settles and the peer stays");
    let second = scripted.received_command_kinds()[second_from..].to_vec();
    let at = |kind: &str| second.iter().position(|k| k == kind);
    assert_eq!(count(&second, "quiesce_member"), 1, "{second:?}");
    assert!(
        at("quiesce_member") < at("remove_peer_trust")
            && at("remove_peer_trust").is_some()
            && at("remove_peer_trust") < at("release_member"),
        "the second attempt asks, then removes the trust, then releases: {second:?}"
    );
    assert_eq!(scripted.received_release_payloads().len(), 1);
    assert_eq!(
        controlling.handle.placed_retirement_quiesce_for_test(),
        Vec::new(),
        "MobMachine keeps no entry for the undone member"
    );

    member.shutdown();
    peer.shutdown();
    scripted.shutdown();
}

/// A DESTROY OF A MOB THAT HOLDS A PLACED MEMBER ALREADY RETIRING WITH NO
/// OUTCOME COMPLETES. The undoing of a failed placed spawn ended incomplete
/// at a host that did not answer: the member is retiring, still wired to its
/// peer, and MobMachine holds its quiesce as requested. The host answers
/// again and the mob is destroyed: the destroy asks the host for each of the
/// two members, releases both and completes.
#[tokio::test(flavor = "multi_thread")]
#[cfg(feature = "test-support")]
async fn a_destroy_of_a_mob_with_a_placed_member_retiring_without_an_outcome_completes() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("destroy-unresolved-host").await;
    let peer = scripted_member(&scripted, "c3", "destroy-unresolved-peer").await;
    let member = scripted_member(&scripted, "td-held", "destroy-unresolved-member").await;
    member.refuse_next_delivery("scripted delivery refusal");
    let controlling =
        support::create_controlling_mob_with_definition("destroy-unresolved", |definition| {
            definition
                .wiring
                .role_wiring
                .push(meerkat_mob::definition::RoleWiringRule {
                    a: meerkat_mob::ProfileName::from("worker"),
                    b: meerkat_mob::ProfileName::from("quiet-worker"),
                });
        })
        .await;
    let report = controlling.bind_scripted(&scripted).await;
    controlling
        .spawn_placed("quiet-worker", "c3", &report.host_id)
        .await
        .expect("the peer is placed");
    scripted.serve_v7(support::ScriptedV7Mode::Features(vec![
        HOST_FEATURE_RETIREMENT_QUIESCE.to_string(),
    ]));
    scripted.script_quiesce_outcome(None);
    let long = Duration::from_secs(60);
    let spec = placed_spawn_spec("worker", "td-held", &report.host_id)
        .with_runtime_mode(meerkat_mob::MobRuntimeMode::TurnDriven)
        .with_initial_message("PLACED_INITIAL_MESSAGE token-chi".to_string());
    tokio::time::timeout(long, controlling.handle.spawn_spec(spec))
        .await
        .expect("the placed spawn settles")
        .expect_err("a refused initial message fails the spawn");
    assert_eq!(
        controlling.handle.placed_retirement_quiesce_for_test(),
        vec![meerkat_mob::machines::mob_machine::PlacedRetirementQuiesce::Requested],
        "the undone member is retiring and its quiesce has no outcome"
    );

    scripted.script_quiesce_outcome(Some("settled"));
    let from = scripted.received_command_kinds().len();
    tokio::time::timeout(long, controlling.handle.destroy())
        .await
        .expect("the destroy settles")
        .expect("the destroy completes");
    let kinds = scripted.received_command_kinds()[from..].to_vec();
    assert_eq!(
        (
            kinds.iter().filter(|k| *k == "quiesce_member").count(),
            scripted.received_release_payloads().len(),
        ),
        (2, 2),
        "each member's host is asked once and each member is released: {kinds:?}"
    );

    member.shutdown();
    peer.shutdown();
    scripted.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_driven_placed_spawn_without_a_message_sends_no_delivery() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("turn-driven-idle-host").await;
    let member = scripted_member(&scripted, "td-idle", "turn-driven-idle-member").await;
    let controlling = create_controlling_mob("turn-driven-idle").await;
    let report = controlling.bind_scripted(&scripted).await;

    let spec = placed_spawn_spec("worker", "td-idle", &report.host_id)
        .with_runtime_mode(meerkat_mob::MobRuntimeMode::TurnDriven);
    tokio::time::timeout(SETTLE, controlling.handle.spawn_spec(spec))
        .await
        .expect("the placed spawn settles")
        .expect("a turn-driven placed spawn without a message commits");
    assert!(
        member.received_deliveries().is_empty(),
        "no initial turn runs without an initial message"
    );

    member.shutdown();
    scripted.shutdown();
}

// ===========================================================================
// A placed plain resume delivers the member's first turn only while the
// adopted session owes it. Only the member host can read the session, so a
// host that serves the report (protocol 7) puts it on the materialize ack.
// ===========================================================================

/// A placed spawn of `identity` on `host_id` that resumes an existing
/// session on its member host.
fn placed_resume_spec(
    identity: &str,
    host_id: &str,
    runtime_mode: meerkat_mob::MobRuntimeMode,
    initial_message: Option<&str>,
) -> meerkat_mob::SpawnMemberSpec {
    let mut spec = placed_spawn_spec("worker", identity, host_id).with_runtime_mode(runtime_mode);
    spec.launch_mode = meerkat_mob::launch::MemberLaunchMode::Resume {
        bridge_session_id: meerkat_core::SessionId::new(),
        resume_from_role: None,
    };
    match initial_message {
        Some(message) => spec.with_initial_message(message.to_string()),
        None => spec,
    }
}

/// The placed kickoff obligations the controller recorded for `identity`.
async fn kickoff_obligations(controlling: &support::ControllingMob, identity: &str) -> usize {
    controlling
        .storage_events
        .replay_all()
        .await
        .expect("replay mob events")
        .iter()
        .filter(|event| {
            matches!(
                &event.kind,
                meerkat_mob::event::MobEventKind::PlacedKickoffObligationRecorded { obligation }
                    if obligation.agent_identity.as_str() == identity
            )
        })
        .count()
}

/// Whether the committed carrier of `identity` waives its kickoff.
async fn carrier_waives_first_turn(controlling: &support::ControllingMob, identity: &str) -> bool {
    controlling
        .storage_metadata
        .list_placed_spawns(&controlling.mob_id)
        .await
        .expect("list placed carriers")
        .iter()
        .find(|carrier| carrier.agent_identity == identity)
        .is_some_and(|carrier| {
            matches!(
                &carrier.phase,
                meerkat_mob::store::PlacedSpawnCarrierPhase::Committed(commit)
                    if commit.adopted_first_turn_started
            )
        })
}

/// The materialize payload the scripted host received for `identity`, last
/// first.
fn last_materialize(
    scripted: &support::ScriptedHostPeer,
    identity: &str,
) -> meerkat_mob::runtime::bridge_protocol::BridgeMaterializePayload {
    scripted
        .received_materialize_payloads()
        .into_iter()
        .rev()
        .find(|payload| payload.spec.agent_identity == identity)
        .expect("a materialize payload for the identity")
}

/// Wait until `member` received `count` deliveries, then a short quiet
/// period, and return what it received.
async fn settled_deliveries(
    member: &support::ScriptedMemberTurnResponder,
    count: usize,
) -> Vec<meerkat_mob::runtime::bridge_protocol::BridgeDeliveryPayload> {
    tokio::time::timeout(SETTLE, async {
        while member.received_deliveries().len() < count {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the expected deliveries arrive");
    tokio::time::sleep(Duration::from_millis(300)).await;
    member.received_deliveries()
}

fn serve_adopted_first_turn(scripted: &support::ScriptedHostPeer) {
    scripted.serve_v7(support::ScriptedV7Mode::Features(vec![
        HOST_FEATURE_ADOPTED_FIRST_TURN.to_string(),
    ]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_placed_resume_of_a_started_session_runs_no_kickoff() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("resume-started-host").await;
    serve_adopted_first_turn(&scripted);
    let with_message = scripted_member(&scripted, "resumed-with", "resume-started-with").await;
    let without_message =
        scripted_member(&scripted, "resumed-without", "resume-started-without").await;
    scripted.script_adopted_first_turn("resumed-with", BridgeAdoptedFirstTurn::Started);
    scripted.script_adopted_first_turn("resumed-without", BridgeAdoptedFirstTurn::Started);
    let controlling = create_controlling_mob("resume-started").await;
    let report = controlling.bind_scripted(&scripted).await;

    for (identity, member, message) in [
        (
            "resumed-with",
            &with_message,
            Some("PLACED_RESUME_MESSAGE token-psi"),
        ),
        ("resumed-without", &without_message, None),
    ] {
        tokio::time::timeout(
            SETTLE,
            controlling.handle.spawn_spec(placed_resume_spec(
                identity,
                &report.host_id,
                meerkat_mob::MobRuntimeMode::AutonomousHost,
                message,
            )),
        )
        .await
        .expect("the placed resume settles")
        .expect("a placed resume of a started session commits");
        let payload = last_materialize(&scripted, identity);
        assert!(
            payload.report_adopted_first_turn,
            "a plain resume asks its member host for the adopted first turn"
        );
        assert_eq!(payload.protocol_version, BridgeProtocolVersion::V7);
        assert_eq!(
            kickoff_obligations(&controlling, identity).await,
            0,
            "no kickoff obligation is recorded for {identity}"
        );
        assert!(
            carrier_waives_first_turn(&controlling, identity).await,
            "the committed carrier of {identity} records the waiver"
        );
        assert!(
            settled_deliveries(member, 0).await.is_empty(),
            "no kickoff reaches {identity}"
        );
    }
    let kinds = scripted.received_command_kinds();
    let probe = kinds.iter().position(|kind| kind == "host_features");
    let materialize = kinds.iter().position(|kind| kind == "materialize_member");
    assert!(
        probe.is_some() && probe < materialize,
        "the host is asked before anything is materialized: {kinds:?}"
    );

    with_message.shutdown();
    without_message.shutdown();
    scripted.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_placed_resume_of_an_owed_session_kicks_off_once() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("resume-owed-host").await;
    serve_adopted_first_turn(&scripted);
    let member = scripted_member(&scripted, "resumed-owed", "resume-owed-member").await;
    scripted.script_adopted_first_turn("resumed-owed", BridgeAdoptedFirstTurn::Owed);
    let controlling = create_controlling_mob("resume-owed").await;
    let report = controlling.bind_scripted(&scripted).await;

    tokio::time::timeout(
        SETTLE,
        controlling.handle.spawn_spec(placed_resume_spec(
            "resumed-owed",
            &report.host_id,
            meerkat_mob::MobRuntimeMode::AutonomousHost,
            Some("PLACED_OWED_MESSAGE token-omega"),
        )),
    )
    .await
    .expect("the placed resume settles")
    .expect("a placed resume of an owed session commits");
    assert!(
        last_materialize(&scripted, "resumed-owed").report_adopted_first_turn,
        "the resume asked its host"
    );
    assert_eq!(kickoff_obligations(&controlling, "resumed-owed").await, 1);
    assert!(!carrier_waives_first_turn(&controlling, "resumed-owed").await);
    let deliveries = settled_deliveries(&member, 1).await;
    assert_eq!(deliveries.len(), 1, "the owed first turn runs once");
    assert!(
        deliveries[0]
            .content
            .text_content()
            .contains("PLACED_OWED_MESSAGE token-omega")
    );

    member.shutdown();
    scripted.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_driven_placed_resume_delivers_its_initial_message_only_while_owed() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("resume-turn-driven-host").await;
    serve_adopted_first_turn(&scripted);
    let started = scripted_member(&scripted, "td-started", "resume-td-started").await;
    let owed = scripted_member(&scripted, "td-owed", "resume-td-owed").await;
    scripted.script_adopted_first_turn("td-started", BridgeAdoptedFirstTurn::Started);
    scripted.script_adopted_first_turn("td-owed", BridgeAdoptedFirstTurn::Owed);
    let controlling = create_controlling_mob("resume-turn-driven").await;
    let report = controlling.bind_scripted(&scripted).await;

    for identity in ["td-started", "td-owed"] {
        tokio::time::timeout(
            SETTLE,
            controlling.handle.spawn_spec(placed_resume_spec(
                identity,
                &report.host_id,
                meerkat_mob::MobRuntimeMode::TurnDriven,
                Some("PLACED_TD_RESUME_MESSAGE token-chi"),
            )),
        )
        .await
        .expect("the placed resume settles")
        .expect("a turn-driven placed resume commits");
        assert!(last_materialize(&scripted, identity).report_adopted_first_turn);
        assert!(
            !carrier_waives_first_turn(&controlling, identity).await,
            "a turn-driven waiver is never recorded"
        );
    }
    assert!(
        settled_deliveries(&started, 0).await.is_empty(),
        "a started session's resume does not deliver the initial message"
    );
    let deliveries = settled_deliveries(&owed, 1).await;
    assert_eq!(
        deliveries.len(),
        1,
        "an owed session's resume delivers it once"
    );
    assert!(
        deliveries[0]
            .content
            .text_content()
            .contains("PLACED_TD_RESUME_MESSAGE token-chi")
    );

    started.shutdown();
    owed.shutdown();
    scripted.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_placed_resume_on_a_host_that_does_not_report_keeps_its_kickoff() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    // A host before protocol 7, and a protocol 7 host that does not list
    // the report: the resume does not ask, and it kicks off as it always did.
    for (label, mode) in [
        ("resume-before-v7", support::ScriptedV7Mode::BeforeV7),
        (
            "resume-no-report",
            support::ScriptedV7Mode::Features(vec![
                meerkat_mob::runtime::bridge_protocol::HOST_FEATURE_PROMPT_CONTEXT_FORK.to_string(),
            ]),
        ),
    ] {
        let scripted = spawn_scripted_host_peer(&format!("{label}-host")).await;
        scripted.serve_v7(mode);
        let member = scripted_member(&scripted, "resumer", &format!("{label}-member")).await;
        scripted.script_adopted_first_turn("resumer", BridgeAdoptedFirstTurn::Started);
        let controlling = create_controlling_mob(label).await;
        let report = controlling.bind_scripted(&scripted).await;
        tokio::time::timeout(
            SETTLE,
            controlling.handle.spawn_spec(placed_resume_spec(
                "resumer",
                &report.host_id,
                meerkat_mob::MobRuntimeMode::AutonomousHost,
                None,
            )),
        )
        .await
        .expect("the placed resume settles")
        .expect("a placed resume commits");
        let payload = last_materialize(&scripted, "resumer");
        assert!(
            !payload.report_adopted_first_turn,
            "{label}: nothing is asked"
        );
        assert_ne!(payload.protocol_version, BridgeProtocolVersion::V7);
        assert_eq!(kickoff_obligations(&controlling, "resumer").await, 1);
        assert!(!carrier_waives_first_turn(&controlling, "resumer").await);
        assert_eq!(
            settled_deliveries(&member, 1).await.len(),
            1,
            "{label}: the kickoff runs once, as before"
        );
        member.shutdown();
        scripted.shutdown();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_placed_resume_refuses_an_ack_that_contradicts_its_request() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("resume-contradiction-host").await;
    serve_adopted_first_turn(&scripted);
    let controlling = create_controlling_mob("resume-contradiction").await;
    let report = controlling.bind_scripted(&scripted).await;

    // Asked, but the ack omits the report.
    scripted.tamper_next_adopted_first_turn(None);
    let error = tokio::time::timeout(
        SETTLE,
        controlling.handle.spawn_spec(placed_resume_spec(
            "omits",
            &report.host_id,
            meerkat_mob::MobRuntimeMode::AutonomousHost,
            None,
        )),
    )
    .await
    .expect("the placed resume settles")
    .expect_err("an ack that omits the asked report fails the spawn");
    assert!(
        matches!(&error, MobError::WiringError(detail) if detail.contains("omits the adopted first turn")),
        "got {error:?}"
    );

    // A Fresh launch never asks, so an ack that reports is refused.
    scripted.tamper_next_adopted_first_turn(Some(BridgeAdoptedFirstTurn::Started));
    let spec = placed_spawn_spec("worker", "unasked", &report.host_id)
        .with_runtime_mode(meerkat_mob::MobRuntimeMode::AutonomousHost);
    let error = tokio::time::timeout(SETTLE, controlling.handle.spawn_spec(spec))
        .await
        .expect("the placed spawn settles")
        .expect_err("an ack that reports an unasked first turn fails the spawn");
    assert!(
        matches!(&error, MobError::WiringError(detail) if detail.contains("did not ask for")),
        "got {error:?}"
    );

    // A Resume launch acked as Fresh.
    scripted.ack_next_launch_as_fresh();
    let error = tokio::time::timeout(
        SETTLE,
        controlling.handle.spawn_spec(placed_resume_spec(
            "contradicted",
            &report.host_id,
            meerkat_mob::MobRuntimeMode::AutonomousHost,
            None,
        )),
    )
    .await
    .expect("the placed resume settles")
    .expect_err("a Resume acked as Fresh fails the spawn");
    assert!(
        matches!(&error, MobError::WiringError(detail) if detail.contains("launch outcome")),
        "got {error:?}"
    );
    tokio::time::timeout(SETTLE, async {
        while !controlling.handle.list_members().await.is_empty() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("no refused member stays in the roster");

    scripted.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retried_placed_resume_keeps_the_reported_first_turn() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("resume-retry-host").await;
    serve_adopted_first_turn(&scripted);
    let member = scripted_member(&scripted, "retried", "resume-retry-member").await;
    scripted.script_adopted_first_turn("retried", BridgeAdoptedFirstTurn::Started);
    let controlling = create_controlling_mob("resume-retry").await;
    let report = controlling.bind_scripted(&scripted).await;

    // The first reply is lost; the one resend is answered by the host's
    // replay of the recorded build.
    scripted.drop_next_materialize_replies(1);
    tokio::time::timeout(
        Duration::from_secs(150),
        controlling.handle.spawn_spec(placed_resume_spec(
            "retried",
            &report.host_id,
            meerkat_mob::MobRuntimeMode::AutonomousHost,
            None,
        )),
    )
    .await
    .expect("the placed resume settles")
    .expect("the resend converges through the replay");
    let payloads = scripted
        .received_materialize_payloads()
        .into_iter()
        .filter(|payload| payload.spec.agent_identity == "retried")
        .collect::<Vec<_>>();
    assert_eq!(payloads.len(), 2, "the original send and one resend");
    assert_eq!(payloads[0], payloads[1]);
    assert!(payloads[0].report_adopted_first_turn);
    assert_eq!(kickoff_obligations(&controlling, "retried").await, 0);
    assert!(carrier_waives_first_turn(&controlling, "retried").await);
    assert!(settled_deliveries(&member, 0).await.is_empty());

    member.shutdown();
    scripted.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_placed_resume_whose_host_feature_probe_fails_records_nothing() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = spawn_scripted_host_peer("resume-probe-host").await;
    scripted.serve_v7(support::ScriptedV7Mode::HoldFeatures);
    let controlling = create_controlling_mob("resume-probe").await;
    let report = controlling.bind_scripted(&scripted).await;

    let error = tokio::time::timeout(
        Duration::from_secs(30),
        controlling.handle.spawn_spec(placed_resume_spec(
            "unprobed",
            &report.host_id,
            meerkat_mob::MobRuntimeMode::AutonomousHost,
            None,
        )),
    )
    .await
    .expect("the placed resume settles")
    .expect_err("a probe that does not answer fails the resume");
    assert!(
        matches!(&error, MobError::HostFeaturesProbeFailed { .. }),
        "got {error:?}"
    );
    assert_eq!(scripted.materialize_count(), 0, "nothing was materialized");
    assert!(
        controlling
            .storage_metadata
            .list_placed_spawns(&controlling.mob_id)
            .await
            .expect("list placed carriers")
            .is_empty(),
        "nothing was recorded"
    );

    scripted.shutdown();
}

// ===========================================================================
// Placed profile check: a placed spawn shows the profile it resolved (the
// definition's inline profile, the realm profile its role names, or the
// spawn's own override) to its spawn customizer before it compiles; a
// refusal there reaches the caller unchanged, with nothing compiled, recorded
// or sent to the host
// ===========================================================================

/// A customizer that records every placed profile it is shown, by the
/// requested role and the profile's peer description, and refuses each one
/// whose description is marked `judged:`.
#[derive(Default)]
struct PlacedProfileJudge {
    seen: std::sync::Mutex<Vec<(String, String)>>,
}

impl PlacedProfileJudge {
    fn seen(&self) -> Vec<(String, String)> {
        self.seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl meerkat_mob::runtime::SpawnMemberCustomizer for PlacedProfileJudge {
    fn customize_spawn(
        &self,
        _ctx: &meerkat_mob::runtime::SpawnCustomizationContext,
        _spec: &mut meerkat_mob::runtime::SpawnMemberSpec,
    ) -> Result<(), MobError> {
        Ok(())
    }

    fn check_placed_profile(
        &self,
        ctx: &meerkat_mob::runtime::SpawnCustomizationContext,
        profile: &meerkat_mob::Profile,
    ) -> Result<(), MobError> {
        self.seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((
                ctx.requested_profile.as_str().to_string(),
                profile.peer_description.clone(),
            ));
        if profile.peer_description.starts_with("judged:") {
            return Err(MobError::WiringError(format!(
                "refused by the judge: {}",
                profile.peer_description
            )));
        }
        Ok(())
    }
}

/// `base` described as `description`, declaring one MCP server whose OAuth
/// account selection a portable profile cannot carry: compiling it fails, so
/// a refusal that arrives instead was made before the compile.
fn judged_profile(base: &meerkat_mob::Profile, description: &str) -> meerkat_mob::Profile {
    let mut profile = base.clone();
    profile.peer_description = description.to_string();
    let mut server = meerkat_core::mcp_config::McpServerConfig::streamable_http(
        "selected",
        "https://selected.example.invalid/mcp",
        std::collections::HashMap::new(),
    );
    if let meerkat_core::mcp_config::McpTransportConfig::Http(http) = &mut server.transport {
        http.oauth_account_selection =
            Some(meerkat_core::mcp_config::McpOAuthAccountSelection::Discover);
    }
    profile.tools.mcp_servers = vec![server];
    profile
}

#[tokio::test(flavor = "multi_thread")]
async fn placed_spawn_shows_its_resolved_profile_to_the_customizer_before_compile() {
    use meerkat_mob::store::RealmProfileStore as _;

    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let base = match support::controlling_mob_definition(meerkat_mob::MobId::from(
        "placed-profile-source",
    ))
    .profiles
    .get(&meerkat_mob::ProfileName::from("worker"))
    {
        Some(meerkat_mob::ProfileBinding::Inline(profile)) => (**profile).clone(),
        other => panic!("the fixture's worker profile is inline, got {other:?}"),
    };
    let realm = std::sync::Arc::new(meerkat_mob::store::InMemoryRealmProfileStore::new());
    realm
        .create("judged-realm", &judged_profile(&base, "judged: realm"))
        .await
        .expect("seed the realm profile");
    let realm_store: std::sync::Arc<dyn meerkat_mob::store::RealmProfileStore> = realm;
    let inline = judged_profile(&base, "judged: inline");
    let judge = std::sync::Arc::new(PlacedProfileJudge::default());
    // The judge sits in a customizer chain, as a host composes its
    // customizers: the chain forwards the check to it.
    let chain: std::sync::Arc<dyn meerkat_mob::runtime::SpawnMemberCustomizer> =
        std::sync::Arc::new(meerkat_mob::SpawnMemberCustomizerChain::new().then(
            std::sync::Arc::clone(&judge)
                as std::sync::Arc<dyn meerkat_mob::runtime::SpawnMemberCustomizer>,
        ));
    let scripted = spawn_scripted_host_peer("placed-profile-host").await;
    let controlling = create_controlling_mob_with_customizer_definition_and_storage(
        "placed-profile",
        Some(chain),
        move |definition| {
            definition.profiles.insert(
                meerkat_mob::ProfileName::from("inline-judged"),
                meerkat_mob::ProfileBinding::Inline(Box::new(inline)),
            );
            definition.profiles.insert(
                meerkat_mob::ProfileName::from("realm-judged"),
                meerkat_mob::ProfileBinding::RealmRef {
                    realm_profile: "judged-realm".into(),
                },
            );
        },
        move |_events, storage, identity| {
            (
                storage.with_realm_profile_store(Some(realm_store)),
                identity,
            )
        },
    )
    .await;
    let report = controlling.bind_scripted(&scripted).await;

    // An admitted profile is shown too, and its spawn goes on to the host.
    controlling
        .spawn_placed("worker", "admitted", &report.host_id)
        .await
        .expect("an admitted placed spawn commits from the scripted ack");

    let refused_unchanged = |error: &MobError, description: &str| {
        matches!(error, MobError::WiringError(message)
            if *message == format!("refused by the judge: {description}"))
    };
    let inline_error = controlling
        .spawn_placed("inline-judged", "from-inline", &report.host_id)
        .await
        .expect_err("the definition's inline profile is refused");
    assert!(
        refused_unchanged(&inline_error, "judged: inline"),
        "the inline profile's refusal, before the compile: got {inline_error:?}"
    );
    let realm_error = controlling
        .spawn_placed("realm-judged", "from-realm", &report.host_id)
        .await
        .expect_err("the realm profile is refused");
    assert!(
        refused_unchanged(&realm_error, "judged: realm"),
        "the realm profile's refusal, before the compile: got {realm_error:?}"
    );
    let mut overridden = placed_spawn_spec("worker", "from-override", &report.host_id);
    overridden.override_profile = Some(judged_profile(&base, "judged: override"));
    let override_error = controlling
        .handle
        .spawn_spec(overridden)
        .await
        .expect_err("the spawn's own profile is refused");
    assert!(
        refused_unchanged(&override_error, "judged: override"),
        "the override profile's refusal, before the compile: got {override_error:?}"
    );

    assert_eq!(
        judge.seen(),
        vec![
            ("worker".to_string(), base.peer_description.clone()),
            ("inline-judged".to_string(), "judged: inline".to_string()),
            ("realm-judged".to_string(), "judged: realm".to_string()),
            ("worker".to_string(), "judged: override".to_string()),
        ],
        "every source path shows the profile it resolved"
    );
    assert_eq!(
        scripted.materialize_count(),
        1,
        "only the admitted spawn reached the host"
    );
    let members = controlling.handle.list_members().await;
    assert!(
        members.len() == 1 && members[0].agent_identity == "admitted",
        "refused spawns leave no roster entry, got {members:?}"
    );
    let recorded = controlling
        .storage_metadata
        .list_placed_spawns(&controlling.mob_id)
        .await
        .expect("list placed carriers");
    assert!(
        recorded
            .iter()
            .all(|carrier| carrier.agent_identity == "admitted"),
        "refused spawns record nothing, got {recorded:?}"
    );

    scripted.shutdown();
}
