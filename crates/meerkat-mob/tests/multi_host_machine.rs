//! Multi-host mobs phase 1 — MobMachine catalog-authority coverage.
//!
//! These tests exercise the DSL authority directly (no actor, no comms), the
//! `member_session_bindings.rs` style, pinning the §6.1/§6.2/§6.5/§15.4/
//! §18.9/§19.L1/L2/L4/L5 machine deltas at the level where they are defined:
//!   * host bind ladder (begin → commit → rebound → revoke), strict epoch
//!     monotonicity, live-endpoint restart truthfulness;
//!   * the remote spawn ladder (denial table, MaterializePending ordering,
//!     ack-guarded membership commit, materialization failure retry);
//!   * flow-step dispatch classification (4-outcome matrix);
//!   * route-install and remote-turn obligation windows (idempotence);
//!   * principal control-scope grants (partition-revalidated revoke; expiry
//!     is data — the machine never reads a clock);
//!   * the subscription third outcome and the SubscribeAll external set;
//!   * member-operator upcall admission (admit + every typed reject cause);
//!   * retirement disposal (typed field; destroy family clears placement);
//!   * placed revival resolving without a local runtime-binding request;
//!   * a 2-host × 3-member invariant walk.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};

use meerkat_mob::machines::mob_machine::{
    AgentIdentity, AgentRuntimeId, AutonomousShutdownMemberActionKind, BootMaterializationKind,
    ControlScope, FenceToken, FlowStepDispatchKind, Generation, HostBindPhase, HostId, InputId,
    LiveWsEndpointUrl, MemberBootObligationCause, MemberLiveMaterializationObservationKind,
    MemberMaterializationLossCause, MemberMaterializationPhase,
    MemberMaterializationReleaseOutcome, MemberOperatorRejectKind, MemberPeerEndpoint,
    MemberRecoveryObligationKind, MemberReleaseVerdict, MemberRevivalVerdictKind,
    MemberSessionDisposal, MemberWakeAbandonKind, MemberWakeCause, MemberWakeFeedbackVerdict,
    MemberWakeRetryableKind, MobId, MobLifecycleJournalKind, MobMachineAuthority, MobMachineEffect,
    MobMachineInput, MobMachineMutator, MobMachineSignal, MobMachineState, MobPhase,
    MobSpawnMemberAdmissionKind, PeerAddress, PeerId, PeerInputClass, PeerName, PeerSigningKey,
    PlacedCompletionLifecycleIntentKind, PlacedSpawnId, PrincipalId, RemoteTurnObligation,
    RouteInstallObligation, RouteObligationKind, RunId, RuntimeEpochId, SessionId, SpawnExecPhase,
    SpawnPolicyRuntimeMode, StepId, SubmitWorkRejectReasonKind, WiringEdge, WorkContentAttribution,
    WorkId, WorkOrigin,
};

fn identity(name: &str) -> AgentIdentity {
    AgentIdentity(name.to_string())
}

fn runtime_id(identity_name: &str, generation: u64) -> AgentRuntimeId {
    AgentRuntimeId(format!("{identity_name}:{generation}"))
}

fn session_id(label: &str) -> SessionId {
    SessionId(label.to_string())
}

fn host_id(label: &str) -> HostId {
    HostId(label.to_string())
}

fn profile_material_digest(identity_name: &str, generation: u64) -> String {
    format!("test-profile-digest:{identity_name}:{generation}")
}

fn resolved_spec_digest(identity_name: &str, generation: u64) -> String {
    format!("resolved-spec-digest:{identity_name}:{generation}")
}

fn placed_spawn_id(identity_name: &str, generation: u64) -> PlacedSpawnId {
    PlacedSpawnId(format!("placed-spawn:{identity_name}:{generation}"))
}

fn provision_operation_id(identity_name: &str, generation: u64) -> String {
    format!("provision-operation:{identity_name}:{generation}")
}

fn member_endpoint(identity_name: &str, key_byte: u8) -> MemberPeerEndpoint {
    MemberPeerEndpoint::new(
        PeerName(identity_name.to_string()),
        PeerId(format!("peer-{identity_name}")),
        PeerAddress(format!("tcp://members/{identity_name}")),
        PeerSigningKey([key_byte; 32]),
    )
}

/// Capability shape for a bind/rebind test host.
#[derive(Clone, Copy)]
struct HostCaps {
    durable_sessions: bool,
    autonomous_members: bool,
    tracked_input_cancel: bool,
    memory_store: bool,
    mcp: bool,
    live: bool,
}

impl HostCaps {
    const FULL: Self = Self {
        durable_sessions: true,
        autonomous_members: true,
        tracked_input_cancel: true,
        memory_store: true,
        mcp: true,
        live: true,
    };
}

fn commit_host_bind_input(host: &HostId, epoch: u64, caps: HostCaps) -> MobMachineInput {
    commit_host_bind_input_at_generation(host, epoch, 1, caps)
}

fn commit_host_bind_input_at_generation(
    host: &HostId,
    epoch: u64,
    binding_generation: u64,
    caps: HostCaps,
) -> MobMachineInput {
    MobMachineInput::CommitHostBind {
        host_id: host.clone(),
        pubkey: PeerSigningKey([9; 32]),
        endpoint: PeerAddress(format!("tcp://hosts/{}", host.0)),
        epoch,
        binding_generation,
        protocol_min: 4,
        protocol_max: 4,
        engine_version: "0.7.22-test".to_string(),
        durable_sessions: caps.durable_sessions,
        autonomous_members: caps.autonomous_members,
        hard_cancel_member: true,
        tracked_input_cancel: caps.tracked_input_cancel,
        memory_store: caps.memory_store,
        mcp: caps.mcp,
        resolvable_providers: BTreeSet::from(["anthropic".to_string()]),
        approval_forwarding: false,
        member_work_orders: false,
        live_endpoint: caps
            .live
            .then(|| LiveWsEndpointUrl(format!("wss://hosts/{}/live", host.0))),
    }
}

fn host_rebound_input_with_tracked_contract(
    host: &HostId,
    epoch: u64,
    protocol_min: u64,
    protocol_max: u64,
    durable_sessions: bool,
    tracked_input_cancel: bool,
) -> MobMachineInput {
    MobMachineInput::HostRebound {
        host_id: host.clone(),
        epoch,
        binding_generation: 1,
        protocol_min,
        protocol_max,
        engine_version: "0.7.23-test".to_string(),
        durable_sessions,
        autonomous_members: true,
        hard_cancel_member: true,
        tracked_input_cancel,
        memory_store: true,
        mcp: true,
        resolvable_providers: BTreeSet::new(),
        approval_forwarding: false,
        member_work_orders: false,
        live_endpoint: None,
    }
}

fn refresh_host_capabilities_input_with_tracked_contract(
    host: &HostId,
    protocol_min: u64,
    protocol_max: u64,
    durable_sessions: bool,
    tracked_input_cancel: bool,
) -> MobMachineInput {
    MobMachineInput::RefreshHostCapabilities {
        host_id: host.clone(),
        epoch: 1,
        binding_generation: 1,
        protocol_min,
        protocol_max,
        engine_version: "0.7.23-test".to_string(),
        durable_sessions,
        autonomous_members: true,
        hard_cancel_member: true,
        tracked_input_cancel,
        memory_store: true,
        mcp: true,
        resolvable_providers: BTreeSet::new(),
        approval_forwarding: false,
        member_work_orders: false,
        live_endpoint: None,
    }
}

fn bind_host(authority: &mut MobMachineAuthority, host: &HostId, epoch: u64, caps: HostCaps) {
    bind_host_at_generation(authority, host, epoch, 1, caps);
}

fn bind_host_at_generation(
    authority: &mut MobMachineAuthority,
    host: &HostId,
    epoch: u64,
    binding_generation: u64,
    caps: HostCaps,
) {
    MobMachineMutator::apply(
        authority,
        MobMachineInput::BeginHostBind {
            host_id: host.clone(),
            expected_endpoint: PeerAddress(format!("tcp://hosts/{}", host.0)),
            binding_generation,
        },
    )
    .expect("BeginHostBind must open the bind window");
    MobMachineMutator::apply(
        authority,
        commit_host_bind_input_at_generation(host, epoch, binding_generation, caps),
    )
    .expect("CommitHostBind must commit the requested bind");
}

fn bind_owner_bridge(authority: &mut MobMachineAuthority) {
    MobMachineMutator::apply(
        authority,
        MobMachineInput::BindOwnerBridgeSession {
            bridge_session_id: session_id("owner-bridge"),
            destroy_on_owner_archive: false,
            implicit_delegation_mob: false,
        },
    )
    .expect("owner bridge session must bind");
}

fn begin_lifecycle_quiesce(
    authority: &mut MobMachineAuthority,
    intent: PlacedCompletionLifecycleIntentKind,
) {
    MobMachineMutator::apply(
        authority,
        MobMachineInput::BeginPlacedCompletionLifecycleQuiesce { intent },
    )
    .expect("lifecycle fixture must record the independent completion-drain intent");
}

fn authorize_spawn_profile(
    authority: &mut MobMachineAuthority,
    identity_name: &str,
    generation: u64,
    resolved: Option<String>,
) {
    MobMachineMutator::apply(
        authority,
        MobMachineInput::AuthorizeSpawnProfile {
            agent_identity: identity(identity_name),
            profile_name: "test".to_string(),
            model: "test-model".to_string(),
            profile_material_digest: profile_material_digest(identity_name, generation),
            tool_config_digest: "test-tool-config-digest".to_string(),
            skills_digest: "test-skills-digest".to_string(),
            provider_params_digest: None,
            output_schema_digest: None,
            external_addressable: false,
            resolved_spec_digest: resolved,
        },
    )
    .expect("spawn profile material must be authorized");
}

/// Local BeginSpawnExec: placement None keeps every denial guard vacuous.
fn begin_spawn_local(
    identity_name: &str,
    generation: u64,
    bridge_sid: Option<SessionId>,
    runtime_mode: SpawnPolicyRuntimeMode,
) -> MobMachineInput {
    MobMachineInput::BeginSpawnExec {
        agent_identity: identity(identity_name),
        agent_runtime_id: runtime_id(identity_name, generation),
        fence_token: FenceToken(generation + 1),
        generation: Generation(generation),
        profile_material_digest: profile_material_digest(identity_name, generation),
        external_addressable: false,
        runtime_mode,
        bridge_session_id: bridge_sid,
        replacing: None,
        placement: None,
        workgraph_required: false,
        rust_bundles_present: false,
        per_spawn_external_tools_present: false,
        mob_default_external_tools_present: false,
        default_llm_client_override_present: false,
        host_surface_mcp_allowlist_present: false,
        inherited_tool_filter_present: false,
        shell_env_present: false,
        mcp_stdio_env_present: false,
        mcp_http_headers_present: false,
        memory_required: false,
        mcp_required: false,
        resume_session_id: None,
        placed_spawn_id: None,
        placed_provision_operation_id: None,
        placed_operation_owner_session_id: None,
        effective_profile_override_present: false,
        effective_model_override_present: false,
        entry_custody: false,
        created_custody: false,
        member_work_orders_required: false,
    }
}

/// All-clean remote BeginSpawnExec targeting `host`.
fn begin_spawn_remote(
    identity_name: &str,
    generation: u64,
    host: &HostId,
    runtime_mode: SpawnPolicyRuntimeMode,
) -> MobMachineInput {
    MobMachineInput::BeginSpawnExec {
        agent_identity: identity(identity_name),
        agent_runtime_id: runtime_id(identity_name, generation),
        fence_token: FenceToken(generation + 1),
        generation: Generation(generation),
        profile_material_digest: profile_material_digest(identity_name, generation),
        external_addressable: false,
        runtime_mode,
        bridge_session_id: None,
        replacing: None,
        placement: Some(host.clone()),
        workgraph_required: false,
        rust_bundles_present: false,
        per_spawn_external_tools_present: false,
        mob_default_external_tools_present: false,
        default_llm_client_override_present: false,
        host_surface_mcp_allowlist_present: false,
        inherited_tool_filter_present: false,
        shell_env_present: false,
        mcp_stdio_env_present: false,
        mcp_http_headers_present: false,
        memory_required: false,
        mcp_required: false,
        resume_session_id: None,
        placed_spawn_id: Some(placed_spawn_id(identity_name, generation)),
        placed_provision_operation_id: Some(provision_operation_id(identity_name, generation)),
        placed_operation_owner_session_id: Some(session_id("owner-bridge")),
        effective_profile_override_present: false,
        effective_model_override_present: false,
        entry_custody: false,
        created_custody: false,
        member_work_orders_required: false,
    }
}

fn commit_membership_local(
    identity_name: &str,
    generation: u64,
    bridge_sid: Option<SessionId>,
    runtime_mode: SpawnPolicyRuntimeMode,
) -> MobMachineInput {
    MobMachineInput::CommitSpawnMembership {
        agent_identity: identity(identity_name),
        agent_runtime_id: runtime_id(identity_name, generation),
        fence_token: FenceToken(generation + 1),
        generation: Generation(generation),
        profile_material_digest: profile_material_digest(identity_name, generation),
        external_addressable: false,
        runtime_mode,
        bridge_session_id: bridge_sid,
        replacing: None,
        member_peer_endpoint: None,
        spec_digest_echo: None,
        ack_engine_version: None,
        placed_spawn_id: None,
        provision_operation_id: None,
        definition_wiring_exempt: false,
    }
}

fn commit_membership_remote(
    identity_name: &str,
    generation: u64,
    ack_session: &SessionId,
    spec_digest_echo: Option<String>,
    ack_engine_version: &str,
) -> MobMachineInput {
    MobMachineInput::CommitSpawnMembership {
        agent_identity: identity(identity_name),
        agent_runtime_id: runtime_id(identity_name, generation),
        fence_token: FenceToken(generation + 1),
        generation: Generation(generation),
        profile_material_digest: profile_material_digest(identity_name, generation),
        external_addressable: false,
        runtime_mode: SpawnPolicyRuntimeMode::TurnDriven,
        bridge_session_id: Some(ack_session.clone()),
        replacing: None,
        member_peer_endpoint: Some(member_endpoint(identity_name, 3)),
        spec_digest_echo,
        ack_engine_version: Some(ack_engine_version.to_string()),
        placed_spawn_id: Some(placed_spawn_id(identity_name, generation)),
        provision_operation_id: Some(provision_operation_id(identity_name, generation)),
        definition_wiring_exempt: false,
    }
}

/// Seed a fully-committed LOCAL member through the machine ladder.
fn seed_local_member(
    authority: &mut MobMachineAuthority,
    identity_name: &str,
    generation: u64,
    runtime_mode: SpawnPolicyRuntimeMode,
) -> SessionId {
    let bridge = session_id(&format!("bridge-{identity_name}-gen{generation}"));
    authorize_spawn_profile(authority, identity_name, generation, None);
    MobMachineMutator::apply(
        authority,
        begin_spawn_local(
            identity_name,
            generation,
            Some(bridge.clone()),
            runtime_mode,
        ),
    )
    .expect("local BeginSpawnExec must open");
    MobMachineMutator::apply(
        authority,
        commit_membership_local(
            identity_name,
            generation,
            Some(bridge.clone()),
            runtime_mode,
        ),
    )
    .expect("local CommitSpawnMembership must commit");
    MobMachineMutator::apply(
        authority,
        MobMachineInput::CommitSpawnActivation {
            agent_identity: identity(identity_name),
        },
    )
    .expect("local CommitSpawnActivation must settle");
    bridge
}

/// Seed a fully-committed REMOTE member (host must already be bound and the
/// owner bridge anchored).
fn seed_remote_member(
    authority: &mut MobMachineAuthority,
    identity_name: &str,
    generation: u64,
    host: &HostId,
    runtime_mode: SpawnPolicyRuntimeMode,
) -> SessionId {
    let resolved = resolved_spec_digest(identity_name, generation);
    authorize_spawn_profile(authority, identity_name, generation, Some(resolved.clone()));
    MobMachineMutator::apply(
        authority,
        begin_spawn_remote(identity_name, generation, host, runtime_mode),
    )
    .expect("remote BeginSpawnExec must enter MaterializePending");
    let ack_session = session_id(&format!("member-host-session-{identity_name}"));
    let commit = MobMachineMutator::apply(
        authority,
        MobMachineInput::CommitSpawnMembership {
            agent_identity: identity(identity_name),
            agent_runtime_id: runtime_id(identity_name, generation),
            fence_token: FenceToken(generation + 1),
            generation: Generation(generation),
            profile_material_digest: profile_material_digest(identity_name, generation),
            external_addressable: false,
            runtime_mode,
            bridge_session_id: Some(ack_session.clone()),
            replacing: None,
            member_peer_endpoint: Some(member_endpoint(identity_name, 3)),
            spec_digest_echo: Some(resolved),
            ack_engine_version: Some("0.7.22-test".to_string()),
            placed_spawn_id: Some(placed_spawn_id(identity_name, generation)),
            provision_operation_id: Some(provision_operation_id(identity_name, generation)),
            definition_wiring_exempt: false,
        },
    )
    .expect("remote CommitSpawnMembership must commit from the ack");
    assert!(
        !commit
            .effects()
            .iter()
            .any(|effect| matches!(effect, MobMachineEffect::RequestRuntimeBinding { .. })),
        "the member host owns the runtime binding — no local binding request for a remote commit",
    );
    MobMachineMutator::apply(
        authority,
        MobMachineInput::CommitSpawnActivation {
            agent_identity: identity(identity_name),
        },
    )
    .expect("remote CommitSpawnActivation must settle");
    ack_session
}

fn spawn_admission(
    transition: &meerkat_mob::machines::mob_machine::MobMachineTransition,
) -> Option<MobSpawnMemberAdmissionKind> {
    transition.effects().iter().find_map(|effect| match effect {
        MobMachineEffect::SpawnMemberAdmissionResolved { admission } => Some(*admission),
        _ => None,
    })
}

/// Manual re-statement of the new multi-host invariants (the kernel-test
/// analog of the TLC checks).
fn check_multi_host_invariants(state: &MobMachineState) {
    for (id, host) in &state.member_placement {
        assert!(
            !state.host_bind_phase.contains_key(host)
                || state.host_bind_phase.get(host) == Some(&HostBindPhase::Bound),
            "placement for {id:?} targets half-bound host {host:?}",
        );
        if state.member_session_bindings.contains_key(id) {
            assert!(
                state.member_peer_endpoints.contains_key(id),
                "remote committed member {id:?} is missing its ack peer endpoint",
            );
        }
    }
    if !state.member_placement.is_empty() {
        assert!(
            state.owner_bridge_session_id.is_some(),
            "placed members require the owner bridge session",
        );
    }
    for host in state.host_live_endpoints.keys() {
        assert_eq!(
            state.host_bind_phase.get(host),
            Some(&HostBindPhase::Bound),
            "live endpoint recorded for a non-bound host {host:?}",
        );
    }
    for host in &state.mob_hosts {
        assert!(state.host_authority_epochs.contains_key(host));
        assert!(state.host_durable_sessions.contains_key(host));
        assert!(state.host_engine_versions.contains_key(host));
        assert!(state.host_resolvable_providers.contains_key(host));
    }
    for host in state.host_authority_epochs.keys() {
        assert!(state.mob_hosts.contains(host));
    }
}

// ==========================================================================
// Host bind ladder (§6.1)
// ==========================================================================

#[test]
fn host_bind_ladder_records_all_host_facts() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-b");

    let begin = MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::BeginHostBind {
            host_id: host.clone(),
            expected_endpoint: PeerAddress("tcp://hosts/host-b".to_string()),
            binding_generation: 1,
        },
    )
    .expect("fresh BeginHostBind accepted");
    assert!(
        begin.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::RequestHostBind { host_id, .. } if host_id == &host
        )),
        "BeginHostBind must emit the bind handoff",
    );
    assert_eq!(
        authority.state().host_bind_phase.get(&host),
        Some(&HostBindPhase::Requested),
    );
    assert!(
        !authority.state().mob_hosts.contains(&host),
        "a Requested-only host is not a mob host yet",
    );

    // Idempotent re-request while the window is open.
    let rerequest = MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::BeginHostBind {
            host_id: host.clone(),
            expected_endpoint: PeerAddress("tcp://hosts/host-b".to_string()),
            binding_generation: 1,
        },
    )
    .expect("re-requesting an open bind window is idempotent");
    assert!(
        rerequest
            .effects()
            .iter()
            .any(|effect| matches!(effect, MobMachineEffect::RequestHostBind { .. })),
    );

    let commit = MobMachineMutator::apply(
        &mut authority,
        commit_host_bind_input(&host, 1, HostCaps::FULL),
    )
    .expect("CommitHostBind accepted for a requested window");
    assert!(commit.effects().iter().any(|effect| matches!(
        effect,
        MobMachineEffect::HostRegistered { host_id, epoch: 1, .. } if host_id == &host
    )));

    let state = authority.state();
    assert!(state.mob_hosts.contains(&host));
    assert_eq!(
        state.host_bind_phase.get(&host),
        Some(&HostBindPhase::Bound)
    );
    assert_eq!(state.host_authority_epochs.get(&host), Some(&1));
    assert_eq!(
        state.host_public_keys.get(&host),
        Some(&PeerSigningKey([9; 32]))
    );
    assert_eq!(
        state.host_endpoints.get(&host),
        Some(&PeerAddress("tcp://hosts/host-b".to_string())),
    );
    assert_eq!(state.host_protocol_min.get(&host), Some(&4));
    assert_eq!(state.host_protocol_max.get(&host), Some(&4));
    assert_eq!(
        state.host_engine_versions.get(&host),
        Some(&"0.7.22-test".to_string()),
    );
    assert_eq!(state.host_durable_sessions.get(&host), Some(&true));
    assert_eq!(state.host_autonomous_members.get(&host), Some(&true));
    assert_eq!(state.host_hard_cancel_member.get(&host), Some(&true));
    assert_eq!(state.host_memory_store.get(&host), Some(&true));
    assert_eq!(state.host_mcp.get(&host), Some(&true));
    assert_eq!(state.host_approval_forwarding.get(&host), Some(&false));
    assert!(
        state
            .host_resolvable_providers
            .get(&host)
            .expect("providers recorded")
            .contains("anthropic"),
    );
    assert_eq!(
        state.host_live_endpoints.get(&host),
        Some(&LiveWsEndpointUrl("wss://hosts/host-b/live".to_string())),
    );
    check_multi_host_invariants(state);

    // A committed bind cannot be re-opened without a revoke.
    assert!(
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::BeginHostBind {
                host_id: host,
                expected_endpoint: PeerAddress("tcp://hosts/host-b".to_string()),
                binding_generation: 1,
            },
        )
        .is_err(),
        "BeginHostBind over a Bound host must be rejected",
    );
}

#[test]
fn recovery_rejects_stray_host_capability_keys() {
    let authority = MobMachineAuthority::new();
    let mut state = authority.state().clone();
    state.host_protocol_min.insert(host_id("ghost-host"), 1);
    assert!(
        MobMachineAuthority::recover_from_state(state).is_err(),
        "every host capability map must have exactly the mob_hosts key set"
    );
}

#[test]
fn host_rebind_is_strictly_epoch_monotonic_and_redeclares_capabilities() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-b");
    bind_host(&mut authority, &host, 3, HostCaps::FULL);

    let rebound_input = |epoch: u64, live: bool| MobMachineInput::HostRebound {
        host_id: host.clone(),
        epoch,
        binding_generation: 1,
        protocol_min: 4,
        protocol_max: 4,
        engine_version: "0.7.23-test".to_string(),
        durable_sessions: true,
        autonomous_members: false,
        hard_cancel_member: true,
        tracked_input_cancel: true,
        memory_store: true,
        mcp: true,
        resolvable_providers: BTreeSet::new(),
        approval_forwarding: false,
        member_work_orders: false,
        live_endpoint: live.then(|| LiveWsEndpointUrl("wss://hosts/host-b/live2".to_string())),
    };

    // Same epoch and lower epoch are typed machine rejections.
    assert!(
        MobMachineMutator::apply(&mut authority, rebound_input(3, true)).is_err(),
        "rebind at the recorded epoch must not fire",
    );
    assert!(
        MobMachineMutator::apply(&mut authority, rebound_input(2, true)).is_err(),
        "rebind below the recorded epoch must not fire",
    );
    assert_eq!(authority.state().host_authority_epochs.get(&host), Some(&3));

    // A strictly higher epoch WITHOUT the live endpoint clears it (restart
    // truthfulness: capability is re-declared each bind).
    let rebound = MobMachineMutator::apply(&mut authority, rebound_input(4, false))
        .expect("strictly higher epoch rebind accepted");
    assert!(rebound.effects().iter().any(|effect| matches!(
        effect,
        MobMachineEffect::HostReboundRecorded { host_id, epoch: 4, .. } if host_id == &host
    )));
    let state = authority.state();
    assert_eq!(state.host_authority_epochs.get(&host), Some(&4));
    assert_eq!(state.host_autonomous_members.get(&host), Some(&false));
    assert_eq!(
        state.host_engine_versions.get(&host),
        Some(&"0.7.23-test".to_string()),
    );
    assert!(
        !state.host_live_endpoints.contains_key(&host),
        "rebind without the live endpoint must clear the entry",
    );
    check_multi_host_invariants(state);
}

#[test]
fn autonomous_placements_fence_the_full_tracked_capability_contract() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-b");
    bind_owner_bridge(&mut authority);
    bind_host(&mut authority, &host, 1, HostCaps::FULL);
    seed_remote_member(
        &mut authority,
        "remote-alpha",
        0,
        &host,
        SpawnPolicyRuntimeMode::AutonomousHost,
    );

    for input in [
        host_rebound_input_with_tracked_contract(&host, 2, 4, 4, false, true),
        host_rebound_input_with_tracked_contract(&host, 2, 4, 4, true, false),
        host_rebound_input_with_tracked_contract(&host, 2, 5, 5, true, true),
        host_rebound_input_with_tracked_contract(&host, 2, 3, 3, true, true),
        refresh_host_capabilities_input_with_tracked_contract(&host, 4, 4, false, true),
        refresh_host_capabilities_input_with_tracked_contract(&host, 4, 4, true, false),
        refresh_host_capabilities_input_with_tracked_contract(&host, 5, 5, true, true),
        refresh_host_capabilities_input_with_tracked_contract(&host, 3, 3, true, true),
    ] {
        assert!(
            MobMachineMutator::apply(&mut authority, input).is_err(),
            "an active placed carrier must retain its durable tracked V4 route"
        );
    }
    let mut rebound_without_autonomous =
        host_rebound_input_with_tracked_contract(&host, 2, 4, 4, true, true);
    if let MobMachineInput::HostRebound {
        autonomous_members, ..
    } = &mut rebound_without_autonomous
    {
        *autonomous_members = false;
    }
    assert!(
        MobMachineMutator::apply(&mut authority, rebound_without_autonomous).is_err(),
        "an autonomous placement cannot lose autonomous_members on rebind"
    );
    let mut refresh_without_autonomous =
        refresh_host_capabilities_input_with_tracked_contract(&host, 4, 4, true, true);
    if let MobMachineInput::RefreshHostCapabilities {
        autonomous_members, ..
    } = &mut refresh_without_autonomous
    {
        *autonomous_members = false;
    }
    assert!(
        MobMachineMutator::apply(&mut authority, refresh_without_autonomous).is_err(),
        "an autonomous placement cannot lose autonomous_members on refresh"
    );
    assert_eq!(authority.state().host_authority_epochs.get(&host), Some(&1));
    assert_eq!(
        authority.state().host_durable_sessions.get(&host),
        Some(&true)
    );
    assert_eq!(
        authority.state().host_tracked_input_cancel.get(&host),
        Some(&true)
    );
    assert_eq!(authority.state().host_protocol_min.get(&host), Some(&4));
    assert_eq!(authority.state().host_protocol_max.get(&host), Some(&4));

    MobMachineMutator::apply(
        &mut authority,
        refresh_host_capabilities_input_with_tracked_contract(&host, 4, 4, true, true),
    )
    .expect("a capability refresh that preserves the tracked V4 contract is allowed");

    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RevokeHost {
            host_id: host.clone(),
            binding_generation: 1,
        },
    )
    .expect("revoke retains the dormant placed carrier for replacement binding");
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::BeginHostBind {
            host_id: host.clone(),
            expected_endpoint: PeerAddress("tcp://hosts/host-b".to_string()),
            binding_generation: 2,
        },
    )
    .expect("replacement bind request opens for the retained placement");
    assert!(
        MobMachineMutator::apply(
            &mut authority,
            commit_host_bind_input_at_generation(
                &host,
                2,
                2,
                HostCaps {
                    tracked_input_cancel: false,
                    ..HostCaps::FULL
                },
            ),
        )
        .is_err(),
        "replacement bind cannot downgrade a retained placed carrier"
    );
}

#[test]
fn turn_driven_placement_without_tracked_custody_may_degrade_capabilities() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-ephemeral-turn-driven");
    bind_owner_bridge(&mut authority);
    bind_host(&mut authority, &host, 1, HostCaps::FULL);
    seed_remote_member(
        &mut authority,
        "remote-alpha",
        0,
        &host,
        SpawnPolicyRuntimeMode::TurnDriven,
    );

    MobMachineMutator::apply(
        &mut authority,
        refresh_host_capabilities_input_with_tracked_contract(&host, 3, 3, false, false),
    )
    .expect("ordinary placement without custody does not invent a tracked-turn requirement");
    assert_eq!(
        authority.state().host_durable_sessions.get(&host),
        Some(&false)
    );
    assert_eq!(
        authority.state().host_tracked_input_cancel.get(&host),
        Some(&false)
    );
}

#[test]
fn pending_autonomous_materialization_fences_host_capability_downgrade() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-pending-autonomous");
    bind_owner_bridge(&mut authority);
    bind_host(&mut authority, &host, 1, HostCaps::FULL);
    authorize_spawn_profile(
        &mut authority,
        "pending-auto",
        0,
        Some(resolved_spec_digest("pending-auto", 0)),
    );
    MobMachineMutator::apply(
        &mut authority,
        begin_spawn_remote(
            "pending-auto",
            0,
            &host,
            SpawnPolicyRuntimeMode::AutonomousHost,
        ),
    )
    .expect("autonomous remote spawn enters MaterializePending");
    assert!(
        authority
            .state()
            .pending_autonomous_placed_spawns
            .contains(&identity("pending-auto"))
    );

    assert!(
        MobMachineMutator::apply(
            &mut authority,
            refresh_host_capabilities_input_with_tracked_contract(&host, 3, 3, false, false),
        )
        .is_err(),
        "pending autonomous materialization must retain durable tracked V4 host capabilities"
    );
}

#[test]
fn revoke_host_clears_every_host_fact_but_keeps_placement() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-b");
    bind_owner_bridge(&mut authority);
    bind_host(&mut authority, &host, 1, HostCaps::FULL);
    seed_remote_member(
        &mut authority,
        "remote-alpha",
        0,
        &host,
        SpawnPolicyRuntimeMode::TurnDriven,
    );

    let revoked = MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RevokeHost {
            host_id: host.clone(),
            binding_generation: 1,
        },
    )
    .expect("RevokeHost accepted for a tracked host");
    assert!(revoked.effects().iter().any(|effect| matches!(
        effect,
        MobMachineEffect::HostRevoked { host_id, .. } if host_id == &host
    )));

    let state = authority.state();
    assert!(!state.mob_hosts.contains(&host));
    assert!(!state.host_bind_phase.contains_key(&host));
    assert!(!state.host_public_keys.contains_key(&host));
    assert!(!state.host_endpoints.contains_key(&host));
    assert!(!state.host_authority_epochs.contains_key(&host));
    assert!(!state.host_durable_sessions.contains_key(&host));
    assert!(!state.host_live_endpoints.contains_key(&host));
    assert!(!state.host_engine_versions.contains_key(&host));
    assert_eq!(
        state.member_placement.get(&identity("remote-alpha")),
        Some(&host),
        "placed members KEEP member_placement across revoke (§9 revival ladder owns re-placement)",
    );
    check_multi_host_invariants(state);
}

#[test]
fn retained_placement_replacement_bind_is_disjoint_until_atomic_commit_or_revoke() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-replacement");
    bind_owner_bridge(&mut authority);
    bind_host_at_generation(&mut authority, &host, 1, 1, HostCaps::FULL);
    seed_remote_member(
        &mut authority,
        "remote-alpha",
        0,
        &host,
        SpawnPolicyRuntimeMode::TurnDriven,
    );
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RevokeHost {
            host_id: host.clone(),
            binding_generation: 1,
        },
    )
    .expect("old host revokes while placement is retained");

    let endpoint = PeerAddress(format!("tcp://hosts/{}", host.0));
    let begin = MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::BeginHostBind {
            host_id: host.clone(),
            expected_endpoint: endpoint.clone(),
            binding_generation: 2,
        },
    )
    .expect("replacement bind opens without exposing Requested phase");
    assert!(begin.effects().iter().any(|effect| matches!(
        effect,
        MobMachineEffect::RequestHostBind { host_id, binding_generation: 2, .. }
            if host_id == &host
    )));
    let state = authority.state();
    assert!(!state.mob_hosts.contains(&host));
    assert!(!state.host_bind_phase.contains_key(&host));
    assert_eq!(
        state.replacement_host_bind_endpoints.get(&host),
        Some(&endpoint)
    );
    assert_eq!(
        state.replacement_host_binding_generations.get(&host),
        Some(&2),
    );

    assert!(
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::SubscribeAgentEvents {
                agent_identity: identity("remote-alpha"),
            },
        )
        .is_err(),
        "remote actions may not emit while replacement binding is only requested",
    );
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::BeginHostBind {
            host_id: host.clone(),
            expected_endpoint: endpoint.clone(),
            binding_generation: 2,
        },
    )
    .expect("exact replacement request retry converges");
    assert!(
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::BeginHostBind {
                host_id: host.clone(),
                expected_endpoint: PeerAddress("tcp://hosts/drift".to_string()),
                binding_generation: 2,
            },
        )
        .is_err(),
        "replacement endpoint drift must reject",
    );
    assert!(
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::BeginHostBind {
                host_id: host.clone(),
                expected_endpoint: endpoint.clone(),
                binding_generation: 3,
            },
        )
        .is_err(),
        "replacement generation drift must reject",
    );

    MobMachineMutator::apply(
        &mut authority,
        commit_host_bind_input_at_generation(&host, 1, 2, HostCaps::FULL),
    )
    .expect("replacement commit atomically restores Bound");
    let state = authority.state();
    assert_eq!(
        state.host_bind_phase.get(&host),
        Some(&HostBindPhase::Bound)
    );
    assert!(state.mob_hosts.contains(&host));
    assert!(!state.replacement_host_bind_endpoints.contains_key(&host));
    assert!(
        !state
            .replacement_host_binding_generations
            .contains_key(&host)
    );

    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RevokeHost {
            host_id: host.clone(),
            binding_generation: 2,
        },
    )
    .expect("replacement binding revokes");
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::BeginHostBind {
            host_id: host.clone(),
            expected_endpoint: endpoint,
            binding_generation: 3,
        },
    )
    .expect("next replacement request opens");
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RevokeHost {
            host_id: host.clone(),
            binding_generation: 3,
        },
    )
    .expect("requested replacement revoke clears its exact request tuple");
    assert!(
        !authority
            .state()
            .replacement_host_bind_endpoints
            .contains_key(&host)
    );
    assert!(
        !authority
            .state()
            .replacement_host_binding_generations
            .contains_key(&host)
    );
}

/// FLAG-3: `RecoverHostBinding` (the `RecoverSupervisorAuthority`-style
/// recovery signal fed from a durable `MobHostAuthorityRecord`) restores the
/// FULL bound-host fact set — membership, key, endpoint, epoch, phase, every
/// capability map, and the live endpoint — without any bind ceremony.
#[test]
fn recover_host_binding_signal_restores_all_host_facts() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-b");

    let recover_signal = |host: &HostId, live: bool| MobMachineSignal::RecoverHostBinding {
        host_id: host.clone(),
        pubkey: PeerSigningKey([9; 32]),
        endpoint: PeerAddress(format!("tcp://hosts/{}", host.0)),
        epoch: 7,
        binding_generation: 1,
        protocol_min: 4,
        protocol_max: 4,
        engine_version: "0.7.22-test".to_string(),
        durable_sessions: true,
        autonomous_members: false,
        hard_cancel_member: true,
        tracked_input_cancel: true,
        memory_store: true,
        mcp: false,
        resolvable_providers: BTreeSet::from(["anthropic".to_string()]),
        approval_forwarding: true,
        member_work_orders: false,
        live_endpoint: live.then(|| LiveWsEndpointUrl(format!("wss://hosts/{}/live", host.0))),
    };

    let recovered = authority
        .apply_signal(recover_signal(&host, true))
        .expect("recovery of an untracked host must fire");
    assert!(
        recovered.effects().is_empty(),
        "recovery is not a ceremony event — no effects, got {:?}",
        recovered.effects()
    );

    let state = authority.state();
    assert!(state.mob_hosts.contains(&host));
    assert_eq!(
        state.host_bind_phase.get(&host),
        Some(&HostBindPhase::Bound),
        "records exist only for Bound hosts, so recovery restores Bound"
    );
    assert_eq!(
        state.host_public_keys.get(&host),
        Some(&PeerSigningKey([9; 32]))
    );
    assert_eq!(
        state.host_endpoints.get(&host),
        Some(&PeerAddress("tcp://hosts/host-b".to_string()))
    );
    assert_eq!(state.host_authority_epochs.get(&host), Some(&7));
    assert_eq!(state.host_protocol_min.get(&host), Some(&4));
    assert_eq!(state.host_protocol_max.get(&host), Some(&4));
    assert_eq!(
        state.host_engine_versions.get(&host),
        Some(&"0.7.22-test".to_string())
    );
    assert_eq!(state.host_durable_sessions.get(&host), Some(&true));
    assert_eq!(state.host_autonomous_members.get(&host), Some(&false));
    assert_eq!(state.host_hard_cancel_member.get(&host), Some(&true));
    assert_eq!(state.host_memory_store.get(&host), Some(&true));
    assert_eq!(state.host_mcp.get(&host), Some(&false));
    assert_eq!(state.host_approval_forwarding.get(&host), Some(&true));
    assert!(
        state
            .host_resolvable_providers
            .get(&host)
            .expect("providers recovered")
            .contains("anthropic")
    );
    assert_eq!(
        state.host_live_endpoints.get(&host),
        Some(&LiveWsEndpointUrl("wss://hosts/host-b/live".to_string()))
    );
    check_multi_host_invariants(state);

    // A recovered host is a full bind fact: rebind at a higher epoch works
    // without any fresh ceremony.
    let rebound = MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::HostRebound {
            host_id: host.clone(),
            epoch: 8,
            binding_generation: 1,
            protocol_min: 4,
            protocol_max: 4,
            engine_version: "0.7.23-test".to_string(),
            durable_sessions: true,
            autonomous_members: false,
            hard_cancel_member: true,
            tracked_input_cancel: true,
            memory_store: true,
            mcp: false,
            resolvable_providers: BTreeSet::new(),
            approval_forwarding: true,
            member_work_orders: false,
            live_endpoint: None,
        },
    )
    .expect("rebind over a recovered binding accepted");
    assert!(rebound.effects().iter().any(|effect| matches!(
        effect,
        MobMachineEffect::HostReboundRecorded { epoch: 8, .. }
    )));

    // Double recovery for the same host fails loud on the guard instead of
    // silently overwriting live facts (the RecoverSupervisorAuthority
    // posture).
    assert!(
        authority.apply_signal(recover_signal(&host, true)).is_err(),
        "recovering an already-tracked host must be rejected"
    );

    // A live-incapable record recovers with NO live endpoint entry (absence
    // is the fact; no shadow boolean).
    let host_c = host_id("host-c");
    authority
        .apply_signal(recover_signal(&host_c, false))
        .expect("recovery of a second host must fire");
    assert!(
        !authority.state().host_live_endpoints.contains_key(&host_c),
        "live-incapable recovery must not synthesize a live endpoint"
    );
    check_multi_host_invariants(authority.state());
}

#[test]
fn recovered_generation_highwater_forces_fresh_bind_to_advance() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-highwater");
    authority
        .apply_signal(MobMachineSignal::RecoverHostBindingGenerationHighwater {
            host_id: host.clone(),
            binding_generation: 4,
        })
        .expect("durable generation tombstone recovers");
    assert!(
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::BeginHostBind {
                host_id: host.clone(),
                expected_endpoint: PeerAddress("tcp://hosts/highwater".to_string()),
                binding_generation: 4,
            },
        )
        .is_err(),
        "a fresh bind may not reuse the recovered generation tombstone",
    );
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::BeginHostBind {
            host_id: host,
            expected_endpoint: PeerAddress("tcp://hosts/highwater".to_string()),
            binding_generation: 5,
        },
    )
    .expect("the next generation advances beyond recovered highwater");
}

#[test]
fn host_generation_recovery_takes_the_maximum_in_every_recovery_phase() {
    for phase in [
        MobPhase::Running,
        MobPhase::Stopped,
        MobPhase::Completed,
        MobPhase::Destroyed,
    ] {
        for (logged, durable) in [(2, 1), (1, 2), (2, 2), (u64::MAX, 1)] {
            let host = host_id("host-generation-recovery");
            let other = host_id("independent-host");
            let mut state = MobMachineAuthority::new().state().clone();
            state.lifecycle_phase = phase;
            // A stopped snapshot must carry the stop admission hold.
            state.member_run_starts_held = phase == MobPhase::Stopped;
            state
                .host_binding_generation_highwater
                .insert(host.clone(), logged);
            state
                .host_binding_generation_highwater
                .insert(other.clone(), 7);
            let mut authority =
                MobMachineAuthority::recover_from_state(state).expect("valid recovery state");
            authority
                .apply_signal(MobMachineSignal::RecoverHostBindingGenerationHighwater {
                    host_id: host.clone(),
                    binding_generation: durable,
                })
                .unwrap_or_else(|error| {
                    panic!("phase {phase:?}, log {logged}, durable {durable}: {error}")
                });
            assert_eq!(
                authority.state().host_binding_generation_highwater[&host],
                logged.max(durable)
            );
            assert_eq!(
                authority.state().host_binding_generation_highwater[&other],
                7
            );
            assert!(
                authority.state().host_bind_phase.is_empty(),
                "a generation floor is not proof of an active binding"
            );
            assert!(
                authority
                    .state()
                    .confirmed_host_binding_revocations
                    .is_empty(),
                "a generation floor is not an authenticated revoke terminal"
            );
        }
    }
}

#[test]
fn host_generation_recovery_still_refuses_zero() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-generation-zero");
    assert!(
        authority
            .apply_signal(MobMachineSignal::RecoverHostBindingGenerationHighwater {
                host_id: host.clone(),
                binding_generation: 0,
            })
            .is_err()
    );
    assert!(
        !authority
            .state()
            .host_binding_generation_highwater
            .contains_key(&host)
    );
}

#[test]
fn host_generation_recovery_higher_durable_row_raises_an_existing_floor() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-generation-higher");
    for binding_generation in [2, 5] {
        authority
            .apply_signal(MobMachineSignal::RecoverHostBindingGenerationHighwater {
                host_id: host.clone(),
                binding_generation,
            })
            .expect("positive higher floor is recoverable");
        assert_eq!(
            authority.state().host_binding_generation_highwater[&host],
            binding_generation
        );
    }
}

#[test]
fn host_generation_recovery_preserves_ordinary_and_replacement_request_generations() {
    for replacement in [false, true] {
        let mut authority = MobMachineAuthority::new();
        let host = host_id("host-generation-request");
        authority
            .apply_signal(MobMachineSignal::RecoverHostBindRequest {
                host_id: host.clone(),
                expected_endpoint: PeerAddress("tcp://hosts/pending".into()),
                binding_generation: 2,
                replacement,
            })
            .expect("unfinished generation-two request recovers first");
        authority
            .apply_signal(MobMachineSignal::RecoverHostBindingGenerationHighwater {
                host_id: host.clone(),
                binding_generation: 1,
            })
            .expect("last revoked generation cannot refuse an unfinished later request");
        assert_eq!(
            authority.state().host_binding_generation_highwater[&host],
            2
        );
        if replacement {
            assert_eq!(
                authority.state().replacement_host_binding_generations[&host],
                2
            );
            assert!(!authority.state().host_bind_phase.contains_key(&host));
        } else {
            assert_eq!(authority.state().host_binding_generations[&host], 2);
            assert_eq!(
                authority.state().host_bind_phase[&host],
                HostBindPhase::Requested
            );
        }
        check_multi_host_invariants(authority.state());
    }
}

#[test]
fn host_generation_recovery_still_refuses_a_stale_bound_record() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-generation-stale-binding");
    authority
        .apply_signal(MobMachineSignal::RecoverHostBindingGenerationHighwater {
            host_id: host.clone(),
            binding_generation: 2,
        })
        .expect("generation two floor");
    let result = authority.apply_signal(MobMachineSignal::RecoverHostBinding {
        host_id: host.clone(),
        pubkey: PeerSigningKey([9; 32]),
        endpoint: PeerAddress("tcp://hosts/stale".into()),
        epoch: 7,
        binding_generation: 1,
        protocol_min: 4,
        protocol_max: 4,
        engine_version: "test".into(),
        durable_sessions: true,
        autonomous_members: false,
        hard_cancel_member: true,
        tracked_input_cancel: true,
        memory_store: true,
        mcp: false,
        resolvable_providers: BTreeSet::new(),
        approval_forwarding: true,
        member_work_orders: false,
        live_endpoint: None,
    });
    assert!(
        result.is_err(),
        "a lower active binding is still corruption"
    );
    assert_eq!(
        authority.state().host_binding_generation_highwater[&host],
        2
    );
    assert!(authority.state().host_bind_phase.is_empty());
}

#[test]
fn legacy_zero_generation_binding_recovers_revokes_and_reopens_at_one() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-legacy-zero");
    authority
        .apply_signal(MobMachineSignal::RecoverHostBinding {
            host_id: host.clone(),
            pubkey: PeerSigningKey([9; 32]),
            endpoint: PeerAddress("tcp://hosts/legacy-zero".to_string()),
            epoch: 7,
            binding_generation: 0,
            protocol_min: 4,
            protocol_max: 4,
            engine_version: "legacy".to_string(),
            durable_sessions: true,
            autonomous_members: false,
            hard_cancel_member: false,
            tracked_input_cancel: false,
            memory_store: false,
            mcp: false,
            resolvable_providers: BTreeSet::new(),
            approval_forwarding: false,
            member_work_orders: false,
            live_endpoint: None,
        })
        .expect("legacy zero-generation active binding recovers");
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RevokeHost {
            host_id: host.clone(),
            binding_generation: 0,
        },
    )
    .expect("legacy binding revokes at its exact zero generation");
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::BeginHostBind {
            host_id: host,
            expected_endpoint: PeerAddress("tcp://hosts/legacy-zero".to_string()),
            binding_generation: 1,
        },
    )
    .expect("fresh binding starts at generation one after legacy zero");
}

// ==========================================================================
// Remote spawn ladder (§6.1/§15.4/§18.9/§19.L1/L5)
// ==========================================================================

/// Table-driven denial coverage: each observation fires exactly its typed
/// admission cause.
#[test]
fn remote_spawn_denials_are_typed_per_cause() {
    type Mutator = fn(&mut MobMachineInput);
    let flag_cases: [(&str, Mutator, MobSpawnMemberAdmissionKind); 10] = [
        (
            "rust_bundles",
            |input| {
                if let MobMachineInput::BeginSpawnExec {
                    rust_bundles_present,
                    ..
                } = input
                {
                    *rust_bundles_present = true;
                }
            },
            MobSpawnMemberAdmissionKind::NonPortableRustBundles,
        ),
        (
            "per_spawn_external_tools",
            |input| {
                if let MobMachineInput::BeginSpawnExec {
                    per_spawn_external_tools_present,
                    ..
                } = input
                {
                    *per_spawn_external_tools_present = true;
                }
            },
            MobSpawnMemberAdmissionKind::NonPortablePerSpawnExternalTools,
        ),
        (
            "mob_default_external_tools",
            |input| {
                if let MobMachineInput::BeginSpawnExec {
                    mob_default_external_tools_present,
                    ..
                } = input
                {
                    *mob_default_external_tools_present = true;
                }
            },
            MobSpawnMemberAdmissionKind::NonPortableMobDefaultExternalTools,
        ),
        (
            "default_llm_client_override",
            |input| {
                if let MobMachineInput::BeginSpawnExec {
                    default_llm_client_override_present,
                    ..
                } = input
                {
                    *default_llm_client_override_present = true;
                }
            },
            MobSpawnMemberAdmissionKind::NonPortableDefaultLlmClientOverride,
        ),
        (
            "host_surface_mcp_allowlist",
            |input| {
                if let MobMachineInput::BeginSpawnExec {
                    host_surface_mcp_allowlist_present,
                    ..
                } = input
                {
                    *host_surface_mcp_allowlist_present = true;
                }
            },
            MobSpawnMemberAdmissionKind::NonPortableHostSurfaceMcpAllowlist,
        ),
        (
            "inherited_tool_filter",
            |input| {
                if let MobMachineInput::BeginSpawnExec {
                    inherited_tool_filter_present,
                    ..
                } = input
                {
                    *inherited_tool_filter_present = true;
                }
            },
            MobSpawnMemberAdmissionKind::NonPortableInheritedToolFilter,
        ),
        (
            "workgraph_required",
            |input| {
                if let MobMachineInput::BeginSpawnExec {
                    workgraph_required, ..
                } = input
                {
                    *workgraph_required = true;
                }
            },
            MobSpawnMemberAdmissionKind::NonPortableWorkgraphTools,
        ),
        (
            "shell_env",
            |input| {
                if let MobMachineInput::BeginSpawnExec {
                    shell_env_present, ..
                } = input
                {
                    *shell_env_present = true;
                }
            },
            MobSpawnMemberAdmissionKind::SecretBearingShellEnv,
        ),
        (
            "mcp_stdio_env",
            |input| {
                if let MobMachineInput::BeginSpawnExec {
                    mcp_stdio_env_present,
                    ..
                } = input
                {
                    *mcp_stdio_env_present = true;
                }
            },
            MobSpawnMemberAdmissionKind::SecretBearingMcpStdioEnv,
        ),
        (
            "mcp_http_headers",
            |input| {
                if let MobMachineInput::BeginSpawnExec {
                    mcp_http_headers_present,
                    ..
                } = input
                {
                    *mcp_http_headers_present = true;
                }
            },
            MobSpawnMemberAdmissionKind::SecretBearingMcpHttpHeaders,
        ),
    ];

    let host = host_id("host-b");
    for (label, mutate, expected) in flag_cases {
        let mut authority = MobMachineAuthority::new();
        bind_owner_bridge(&mut authority);
        bind_host(&mut authority, &host, 1, HostCaps::FULL);
        authorize_spawn_profile(
            &mut authority,
            "alpha",
            0,
            Some(resolved_spec_digest("alpha", 0)),
        );
        let mut input = begin_spawn_remote("alpha", 0, &host, SpawnPolicyRuntimeMode::TurnDriven);
        mutate(&mut input);
        let transition = MobMachineMutator::apply(&mut authority, input)
            .expect("denial arms are pure classification self-loops");
        assert_eq!(
            spawn_admission(&transition),
            Some(expected),
            "portability flag {label} must resolve its own typed denial",
        );
        assert!(
            !authority
                .state()
                .spawn_exec_phase
                .contains_key(&identity("alpha")),
            "a denied remote spawn must not open a ladder window ({label})",
        );
        assert!(
            !authority
                .state()
                .member_placement
                .contains_key(&identity("alpha")),
            "a denied remote spawn must not record placement ({label})",
        );
    }

    // Host not bound.
    {
        let mut authority = MobMachineAuthority::new();
        bind_owner_bridge(&mut authority);
        authorize_spawn_profile(
            &mut authority,
            "alpha",
            0,
            Some(resolved_spec_digest("alpha", 0)),
        );
        let transition = MobMachineMutator::apply(
            &mut authority,
            begin_spawn_remote(
                "alpha",
                0,
                &host_id("never-bound"),
                SpawnPolicyRuntimeMode::TurnDriven,
            ),
        )
        .expect("host-not-bound denial fires");
        assert_eq!(
            spawn_admission(&transition),
            Some(MobSpawnMemberAdmissionKind::HostNotBound),
        );
    }

    // Missing capability: autonomous_members for an AutonomousHost spawn.
    {
        let mut authority = MobMachineAuthority::new();
        bind_owner_bridge(&mut authority);
        bind_host(
            &mut authority,
            &host,
            1,
            HostCaps {
                autonomous_members: false,
                ..HostCaps::FULL
            },
        );
        authorize_spawn_profile(
            &mut authority,
            "alpha",
            0,
            Some(resolved_spec_digest("alpha", 0)),
        );
        let transition = MobMachineMutator::apply(
            &mut authority,
            begin_spawn_remote("alpha", 0, &host, SpawnPolicyRuntimeMode::AutonomousHost),
        )
        .expect("missing autonomous_members denial fires");
        assert_eq!(
            spawn_admission(&transition),
            Some(MobSpawnMemberAdmissionKind::MissingHostCapabilityAutonomousMembers),
        );
    }

    // Missing capability: durable_sessions for an AutonomousHost spawn.
    {
        let mut authority = MobMachineAuthority::new();
        bind_owner_bridge(&mut authority);
        bind_host(
            &mut authority,
            &host,
            1,
            HostCaps {
                durable_sessions: false,
                ..HostCaps::FULL
            },
        );
        authorize_spawn_profile(
            &mut authority,
            "alpha",
            0,
            Some(resolved_spec_digest("alpha", 0)),
        );
        let transition = MobMachineMutator::apply(
            &mut authority,
            begin_spawn_remote("alpha", 0, &host, SpawnPolicyRuntimeMode::AutonomousHost),
        )
        .expect("missing durable_sessions denial fires");
        assert_eq!(
            spawn_admission(&transition),
            Some(MobSpawnMemberAdmissionKind::MissingHostCapabilityDurableSessions),
        );
    }

    // Missing capability: tracked_input_cancel for an AutonomousHost spawn.
    {
        let mut authority = MobMachineAuthority::new();
        bind_owner_bridge(&mut authority);
        bind_host(
            &mut authority,
            &host,
            1,
            HostCaps {
                tracked_input_cancel: false,
                ..HostCaps::FULL
            },
        );
        authorize_spawn_profile(
            &mut authority,
            "alpha",
            0,
            Some(resolved_spec_digest("alpha", 0)),
        );
        let transition = MobMachineMutator::apply(
            &mut authority,
            begin_spawn_remote("alpha", 0, &host, SpawnPolicyRuntimeMode::AutonomousHost),
        )
        .expect("missing tracked_input_cancel denial fires");
        assert_eq!(
            spawn_admission(&transition),
            Some(MobSpawnMemberAdmissionKind::MissingHostCapabilityTrackedInputCancel),
        );
    }

    // Missing capability: the host's protocol range excludes tracked-turn V4.
    {
        let mut authority = MobMachineAuthority::new();
        bind_owner_bridge(&mut authority);
        bind_host(&mut authority, &host, 1, HostCaps::FULL);
        MobMachineMutator::apply(
            &mut authority,
            refresh_host_capabilities_input_with_tracked_contract(&host, 5, 5, true, true),
        )
        .expect("unplaced host may advertise a newer-only protocol range");
        authorize_spawn_profile(
            &mut authority,
            "alpha",
            0,
            Some(resolved_spec_digest("alpha", 0)),
        );
        let transition = MobMachineMutator::apply(
            &mut authority,
            begin_spawn_remote("alpha", 0, &host, SpawnPolicyRuntimeMode::AutonomousHost),
        )
        .expect("missing protocol V4 denial fires");
        assert_eq!(
            spawn_admission(&transition),
            Some(MobSpawnMemberAdmissionKind::MissingHostCapabilityProtocolV4),
        );
    }

    // Missing capability: memory_store when profiled.
    {
        let mut authority = MobMachineAuthority::new();
        bind_owner_bridge(&mut authority);
        bind_host(
            &mut authority,
            &host,
            1,
            HostCaps {
                memory_store: false,
                ..HostCaps::FULL
            },
        );
        authorize_spawn_profile(
            &mut authority,
            "alpha",
            0,
            Some(resolved_spec_digest("alpha", 0)),
        );
        let mut input = begin_spawn_remote("alpha", 0, &host, SpawnPolicyRuntimeMode::TurnDriven);
        if let MobMachineInput::BeginSpawnExec {
            memory_required, ..
        } = &mut input
        {
            *memory_required = true;
        }
        let transition = MobMachineMutator::apply(&mut authority, input)
            .expect("missing memory_store denial fires");
        assert_eq!(
            spawn_admission(&transition),
            Some(MobSpawnMemberAdmissionKind::MissingHostCapabilityMemoryStore),
        );
    }

    // Missing capability: mcp when profiled.
    {
        let mut authority = MobMachineAuthority::new();
        bind_owner_bridge(&mut authority);
        bind_host(
            &mut authority,
            &host,
            1,
            HostCaps {
                mcp: false,
                ..HostCaps::FULL
            },
        );
        authorize_spawn_profile(
            &mut authority,
            "alpha",
            0,
            Some(resolved_spec_digest("alpha", 0)),
        );
        let mut input = begin_spawn_remote("alpha", 0, &host, SpawnPolicyRuntimeMode::TurnDriven);
        if let MobMachineInput::BeginSpawnExec { mcp_required, .. } = &mut input {
            *mcp_required = true;
        }
        let transition =
            MobMachineMutator::apply(&mut authority, input).expect("missing mcp denial fires");
        assert_eq!(
            spawn_admission(&transition),
            Some(MobSpawnMemberAdmissionKind::MissingHostCapabilityMcp),
        );
    }

    // §19.L5: owner-bridge-less mobs cannot place members remotely.
    {
        let mut authority = MobMachineAuthority::new();
        bind_host(&mut authority, &host, 1, HostCaps::FULL);
        authorize_spawn_profile(
            &mut authority,
            "alpha",
            0,
            Some(resolved_spec_digest("alpha", 0)),
        );
        let transition = MobMachineMutator::apply(
            &mut authority,
            begin_spawn_remote("alpha", 0, &host, SpawnPolicyRuntimeMode::TurnDriven),
        )
        .expect("owner-bridge-absent denial fires");
        assert_eq!(
            spawn_admission(&transition),
            Some(MobSpawnMemberAdmissionKind::OwnerBridgeSessionAbsent),
        );
    }

    // §19.L1: a resume id bound to a different placement is a typed mismatch.
    {
        let mut authority = MobMachineAuthority::new();
        bind_owner_bridge(&mut authority);
        bind_host(&mut authority, &host, 1, HostCaps::FULL);
        let local_binding = seed_local_member(
            &mut authority,
            "alpha",
            0,
            SpawnPolicyRuntimeMode::TurnDriven,
        );
        authorize_spawn_profile(
            &mut authority,
            "alpha",
            1,
            Some(resolved_spec_digest("alpha", 1)),
        );
        let mut input = begin_spawn_remote("alpha", 1, &host, SpawnPolicyRuntimeMode::TurnDriven);
        if let MobMachineInput::BeginSpawnExec {
            resume_session_id, ..
        } = &mut input
        {
            *resume_session_id = Some(local_binding);
        }
        let transition = MobMachineMutator::apply(&mut authority, input)
            .expect("resume placement mismatch denial fires");
        assert_eq!(
            spawn_admission(&transition),
            Some(MobSpawnMemberAdmissionKind::LaunchModePlacementMismatch),
        );
    }

    // §15.4: remote placement requires the resolved spec digest.
    {
        let mut authority = MobMachineAuthority::new();
        bind_owner_bridge(&mut authority);
        bind_host(&mut authority, &host, 1, HostCaps::FULL);
        authorize_spawn_profile(&mut authority, "alpha", 0, None);
        let transition = MobMachineMutator::apply(
            &mut authority,
            begin_spawn_remote("alpha", 0, &host, SpawnPolicyRuntimeMode::TurnDriven),
        )
        .expect("digest-absent denial fires");
        assert_eq!(
            spawn_admission(&transition),
            Some(MobSpawnMemberAdmissionKind::ResolvedSpecDigestAbsent),
        );
    }
}

#[test]
fn remote_spawn_ladder_enters_materialize_pending_and_commits_from_ack() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-b");
    bind_owner_bridge(&mut authority);
    bind_host(&mut authority, &host, 1, HostCaps::FULL);
    let resolved = resolved_spec_digest("alpha", 0);
    authorize_spawn_profile(&mut authority, "alpha", 0, Some(resolved.clone()));

    let opened = MobMachineMutator::apply(
        &mut authority,
        begin_spawn_remote("alpha", 0, &host, SpawnPolicyRuntimeMode::TurnDriven),
    )
    .expect("all-clean remote spawn must open MaterializePending");
    assert_eq!(
        authority.state().spawn_exec_phase.get(&identity("alpha")),
        Some(&SpawnExecPhase::MaterializePending),
    );
    assert_eq!(
        authority.state().member_placement.get(&identity("alpha")),
        Some(&host),
    );
    let request = opened.effects().iter().find_map(|effect| match effect {
        MobMachineEffect::RequestMemberMaterialization {
            agent_identity,
            spec_digest,
            host,
            ..
        } => Some((agent_identity.clone(), spec_digest.clone(), host.clone())),
        _ => None,
    });
    assert_eq!(
        request,
        Some((identity("alpha"), resolved.clone(), host.clone())),
        "the materialization request must carry the MACHINE-authorized digest",
    );

    // A mismatched digest echo must not commit (fail-closed).
    let ack_session = session_id("member-host-session-alpha");
    assert!(
        MobMachineMutator::apply(
            &mut authority,
            commit_membership_remote(
                "alpha",
                0,
                &ack_session,
                Some("tampered-digest".to_string()),
                "0.7.22-test",
            ),
        )
        .is_err(),
        "a mismatched spec digest echo must reject the remote membership commit",
    );

    // A mismatched engine version must not commit either (the
    // HostEngineVersionChanged failure path applies instead).
    assert!(
        MobMachineMutator::apply(
            &mut authority,
            commit_membership_remote("alpha", 0, &ack_session, Some(resolved.clone()), "9.9.9"),
        )
        .is_err(),
        "an ack engine version differing from the bound host record must reject the commit",
    );

    // The matched ack commits: roster truth published from the ack.
    let commit = MobMachineMutator::apply(
        &mut authority,
        commit_membership_remote("alpha", 0, &ack_session, Some(resolved), "0.7.22-test"),
    )
    .expect("matched ack must commit the remote membership");
    let state = authority.state();
    assert_eq!(
        state.spawn_exec_phase.get(&identity("alpha")),
        Some(&SpawnExecPhase::MembershipCommitted),
    );
    assert_eq!(
        state.member_session_bindings.get(&identity("alpha")),
        Some(&ack_session),
    );
    assert_eq!(
        state.member_peer_ids.get(&identity("alpha")),
        Some(&PeerId("peer-alpha".to_string())),
    );
    assert_eq!(
        state.member_peer_endpoints.get(&identity("alpha")),
        Some(&member_endpoint("alpha", 3)),
    );
    assert!(
        !state
            .spawn_profile_authority_resolved_spec_digests
            .contains_key(&identity("alpha")),
        "the single-shot resolved digest must be consumed at commit",
    );
    assert!(commit.effects().iter().any(|effect| matches!(
        effect,
        MobMachineEffect::MemberPeerRegistered { agent_identity, peer_id }
            if agent_identity == &identity("alpha") && peer_id == &PeerId("peer-alpha".to_string())
    )));
    assert!(commit.effects().iter().any(|effect| matches!(
        effect,
        MobMachineEffect::MemberSessionBindingChanged {
            old_session_id: None,
            new_session_id: Some(_),
            ..
        }
    )));
    check_multi_host_invariants(state);
}

/// A placed member is never exempt from the definition's wiring rules: its
/// membership commit refuses an exempt spec (`placed_not_exempt`), and the
/// same ack commits once the spec is bound by the rules.
#[test]
fn a_placed_membership_commit_refuses_a_definition_wiring_exemption() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-exempt");
    bind_owner_bridge(&mut authority);
    bind_host(&mut authority, &host, 1, HostCaps::FULL);
    let resolved = resolved_spec_digest("alpha", 0);
    authorize_spawn_profile(&mut authority, "alpha", 0, Some(resolved.clone()));
    MobMachineMutator::apply(
        &mut authority,
        begin_spawn_remote("alpha", 0, &host, SpawnPolicyRuntimeMode::TurnDriven),
    )
    .expect("all-clean remote spawn must open MaterializePending");
    let ack_session = session_id("member-host-session-alpha");
    let mut exempt_commit = commit_membership_remote(
        "alpha",
        0,
        &ack_session,
        Some(resolved.clone()),
        "0.7.22-test",
    );
    if let MobMachineInput::CommitSpawnMembership {
        definition_wiring_exempt,
        ..
    } = &mut exempt_commit
    {
        *definition_wiring_exempt = true;
    }
    assert!(
        MobMachineMutator::apply(&mut authority, exempt_commit).is_err(),
        "a placed membership commit refuses an exempt spec",
    );
    assert_eq!(
        authority.state().spawn_exec_phase.get(&identity("alpha")),
        Some(&SpawnExecPhase::MaterializePending),
        "the refused commit leaves the ladder where it was",
    );
    MobMachineMutator::apply(
        &mut authority,
        commit_membership_remote("alpha", 0, &ack_session, Some(resolved), "0.7.22-test"),
    )
    .expect("the bound spec's ack commits the placed membership");
    assert!(
        authority.state().member_definition_wiring_exempt.is_empty(),
        "the placed member is bound by the definition's wiring rules",
    );
    check_multi_host_invariants(authority.state());
}

#[test]
fn remote_materialize_ack_cannot_cross_revoke_and_fresh_host_binding() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-binding-aba");
    bind_owner_bridge(&mut authority);
    bind_host_at_generation(&mut authority, &host, 1, 1, HostCaps::FULL);
    let resolved = resolved_spec_digest("alpha", 0);
    authorize_spawn_profile(&mut authority, "alpha", 0, Some(resolved.clone()));
    MobMachineMutator::apply(
        &mut authority,
        begin_spawn_remote("alpha", 0, &host, SpawnPolicyRuntimeMode::TurnDriven),
    )
    .expect("old binding opens remote materialization");
    assert_eq!(
        authority
            .state()
            .pending_placed_spawn_host_binding_generations
            .get(&identity("alpha")),
        Some(&1),
    );

    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RevokeHost {
            host_id: host.clone(),
            binding_generation: 1,
        },
    )
    .expect("old binding revokes");
    bind_host_at_generation(&mut authority, &host, 1, 2, HostCaps::FULL);

    let ack_session = session_id("old-binding-materialize-ack");
    assert!(
        MobMachineMutator::apply(
            &mut authority,
            commit_membership_remote("alpha", 0, &ack_session, Some(resolved), "0.7.22-test",),
        )
        .is_err(),
        "an ACK minted under binding generation 1 must not publish membership under generation 2",
    );
    assert!(
        !authority
            .state()
            .identity_to_runtime
            .contains_key(&identity("alpha"))
    );
    assert!(
        !authority
            .state()
            .member_session_bindings
            .contains_key(&identity("alpha"))
    );
}

#[test]
fn materialization_abort_retains_placement_until_exact_carrier_cleanup_resolves() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-b");
    bind_owner_bridge(&mut authority);
    bind_host(&mut authority, &host, 1, HostCaps::FULL);
    authorize_spawn_profile(
        &mut authority,
        "alpha",
        0,
        Some(resolved_spec_digest("alpha", 0)),
    );
    MobMachineMutator::apply(
        &mut authority,
        begin_spawn_remote("alpha", 0, &host, SpawnPolicyRuntimeMode::TurnDriven),
    )
    .expect("remote spawn opens MaterializePending");

    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RecordMemberMaterializationFailure {
            agent_identity: identity("alpha"),
            kind: "HostEngineVersionChanged".to_string(),
        },
    )
    .expect("failure recording accepted while MaterializePending");
    assert_eq!(
        authority
            .state()
            .member_materialization_failures
            .get(&identity("alpha")),
        Some(&"HostEngineVersionChanged".to_string()),
    );
    assert_eq!(
        authority.state().spawn_exec_phase.get(&identity("alpha")),
        Some(&SpawnExecPhase::MaterializePending),
        "the ladder rung must stay MaterializePending so retry is idempotent",
    );

    // Final abort closes the spawn rung and clears the transient failure, but
    // retains placement and the exact pending-carrier tuple until the durable
    // compare-delete has been authorized and confirmed.
    let abort = MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::AbortSpawnExec {
            agent_identity: identity("alpha"),
        },
    )
    .expect("abort accepted");
    let state = authority.state();
    assert!(!state.spawn_exec_phase.contains_key(&identity("alpha")));
    assert_eq!(state.member_placement.get(&identity("alpha")), Some(&host));
    assert!(
        !state
            .member_materialization_failures
            .contains_key(&identity("alpha"))
    );
    let obligation = state
        .pending_placed_carrier_cleanup
        .iter()
        .next()
        .cloned()
        .expect("abort must open exact pending-carrier cleanup authority");
    assert!(abort.effects().iter().any(|effect| matches!(
        effect,
        MobMachineEffect::PlacedCarrierCleanupRequested { obligation: emitted }
            if emitted == &obligation
    )));

    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::AuthorizePlacedCarrierCleanup {
            obligation: obligation.clone(),
        },
    )
    .expect("exact pending-carrier cleanup must be authorized");
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::ResolvePlacedCarrierCleanup { obligation },
    )
    .expect("confirmed pending-carrier deletion must resolve cleanup");
    let state = authority.state();
    assert!(!state.member_placement.contains_key(&identity("alpha")));
    assert!(
        !state
            .pending_placed_spawn_ids
            .contains_key(&identity("alpha"))
    );
    assert!(state.pending_placed_carrier_cleanup.is_empty());
}

// ==========================================================================
// Flow step dispatch classification (§18.9)
// ==========================================================================

#[test]
fn classify_flow_step_dispatch_covers_the_four_outcome_matrix() {
    let mut authority = MobMachineAuthority::new();
    let durable_host = host_id("host-durable");
    let ephemeral_host = host_id("host-ephemeral");
    bind_owner_bridge(&mut authority);
    bind_host(&mut authority, &durable_host, 1, HostCaps::FULL);
    bind_host(
        &mut authority,
        &ephemeral_host,
        1,
        HostCaps {
            durable_sessions: false,
            ..HostCaps::FULL
        },
    );
    seed_local_member(
        &mut authority,
        "local-turn",
        0,
        SpawnPolicyRuntimeMode::TurnDriven,
    );
    seed_local_member(
        &mut authority,
        "local-auto",
        0,
        SpawnPolicyRuntimeMode::AutonomousHost,
    );
    seed_remote_member(
        &mut authority,
        "remote-turn",
        0,
        &durable_host,
        SpawnPolicyRuntimeMode::TurnDriven,
    );
    seed_remote_member(
        &mut authority,
        "remote-auto",
        0,
        &durable_host,
        SpawnPolicyRuntimeMode::AutonomousHost,
    );
    seed_remote_member(
        &mut authority,
        "remote-ephemeral",
        0,
        &ephemeral_host,
        SpawnPolicyRuntimeMode::TurnDriven,
    );

    let mut classify = |target: &str, overlay: bool| -> FlowStepDispatchKind {
        let transition = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ClassifyFlowStepDispatch {
                run_id: RunId("run-1".to_string()),
                step_id: StepId("step-1".to_string()),
                target: identity(target),
                overlay_present: overlay,
            },
        )
        .expect("dispatch classification is total over roster members");
        transition
            .effects()
            .iter()
            .find_map(|effect| match effect {
                MobMachineEffect::FlowStepDispatchClassified { dispatch, .. } => Some(*dispatch),
                _ => None,
            })
            .expect("classification must emit a dispatch verdict")
    };

    assert_eq!(classify("local-turn", false), FlowStepDispatchKind::Local);
    assert_eq!(classify("local-turn", true), FlowStepDispatchKind::Local);
    assert_eq!(
        classify("remote-turn", false),
        FlowStepDispatchKind::RemoteTurnDirective,
    );
    assert_eq!(
        classify("remote-turn", true),
        FlowStepDispatchKind::RemoteTurnDirective,
    );
    // Overlay + autonomous rejects REGARDLESS of placement.
    assert_eq!(
        classify("local-auto", true),
        FlowStepDispatchKind::RejectedOverlayAutonomous,
    );
    assert_eq!(
        classify("remote-auto", true),
        FlowStepDispatchKind::RejectedOverlayAutonomous,
    );
    assert_eq!(
        classify("remote-auto", false),
        FlowStepDispatchKind::RemoteTurnDirective,
    );
    // durable_sessions = false host: tracked turns need the durable journal.
    assert_eq!(
        classify("remote-ephemeral", false),
        FlowStepDispatchKind::RejectedHostIncapable,
    );
}

// ==========================================================================
// Obligation windows (§6.2 D4, §18 O2)
// ==========================================================================

#[test]
fn remote_turn_obligations_are_idempotent_set_semantics() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-b");
    bind_owner_bridge(&mut authority);
    bind_host(&mut authority, &host, 1, HostCaps::FULL);
    seed_remote_member(
        &mut authority,
        "remote-alpha",
        0,
        &host,
        SpawnPolicyRuntimeMode::TurnDriven,
    );

    let obligation = RemoteTurnObligation {
        agent_identity: identity("remote-alpha"),
        host_id: host.clone(),
        host_binding_generation: 1,
        member_session_id: session_id("member-host-session-remote-alpha"),
        generation: Generation(0),
        fence_token: FenceToken(1),
        dispatch_sequence: 1,
        input_id: InputId("input-1".to_string()),
        run_id: RunId("run-1".to_string()),
        step_id: StepId("step-1".to_string()),
    };

    for _ in 0..2 {
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RecordRemoteTurnObligation {
                obligation: obligation.clone(),
            },
        )
        .expect("recording is idempotent");
        assert!(
            authority
                .state()
                .pending_remote_turn_outcomes
                .contains(&obligation),
        );
    }
    seed_remote_member(
        &mut authority,
        "remote-beta",
        0,
        &host,
        SpawnPolicyRuntimeMode::TurnDriven,
    );
    let cross_member_same_input = RemoteTurnObligation {
        agent_identity: identity("remote-beta"),
        host_id: host.clone(),
        host_binding_generation: 1,
        member_session_id: session_id("member-host-session-remote-beta"),
        generation: Generation(0),
        fence_token: FenceToken(1),
        dispatch_sequence: 2,
        input_id: obligation.input_id.clone(),
        run_id: RunId("run-cross-member".to_string()),
        step_id: StepId("step-cross-member".to_string()),
    };
    for _ in 0..2 {
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::CommitRemoteTurnOutcome {
                obligation: obligation.clone(),
            },
        )
        .expect("commit is idempotent");
        assert!(
            authority
                .state()
                .committed_remote_turn_outcomes
                .contains(&obligation),
        );
    }
    for _ in 0..2 {
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ResolveRemoteTurnObligation {
                obligation: obligation.clone(),
            },
        )
        .expect("resolution is idempotent");
        assert!(
            authority
                .state()
                .resolved_remote_turn_outcomes
                .contains(&obligation),
        );
    }
    for _ in 0..2 {
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::AcknowledgeRemoteTurnOutcome {
                obligation: obligation.clone(),
            },
        )
        .expect("ACK confirmation is idempotent");
    }
    assert!(authority.state().resolved_remote_turn_outcomes.is_empty());
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RecordRemoteTurnObligation {
            obligation: obligation.clone(),
        },
    )
    .expect("delayed Record after ACK is an historical replay");
    assert!(
        authority.state().pending_remote_turn_outcomes.is_empty(),
        "dispatch high-watermark must prevent delayed Record resurrection"
    );

    for (label, stale) in [
        (
            "host binding generation",
            RemoteTurnObligation {
                host_binding_generation: 2,
                dispatch_sequence: 2,
                input_id: InputId("stale-host-binding-generation-input".to_string()),
                ..obligation.clone()
            },
        ),
        (
            "session",
            RemoteTurnObligation {
                member_session_id: session_id("stale-session"),
                dispatch_sequence: 2,
                input_id: InputId("stale-session-input".to_string()),
                ..obligation.clone()
            },
        ),
        (
            "generation",
            RemoteTurnObligation {
                generation: Generation(1),
                dispatch_sequence: 2,
                input_id: InputId("stale-generation-input".to_string()),
                ..obligation.clone()
            },
        ),
        (
            "fence",
            RemoteTurnObligation {
                fence_token: FenceToken(2),
                dispatch_sequence: 2,
                input_id: InputId("stale-fence-input".to_string()),
                ..obligation
            },
        ),
    ] {
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::RecordRemoteTurnObligation { obligation: stale },
            )
            .is_err(),
            "a stale placed-member {label} tuple must be rejected before custody opens",
        );
    }

    // The obligation target must be a placed member.
    let unplaced = RemoteTurnObligation {
        agent_identity: identity("nobody"),
        host_id: host.clone(),
        host_binding_generation: 1,
        member_session_id: session_id("member-host-session-nobody"),
        generation: Generation(0),
        fence_token: FenceToken(1),
        dispatch_sequence: 2,
        input_id: InputId("input-2".to_string()),
        run_id: RunId("run-2".to_string()),
        step_id: StepId("step-2".to_string()),
    };
    assert!(
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RecordRemoteTurnObligation {
                obligation: unplaced
            },
        )
        .is_err(),
        "an obligation for an unplaced identity must be rejected",
    );

    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RecordRemoteTurnObligation {
            obligation: cross_member_same_input.clone(),
        },
    )
    .expect("the exact custody key scopes an opaque input id to its member residency");
    assert!(
        authority
            .state()
            .pending_remote_turn_outcomes
            .contains(&cross_member_same_input),
        "equal input ids on distinct members name distinct custody rows",
    );
}

/// U-3 extension (phase 6): dispatch classification is total over ROSTER
/// members only — a non-roster target fires no admitting arm (typed machine
/// reject, never a phantom verdict).
#[test]
fn classify_flow_step_dispatch_rejects_non_roster_target() {
    let mut authority = MobMachineAuthority::new();
    bind_owner_bridge(&mut authority);
    bind_host(&mut authority, &host_id("host-durable"), 1, HostCaps::FULL);
    seed_local_member(
        &mut authority,
        "rostered",
        0,
        SpawnPolicyRuntimeMode::TurnDriven,
    );

    // A placement-less UNKNOWN identity still classifies Local (placement
    // absent) — classification is a placement fact read, and the runtime
    // resolves roster existence separately. The BOUNDARY this pins: a
    // completely absent identity has no runtime mode, so an overlay-bearing
    // classification of it cannot fire the overlay-autonomous arm.
    let transition = MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::ClassifyFlowStepDispatch {
            run_id: RunId("run-x".to_string()),
            step_id: StepId("step-x".to_string()),
            target: identity("never-spawned"),
            overlay_present: true,
        },
    )
    .expect("classification stays total (placement facts only)");
    let dispatch = transition
        .effects()
        .iter()
        .find_map(|effect| match effect {
            MobMachineEffect::FlowStepDispatchClassified { dispatch, .. } => Some(*dispatch),
            _ => None,
        })
        .expect("a dispatch verdict is emitted");
    assert_eq!(
        dispatch,
        FlowStepDispatchKind::Local,
        "an unknown identity classifies Local; the executor's roster lookup \
         is the existence gate (MemberNotFound), never the machine arm",
    );
}

/// U-3 extension (phase 6): obligation-set interplay — recording guards on
/// `target_placed`; resolution is per_phase over Running/Stopped/Completed/
/// Destroyed and stays set-idempotent after lifecycle transitions.
#[test]
fn remote_turn_obligation_resolution_survives_lifecycle_phases() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-b");
    bind_owner_bridge(&mut authority);
    bind_host(&mut authority, &host, 1, HostCaps::FULL);
    seed_remote_member(
        &mut authority,
        "remote-phase",
        0,
        &host,
        SpawnPolicyRuntimeMode::TurnDriven,
    );

    let obligation = RemoteTurnObligation {
        agent_identity: identity("remote-phase"),
        host_id: host.clone(),
        host_binding_generation: 1,
        member_session_id: session_id("member-host-session-remote-phase"),
        generation: Generation(0),
        fence_token: FenceToken(1),
        dispatch_sequence: 1,
        input_id: InputId("phase-input".to_string()),
        run_id: RunId("phase-run".to_string()),
        step_id: StepId("phase-step".to_string()),
    };
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RecordRemoteTurnObligation {
            obligation: obligation.clone(),
        },
    )
    .expect("obligation records while Running");
    // Stop with Pending custody, then drive every post-effect custody phase.
    // `per_phase` must rewrite the generated target to Stopped rather than
    // laundering cleanup into a lifecycle resurrection.
    begin_lifecycle_quiesce(&mut authority, PlacedCompletionLifecycleIntentKind::Stop);
    MobMachineMutator::apply(&mut authority, MobMachineInput::Stop)
        .expect("mob stops with an outstanding obligation");
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::CommitRemoteTurnOutcome {
            obligation: obligation.clone(),
        },
    )
    .expect("durable step terminal commits custody in Stopped");
    assert_eq!(authority.state().lifecycle_phase, MobPhase::Stopped);
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::ResolveRemoteTurnObligation {
            obligation: obligation.clone(),
        },
    )
    .expect("resolution fires in Stopped");
    assert_eq!(authority.state().lifecycle_phase, MobPhase::Stopped);
    assert!(
        !authority
            .state()
            .committed_remote_turn_outcomes
            .contains(&obligation),
    );
    // Idempotent replay in the same phase.
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::ResolveRemoteTurnObligation {
            obligation: obligation.clone(),
        },
    )
    .expect("resolution replay is a set-idempotent no-op in Stopped");
    assert_eq!(authority.state().lifecycle_phase, MobPhase::Stopped);
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::AcknowledgeRemoteTurnOutcome {
            obligation: obligation.clone(),
        },
    )
    .expect("ACK closes custody in Stopped");
    assert_eq!(authority.state().lifecycle_phase, MobPhase::Stopped);
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::DisposeRemoteTurnObligation { obligation },
    )
    .expect("release disposal replay is accepted in Stopped");
    assert_eq!(authority.state().lifecycle_phase, MobPhase::Stopped);
}

#[test]
fn remote_turn_post_destroy_cleanup_preserves_destroyed_phase() {
    let mut authority = MobMachineAuthority::new();
    begin_lifecycle_quiesce(&mut authority, PlacedCompletionLifecycleIntentKind::Destroy);
    MobMachineMutator::apply(&mut authority, MobMachineInput::Destroy)
        .expect("empty authority can destroy");
    assert_eq!(authority.state().lifecycle_phase, MobPhase::Destroyed);

    let obligation = RemoteTurnObligation::default();
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::AbortRemoteTurnObligation {
            obligation: obligation.clone(),
        },
    )
    .expect("post-destroy abort replay is accepted");
    assert_eq!(authority.state().lifecycle_phase, MobPhase::Destroyed);
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::CommitRemoteTurnOutcome {
            obligation: obligation.clone(),
        },
    )
    .expect("post-destroy commit replay is accepted");
    assert_eq!(authority.state().lifecycle_phase, MobPhase::Destroyed);
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::ResolveRemoteTurnObligation {
            obligation: obligation.clone(),
        },
    )
    .expect("post-destroy resolve replay is accepted");
    assert_eq!(authority.state().lifecycle_phase, MobPhase::Destroyed);
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::DisposeRemoteTurnObligation {
            obligation: obligation.clone(),
        },
    )
    .expect("post-destroy disposal replay is accepted");
    assert_eq!(authority.state().lifecycle_phase, MobPhase::Destroyed);
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::AcknowledgeRemoteTurnOutcome { obligation },
    )
    .expect("post-destroy ACK replay is accepted");
    assert_eq!(
        authority.state().lifecycle_phase,
        MobPhase::Destroyed,
        "per_phase cleanup must never resurrect lifecycle"
    );
}

#[test]
fn remote_turn_post_complete_cleanup_preserves_completed_phase() {
    let mut authority = MobMachineAuthority::new();
    begin_lifecycle_quiesce(
        &mut authority,
        PlacedCompletionLifecycleIntentKind::Complete,
    );
    MobMachineMutator::apply(&mut authority, MobMachineInput::Complete)
        .expect("empty authority can complete");
    let obligation = RemoteTurnObligation::default();
    for input in [
        MobMachineInput::AbortRemoteTurnObligation {
            obligation: obligation.clone(),
        },
        MobMachineInput::CommitRemoteTurnOutcome {
            obligation: obligation.clone(),
        },
        MobMachineInput::ResolveRemoteTurnObligation {
            obligation: obligation.clone(),
        },
        MobMachineInput::AcknowledgeRemoteTurnOutcome {
            obligation: obligation.clone(),
        },
        MobMachineInput::DisposeRemoteTurnObligation { obligation },
    ] {
        MobMachineMutator::apply(&mut authority, input)
            .expect("absent custody replay is accepted after completion");
        assert_eq!(
            authority.state().lifecycle_phase,
            MobPhase::Completed,
            "remote custody cleanup must preserve Completed"
        );
    }
}

#[test]
fn recovered_flow_cleanup_signals_preserve_every_lifecycle_phase() {
    fn apply_cleanup(authority: &mut MobMachineAuthority, expected: MobPhase) {
        authority
            .apply_signal(MobMachineSignal::CompleteFlow)
            .expect("CompleteFlow is lifecycle-total during recovery cleanup");
        assert_eq!(authority.state().lifecycle_phase, expected);
        authority
            .apply_signal(MobMachineSignal::FinishRun)
            .expect("FinishRun is lifecycle-total during recovery cleanup");
        assert_eq!(authority.state().lifecycle_phase, expected);
    }

    let mut running = MobMachineAuthority::new();
    apply_cleanup(&mut running, MobPhase::Running);

    let mut stopped = MobMachineAuthority::new();
    begin_lifecycle_quiesce(&mut stopped, PlacedCompletionLifecycleIntentKind::Stop);
    MobMachineMutator::apply(&mut stopped, MobMachineInput::Stop).expect("stop");
    apply_cleanup(&mut stopped, MobPhase::Stopped);

    let mut completed = MobMachineAuthority::new();
    begin_lifecycle_quiesce(
        &mut completed,
        PlacedCompletionLifecycleIntentKind::Complete,
    );
    MobMachineMutator::apply(&mut completed, MobMachineInput::Complete).expect("complete");
    apply_cleanup(&mut completed, MobPhase::Completed);

    let mut destroy_admitted = MobMachineAuthority::new();
    begin_lifecycle_quiesce(
        &mut destroy_admitted,
        PlacedCompletionLifecycleIntentKind::Destroy,
    );
    destroy_admitted
        .apply_signal(MobMachineSignal::AdmitDestroyCleanup)
        .expect("admit destroy cleanup");
    apply_cleanup(&mut destroy_admitted, MobPhase::Running);
    assert!(
        destroy_admitted.state().destroy_admitted,
        "flow cleanup cannot clear the admitted-destroy fence"
    );

    let mut storage_finalizing = MobMachineAuthority::new();
    begin_lifecycle_quiesce(
        &mut storage_finalizing,
        PlacedCompletionLifecycleIntentKind::Destroy,
    );
    storage_finalizing
        .apply_signal(MobMachineSignal::AdmitDestroyCleanup)
        .expect("admit destroy cleanup");
    MobMachineMutator::apply(&mut storage_finalizing, MobMachineInput::Destroy)
        .expect("destroy empty authority");
    storage_finalizing
        .apply_signal(MobMachineSignal::AdmitDestroyStorageFinalizing)
        .expect("admit storage finalizing");
    apply_cleanup(&mut storage_finalizing, MobPhase::Destroyed);
    assert!(storage_finalizing.state().destroy_admitted);
}

#[test]
fn recovered_custody_for_absent_target_fails_machine_invariant() {
    let authority = MobMachineAuthority::new();
    let mut state = authority.state().clone();
    state
        .pending_remote_turn_outcomes
        .insert(RemoteTurnObligation {
            agent_identity: identity("absent"),
            host_id: host_id("absent-host"),
            host_binding_generation: 9,
            member_session_id: session_id("absent-session"),
            generation: Generation(9),
            fence_token: FenceToken(11),
            dispatch_sequence: 1,
            input_id: InputId("orphan-input".to_string()),
            run_id: RunId("orphan-run".to_string()),
            step_id: StepId("orphan-step".to_string()),
        });
    assert!(
        MobMachineAuthority::recover_from_state(state).is_err(),
        "custody cannot survive without exact current placed target authority"
    );
}

#[test]
fn recovered_remote_custody_must_match_current_host_binding_generation() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-b");
    let member = identity("remote-alpha");
    bind_owner_bridge(&mut authority);
    bind_host(&mut authority, &host, 1, HostCaps::FULL);
    seed_remote_member(
        &mut authority,
        "remote-alpha",
        0,
        &host,
        SpawnPolicyRuntimeMode::TurnDriven,
    );

    let old_obligation = RemoteTurnObligation {
        agent_identity: member.clone(),
        host_id: host.clone(),
        host_binding_generation: 1,
        member_session_id: session_id("member-host-session-remote-alpha"),
        generation: Generation(0),
        fence_token: FenceToken(1),
        dispatch_sequence: 1,
        input_id: InputId("input-1".to_string()),
        run_id: RunId("run-1".to_string()),
        step_id: StepId("step-1".to_string()),
    };
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RecordRemoteTurnObligation {
            obligation: old_obligation.clone(),
        },
    )
    .expect("record generation-1 custody");

    let mut promoted = authority.state().clone();
    promoted
        .current_placed_spawn_host_binding_generations
        .insert(member, 2);
    promoted.host_binding_generations.insert(host.clone(), 2);
    promoted.host_binding_generation_highwater.insert(host, 2);

    let mut exact = promoted.clone();
    assert!(exact.pending_remote_turn_outcomes.remove(&old_obligation));
    exact
        .pending_remote_turn_outcomes
        .insert(RemoteTurnObligation {
            host_binding_generation: 2,
            ..old_obligation
        });
    MobMachineAuthority::recover_from_state(exact)
        .expect("custody matching the current placed carrier generation must recover");

    assert!(
        MobMachineAuthority::recover_from_state(promoted).is_err(),
        "generation-1 custody cannot survive after the placed carrier advances to generation 2",
    );
}

// ==========================================================================
// U-2 (phase 6) — host-side turn-outcome journal: Fresh/Replay dedup,
// exact residency scoping, release-time pruning (MobHostBindingAuthority)
// ==========================================================================

mod turn_outcome_journal {
    use meerkat_mob::machines::mob_host_binding_authority::{
        AgentIdentity as HostAgentIdentity, FenceToken as HostFenceToken, FlowTurnOutcomeKind,
        Generation as HostGeneration, InputId as HostInputId, MemberKey,
        MobHostBindingAuthorityAuthority, MobHostBindingAuthorityEffect,
        MobHostBindingAuthorityInput, MobHostBindingAuthorityMutator, MobId as HostMobId,
        PeerId as HostPeerId, PeerSigningKey as HostPeerSigningKey, SessionId as HostSessionId,
        TurnKey,
    };

    fn bound_authority(mob: &str) -> MobHostBindingAuthorityAuthority {
        let mut authority = MobHostBindingAuthorityAuthority::new();
        MobHostBindingAuthorityMutator::apply(
            &mut authority,
            MobHostBindingAuthorityInput::ResolveHostBind {
                mob_id: HostMobId(mob.to_string()),
                supervisor_peer_id: HostPeerId("supervisor-a".to_string()),
                supervisor_signing_key: HostPeerSigningKey([1; 32]),
                epoch: 1,
                binding_generation: 1,
                sender_matches_supervisor: true,
                address_matches: true,
                token_valid: true,
            },
        )
        .expect("host binds for the journal rows");
        authority
    }

    fn turn_key(mob: &str, identity: &str, generation: u64, input: &str) -> TurnKey {
        TurnKey {
            mob_id: HostMobId(mob.to_string()),
            agent_identity: HostAgentIdentity(identity.to_string()),
            generation: HostGeneration(generation),
            fence_token: HostFenceToken(generation),
            input_id: HostInputId(input.to_string()),
        }
    }

    fn materialize(
        authority: &mut MobHostBindingAuthorityAuthority,
        mob: &str,
        identity: &str,
        generation: u64,
    ) {
        MobHostBindingAuthorityMutator::apply(
            authority,
            MobHostBindingAuthorityInput::RecordMaterializedMember {
                member_key: MemberKey {
                    mob_id: HostMobId(mob.to_string()),
                    agent_identity: HostAgentIdentity(identity.to_string()),
                },
                generation: HostGeneration(generation),
                fence_token: HostFenceToken(generation),
                session_id: HostSessionId(format!("session-{identity}-{generation}")),
                spec_digest: format!("digest-{identity}-{generation}"),
            },
        )
        .expect("materialized row records");
    }

    fn reserve(authority: &mut MobHostBindingAuthorityAuthority, turn_key: &TurnKey) {
        MobHostBindingAuthorityMutator::apply(
            authority,
            MobHostBindingAuthorityInput::ReserveTurnOutcomePending {
                turn_key: turn_key.clone(),
                window_start: 1,
            },
        )
        .expect("Pending reservation records");
    }

    #[test]
    fn journal_dedup_replay_echoes_recorded_row() {
        let mut authority = bound_authority("mob-j1");
        materialize(&mut authority, "mob-j1", "worker-1", 1);
        let key = turn_key("mob-j1", "worker-1", 1, "input-1");
        reserve(&mut authority, &key);

        let fresh = MobHostBindingAuthorityMutator::apply(
            &mut authority,
            MobHostBindingAuthorityInput::RecordTurnOutcome {
                turn_key: key.clone(),
                terminal_seq: 41,
                outcome: FlowTurnOutcomeKind::Completed,
            },
        )
        .expect("fresh journal row records");
        assert!(matches!(
            fresh.effects().first(),
            Some(MobHostBindingAuthorityEffect::TurnOutcomeRecorded {
                terminal_seq: 41,
                ..
            })
        ));

        // Byte-different replay at the SAME key: the RECORDED row wins and
        // is echoed verbatim — redelivery converges, never overwrites.
        let replay = MobHostBindingAuthorityMutator::apply(
            &mut authority,
            MobHostBindingAuthorityInput::RecordTurnOutcome {
                turn_key: key.clone(),
                terminal_seq: 999,
                outcome: FlowTurnOutcomeKind::Failed,
            },
        )
        .expect("replay fires the dedup arm");
        match replay.effects().first() {
            Some(MobHostBindingAuthorityEffect::TurnOutcomeReplayed {
                terminal_seq,
                outcome,
                ..
            }) => {
                assert_eq!(*terminal_seq, 41, "replay echoes the recorded seq");
                assert_eq!(
                    *outcome,
                    FlowTurnOutcomeKind::Completed,
                    "replay echoes the recorded outcome kind"
                );
            }
            other => panic!("expected TurnOutcomeReplayed, got {other:?}"),
        }
        assert_eq!(
            authority.state().turn_outcome_terminal_seqs.get(&key),
            Some(&41),
            "the recorded row is untouched by the replay"
        );
    }

    #[test]
    fn superseding_materialization_prunes_previous_generation() {
        let mut authority = bound_authority("mob-j2");
        let gen1 = turn_key("mob-j2", "worker-1", 1, "input-1");
        let gen2 = turn_key("mob-j2", "worker-1", 2, "input-1");

        materialize(&mut authority, "mob-j2", "worker-1", 1);
        reserve(&mut authority, &gen1);
        MobHostBindingAuthorityMutator::apply(
            &mut authority,
            MobHostBindingAuthorityInput::RecordTurnOutcome {
                turn_key: gen1.clone(),
                terminal_seq: 10,
                outcome: FlowTurnOutcomeKind::Completed,
            },
        )
        .expect("generation-one row records");

        materialize(&mut authority, "mob-j2", "worker-1", 2);
        assert!(
            !authority
                .state()
                .turn_outcome_terminal_seqs
                .contains_key(&gen1),
            "superseding materialization retires the previous residency's row"
        );

        let stale = MobHostBindingAuthorityMutator::apply(
            &mut authority,
            MobHostBindingAuthorityInput::RecordTurnOutcome {
                turn_key: gen1,
                terminal_seq: 11,
                outcome: FlowTurnOutcomeKind::Failed,
            },
        )
        .expect("late watcher is classified explicitly");
        assert!(matches!(
            stale.effects().first(),
            Some(MobHostBindingAuthorityEffect::TurnOutcomeStaleDropped { .. })
        ));

        reserve(&mut authority, &gen2);
        MobHostBindingAuthorityMutator::apply(
            &mut authority,
            MobHostBindingAuthorityInput::RecordTurnOutcome {
                turn_key: gen2.clone(),
                terminal_seq: 3,
                outcome: FlowTurnOutcomeKind::Completed,
            },
        )
        .expect("current generation row records");
        assert_eq!(authority.state().turn_outcome_terminal_seqs.len(), 1);
        assert_eq!(
            authority.state().turn_outcome_terminal_seqs.get(&gen2),
            Some(&3)
        );
    }

    #[test]
    fn release_prunes_all_released_member_rows_but_keeps_other_members() {
        let mut authority = bound_authority("mob-j3");
        let member = MemberKey {
            mob_id: HostMobId("mob-j3".to_string()),
            agent_identity: HostAgentIdentity("worker-1".to_string()),
        };
        materialize(&mut authority, "mob-j3", "worker-1", 2);
        materialize(&mut authority, "mob-j3", "worker-2", 2);

        for (identity, input) in [
            ("worker-1", "released-member"),
            ("worker-2", "other-member"),
        ] {
            let key = turn_key("mob-j3", identity, 2, input);
            reserve(&mut authority, &key);
            MobHostBindingAuthorityMutator::apply(
                &mut authority,
                MobHostBindingAuthorityInput::RecordTurnOutcome {
                    turn_key: key,
                    terminal_seq: 7,
                    outcome: FlowTurnOutcomeKind::Completed,
                },
            )
            .expect("journal row records");
        }
        assert_eq!(authority.state().turn_outcome_terminal_seqs.len(), 2);

        // Release generation 2 of worker-1: no row for that identity may
        // remain once its only materialized owner is gone.
        MobHostBindingAuthorityMutator::apply(
            &mut authority,
            MobHostBindingAuthorityInput::RecordMemberRelease {
                member_key: member,
                generation: HostGeneration(2),
                fence_token: HostFenceToken(2),
                disposal:
                    meerkat_mob::machines::mob_host_binding_authority::MemberSessionDisposal::Archived,
            },
        )
        .expect("release records");

        let remaining: Vec<TurnKey> = authority
            .state()
            .turn_outcome_terminal_seqs
            .keys()
            .cloned()
            .collect();
        assert_eq!(
            remaining.len(),
            1,
            "every worker-1 row is pruned: {remaining:?}"
        );
        assert!(
            !remaining
                .iter()
                .any(|key| key.agent_identity.0 == "worker-1"),
            "the released member's rows are gone"
        );
        assert!(
            remaining
                .iter()
                .any(|key| key.agent_identity.0 == "worker-2"),
            "other members' rows survive the release"
        );
    }
}

#[test]
fn route_install_obligations_validate_kind_against_wiring_graph() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-b");
    bind_owner_bridge(&mut authority);
    bind_host(&mut authority, &host, 1, HostCaps::FULL);
    // A wiring edge joins seated members (`edge_endpoints_seated_or_held`):
    // seat both ends as local members, so neither is placed on the host and
    // the route-install guards read the same placement facts as before.
    seed_local_member(
        &mut authority,
        "alpha",
        0,
        SpawnPolicyRuntimeMode::TurnDriven,
    );
    seed_local_member(
        &mut authority,
        "beta",
        0,
        SpawnPolicyRuntimeMode::TurnDriven,
    );

    let edge = WiringEdge::new(identity("alpha"), identity("beta"));
    let install = RouteInstallObligation {
        edge: edge.clone(),
        host: host.clone(),
        kind: RouteObligationKind::Install,
    };

    // Install obligations require the edge to be wired.
    assert!(
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RecordRouteInstall {
                obligation: install.clone(),
            },
        )
        .is_err(),
        "an install obligation for an unwired edge must be rejected",
    );
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::WireMembers { edge: edge.clone() },
    )
    .expect("wire accepted");
    let recorded = MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RecordRouteInstall {
            obligation: install.clone(),
        },
    )
    .expect("install obligation accepted once the edge is wired");
    assert!(recorded.effects().iter().any(|effect| matches!(
        effect,
        MobMachineEffect::RouteInstallRequested { obligation } if obligation == &install
    )));
    assert!(authority.state().pending_route_installs.contains(&install));

    // Resolve and rollback are idempotent removals.
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::ResolveRouteInstall {
            obligation: install.clone(),
        },
    )
    .expect("resolve accepted");
    assert!(!authority.state().pending_route_installs.contains(&install));
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RollbackRouteInstall {
            obligation: install,
        },
    )
    .expect("rollback of an absent obligation is an idempotent no-op");

    // Remove is never admitted into the pending ledger, whether the edge is
    // still wired or already absent. It rides the separate synchronous
    // AuthorizeRouteRemovalBeforeUnwire input.
    let removal = RouteInstallObligation {
        edge: edge.clone(),
        host: host.clone(),
        kind: RouteObligationKind::Remove,
    };
    assert!(
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RecordRouteInstall {
                obligation: removal.clone(),
            },
        )
        .is_err(),
        "a removal obligation for a still-wired edge must be rejected",
    );
    assert!(
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ResolveRouteInstall {
                obligation: removal.clone(),
            },
        )
        .is_err(),
        "ResolveRouteInstall must reject compatibility-only Remove values",
    );
    assert!(
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RollbackRouteInstall {
                obligation: removal.clone(),
            },
        )
        .is_err(),
        "RollbackRouteInstall must reject compatibility-only Remove values",
    );
    MobMachineMutator::apply(&mut authority, MobMachineInput::UnwireMembers { edge })
        .expect("unwire accepted");
    assert!(
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RecordRouteInstall {
                obligation: removal.clone(),
            },
        )
        .is_err(),
        "a removal must remain inadmissible after the edge is unwired",
    );
    assert!(!authority.state().pending_route_installs.contains(&removal));
    assert!(
        authority
            .state()
            .pending_route_installs
            .iter()
            .all(|obligation| obligation.kind == RouteObligationKind::Install)
    );
}

#[test]
fn route_removal_before_unwire_is_ephemeral_authority_not_pending_ledger() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-b");
    bind_owner_bridge(&mut authority);
    bind_host(&mut authority, &host, 1, HostCaps::FULL);
    seed_remote_member(
        &mut authority,
        "alpha",
        0,
        &host,
        SpawnPolicyRuntimeMode::TurnDriven,
    );
    seed_local_member(
        &mut authority,
        "beta",
        0,
        SpawnPolicyRuntimeMode::TurnDriven,
    );
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RegisterMemberPeer {
            agent_identity: identity("beta"),
            agent_runtime_id: runtime_id("beta", 0),
            generation: Generation(0),
            fence_token: FenceToken(1),
            peer_endpoint: member_endpoint("beta", 5),
        },
    )
    .expect("local endpoint published");
    let edge = WiringEdge::new(identity("alpha"), identity("beta"));
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::WireMembers { edge: edge.clone() },
    )
    .expect("wire accepted");
    let removal = RouteInstallObligation {
        edge: edge.clone(),
        host,
        kind: RouteObligationKind::Remove,
    };
    let authorized = MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::AuthorizeRouteRemovalBeforeUnwire {
            obligation: removal.clone(),
        },
    )
    .expect("exact synchronous removal authorized while edge is wired");
    assert!(authorized.effects().iter().any(|effect| matches!(
        effect,
        MobMachineEffect::RouteInstallRequested { obligation } if obligation == &removal
    )));
    assert!(authority.state().wiring_edges.contains(&edge));
    assert!(authority.state().pending_route_installs.is_empty());
}

/// A placed member and a Live local member with an inproc endpoint (key byte
/// 6), each at generation 0 (fence 1).
fn placed_and_local_members(placed: &str, local: &str) -> MobMachineAuthority {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-b");
    bind_owner_bridge(&mut authority);
    bind_host(&mut authority, &host, 1, HostCaps::FULL);
    seed_remote_member(
        &mut authority,
        placed,
        0,
        &host,
        SpawnPolicyRuntimeMode::TurnDriven,
    );
    seed_local_member(&mut authority, local, 0, SpawnPolicyRuntimeMode::TurnDriven);
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RegisterMemberPeer {
            agent_identity: identity(local),
            agent_runtime_id: runtime_id(local, 0),
            generation: Generation(0),
            fence_token: FenceToken(1),
            peer_endpoint: MemberPeerEndpoint::new(
                PeerName(local.to_string()),
                PeerId(format!("peer-{local}")),
                PeerAddress(format!("inproc://{local}")),
                PeerSigningKey([6; 32]),
            ),
        },
    )
    .expect("the local member's inproc endpoint is registered");
    authority
}

/// The state replay leaves after a cold restart: the local member Dormant,
/// with nothing registered in this process (no epoch, no binding ladder).
fn as_replayed_dormant(state: &MobMachineState, local: &str) -> MobMachineAuthority {
    let mut state = state.clone();
    let local_runtime = runtime_id(local, 0);
    state
        .member_materialization
        .insert(identity(local), MemberMaterializationPhase::Dormant);
    state.member_materialization_epoch.remove(&identity(local));
    state
        .member_startup_binding_requested
        .remove(&local_runtime);
    state.member_startup_runtime_ready.remove(&local_runtime);
    state.member_startup_ready.remove(&local_runtime);
    MobMachineAuthority::recover_from_state(state).expect("a replay-shaped Dormant member recovers")
}

/// A local member wired to a placed member is network-reachable for the boot
/// verdict: the placed peer, in another process, cannot use an inproc wake
/// route, so the boot plan wakes the member although its own endpoint is
/// inproc. Without that edge the same member stays Dormant (lazy by default).
/// `WiringEdge::new` orders its ends, so both orders are checked: the local
/// member as the edge's second end and as its first.
#[test]
fn a_local_member_wired_to_a_placed_member_wakes_at_boot() {
    assert_wired_member_wakes_at_boot("alpha", "beta");
    assert_wired_member_wakes_at_boot("zulu", "beta");
}

fn assert_wired_member_wakes_at_boot(placed: &str, local: &str) {
    let mut authority = placed_and_local_members(placed, local);
    let plan = MobMachineInput::PlanBootMaterialization {
        agent_identity: identity(local),
        obligation: MemberRecoveryObligationKind::None,
        host_required: false,
        orchestrator_notified: false,
    };
    let planned_verdict = |authority: &mut MobMachineAuthority| {
        MobMachineMutator::apply(authority, plan.clone())
            .expect("the boot plan answers for the Dormant member")
            .effects()
            .iter()
            .find_map(|effect| match effect {
                MobMachineEffect::BootMaterializationPlanned { verdict, .. } => Some(*verdict),
                _ => None,
            })
            .expect("the boot plan emits its verdict")
    };

    let mut unwired = as_replayed_dormant(authority.state(), local);
    assert_eq!(
        planned_verdict(&mut unwired),
        BootMaterializationKind::StayDormant,
        "an inproc member with no edge to a placed member stays lazy"
    );

    let edge = WiringEdge::new(identity(placed), identity(local));
    MobMachineMutator::apply(&mut authority, MobMachineInput::WireMembers { edge })
        .expect("wire accepted");
    let mut wired = as_replayed_dormant(authority.state(), local);
    assert_eq!(
        planned_verdict(&mut wired),
        BootMaterializationKind::Wake,
        "a member wired to a placed member wakes so the placed peer can reach it ({placed} - {local})"
    );
}

fn release_verdict(authority: &mut MobMachineAuthority, name: &str) -> MemberReleaseVerdict {
    MobMachineMutator::apply(
        authority,
        MobMachineInput::ClassifyMemberRelease {
            agent_identity: identity(name),
            scope_agent_runtime_id: None,
            scope_fence_token: None,
            scope_session_id: None,
            has_dependents_for_edit: false,
        },
    )
    .expect("the release verdict answers in every phase")
    .effects()
    .iter()
    .find_map(|effect| match effect {
        MobMachineEffect::MemberReleaseClassified { verdict, .. } => Some(*verdict),
        _ => None,
    })
    .expect("the release verdict is emitted")
}

/// The routed release of a generation-0 member's registration under `epoch`.
fn release_registration(
    authority: &mut MobMachineAuthority,
    name: &str,
    epoch: &RuntimeEpochId,
) -> MemberMaterializationReleaseOutcome {
    authority
        .apply_signal(MobMachineSignal::ReleaseMemberMaterialization {
            agent_runtime_id: Some(runtime_id(name, 0)),
            fence_token: Some(FenceToken(1)),
            runtime_epoch_id: Some(epoch.clone()),
            cause: MemberMaterializationLossCause::RegistrationReleased,
        })
        .expect("a registration release is answered")
        .effects()
        .iter()
        .find_map(|effect| match effect {
            MobMachineEffect::MemberMaterializationReleased { outcome, .. } => Some(*outcome),
            _ => None,
        })
        .expect("the release outcome is emitted")
}

/// On release: a Live local member that a wiring edge joins to a placed
/// member is pinned Live, so its placed peer can always reach it. Its release
/// verdict is PinnedByPlacedPeer, never Release, and the release of its
/// registration is a Stale no-op. Unwiring the last such edge makes it
/// releasable again as normal. Both edge orders (`WiringEdge::new` orders its
/// ends).
#[test]
fn a_local_member_wired_to_a_placed_member_is_pinned_live() {
    assert_wired_member_pinned_live("alpha", "beta");
    assert_wired_member_pinned_live("zulu", "beta");
}

fn assert_wired_member_pinned_live(placed: &str, local: &str) {
    let mut authority = placed_and_local_members(placed, local);
    let epoch = RuntimeEpochId(format!("epoch-{local}"));
    authority
        .apply_signal(MobMachineSignal::ObserveRuntimeReady {
            agent_runtime_id: runtime_id(local, 0),
            fence_token: FenceToken(1),
            runtime_epoch_id: Some(epoch.clone()),
        })
        .expect("the routed binding records the registration's epoch");
    assert_eq!(
        release_verdict(&mut authority, local),
        MemberReleaseVerdict::Release,
        "unwired, the Live member is releasable"
    );

    let edge = WiringEdge::new(identity(placed), identity(local));
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::WireMembers { edge: edge.clone() },
    )
    .expect("wire accepted");
    assert_eq!(
        release_verdict(&mut authority, local),
        MemberReleaseVerdict::PinnedByPlacedPeer,
        "a member wired to a placed member is pinned Live ({placed} - {local})"
    );
    assert_eq!(
        release_registration(&mut authority, local, &epoch),
        MemberMaterializationReleaseOutcome::Stale,
        "the pinned member's registration release changes nothing ({placed} - {local})"
    );
    assert_eq!(
        authority
            .state()
            .member_materialization
            .get(&identity(local)),
        Some(&MemberMaterializationPhase::Live)
    );

    MobMachineMutator::apply(&mut authority, MobMachineInput::UnwireMembers { edge })
        .expect("unwire accepted");
    assert_eq!(
        release_verdict(&mut authority, local),
        MemberReleaseVerdict::Release,
        "with its last placed edge unwired the member is releasable again"
    );
    assert_eq!(
        release_registration(&mut authority, local, &epoch),
        MemberMaterializationReleaseOutcome::Released
    );
    assert_eq!(
        authority
            .state()
            .member_materialization
            .get(&identity(local)),
        Some(&MemberMaterializationPhase::Dormant)
    );
}

/// A placed member's retirement cleans its wiring up and restores it when the
/// disposal rolls back. A local neighbour released while the edge was gone is
/// Dormant when the edge returns: the restore records it owed
/// (PlacedPeerWired) for the owner's retry timer and tells the owner so
/// (OwedMemberWakesRecorded). Both edge orders.
#[test]
fn a_restored_edge_of_a_placed_member_owes_its_dormant_neighbour_a_wake() {
    assert_restored_edge_owes_dormant_neighbour("alpha", "beta");
    assert_restored_edge_owes_dormant_neighbour("zulu", "beta");
}

fn assert_restored_edge_owes_dormant_neighbour(placed: &str, local: &str) {
    let mut authority = placed_and_local_members(placed, local);
    let epoch = RuntimeEpochId(format!("epoch-{local}"));
    authority
        .apply_signal(MobMachineSignal::ObserveRuntimeReady {
            agent_runtime_id: runtime_id(local, 0),
            fence_token: FenceToken(1),
            runtime_epoch_id: Some(epoch.clone()),
        })
        .expect("the routed binding records the registration's epoch");
    let edge = WiringEdge::new(identity(placed), identity(local));
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::WireMembers { edge: edge.clone() },
    )
    .expect("wire accepted");
    let placed_session = authority
        .state()
        .member_session_bindings
        .get(&identity(placed))
        .cloned()
        .expect("the placed member's session is bound");
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::Retire {
            mob_id: MobId("test-mob".to_string()),
            agent_runtime_id: runtime_id(placed, 0),
            agent_identity: identity(placed),
            generation: Generation(0),
            releasing: Some(placed_session.clone()),
            session_id: Some(placed_session),
        },
    )
    .expect("the placed member's retirement starts");
    // The retiring placed member's trust cleanups require the outcome of
    // its host's quiesce.
    quiesce_retiring_placed_member(&mut authority, placed, 0, PlacedRetirementQuiesce::Settled);
    let cleanup = MobMachineInput::CleanupRetiringMemberWiring {
        edge: edge.clone(),
        a_identity: edge.a.clone(),
        b_identity: edge.b.clone(),
        agent_identity: identity(placed),
        agent_runtime_id: runtime_id(placed, 0),
        fence_token: FenceToken(1),
        generation: Generation(0),
    };
    MobMachineMutator::apply(&mut authority, cleanup).expect("the retirement unwires the edge");
    assert_eq!(
        release_registration(&mut authority, local, &epoch),
        MemberMaterializationReleaseOutcome::Released,
        "with the edge gone the neighbour is releasable"
    );

    let restored = MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RestoreRetiringMemberWiring {
            edge: edge.clone(),
            a_identity: edge.a.clone(),
            b_identity: edge.b.clone(),
            agent_identity: identity(placed),
            agent_runtime_id: runtime_id(placed, 0),
            fence_token: FenceToken(1),
            generation: Generation(0),
        },
    )
    .expect("the rolled-back disposal restores the edge");
    let shape = format!("{placed} - {local}");
    assert!(
        restored
            .effects()
            .iter()
            .any(|effect| matches!(effect, MobMachineEffect::OwedMemberWakesRecorded)),
        "the owner is told to arm its retry timer ({shape})"
    );
    assert_eq!(
        authority
            .state()
            .member_boot_obligation_owed
            .get(&identity(local)),
        Some(&MemberBootObligationCause::PlacedPeerWired),
        "the Dormant neighbour of a placed member is owed a wake ({shape})"
    );
    assert_eq!(
        authority
            .state()
            .member_materialization
            .get(&identity(local)),
        Some(&MemberMaterializationPhase::Dormant)
    );
    assert!(authority.state().wiring_edges.contains(&edge));
}

fn wire_input(edge: &WiringEdge, trust: bool) -> MobMachineInput {
    if trust {
        MobMachineInput::WireMembersWithTrust {
            edge: edge.clone(),
            a_identity: edge.a.clone(),
            b_identity: edge.b.clone(),
        }
    } else {
        MobMachineInput::WireMembers { edge: edge.clone() }
    }
}

/// At wiring: wiring a Dormant local member to a placed member wakes it
/// through the machine, never a shell decision. The wiring opens one wake
/// attempt and emits its materialization (cause PlacedPeerWired), owed until
/// Live (cause PlacedPeerWired) like a boot wake. Both wiring inputs, both
/// edge orders. Wired to a local member instead, the Dormant member stays
/// Dormant.
#[test]
fn wiring_a_dormant_member_to_a_placed_member_wakes_it() {
    for trust in [false, true] {
        assert_wiring_wakes_dormant_member("alpha", "beta", trust);
        assert_wiring_wakes_dormant_member("zulu", "beta", trust);
    }

    let mut seeded = placed_and_local_members("alpha", "beta");
    seed_local_member(&mut seeded, "gamma", 0, SpawnPolicyRuntimeMode::TurnDriven);
    let mut authority = as_replayed_dormant(seeded.state(), "beta");
    let wired = MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::WireMembers {
            edge: WiringEdge::new(identity("beta"), identity("gamma")),
        },
    )
    .expect("wire accepted");
    assert!(
        !wired
            .effects()
            .iter()
            .any(|effect| matches!(effect, MobMachineEffect::MaterializeMember { .. })),
        "an edge between local members wakes nobody"
    );
    assert_eq!(
        authority
            .state()
            .member_materialization
            .get(&identity("beta")),
        Some(&MemberMaterializationPhase::Dormant)
    );
}

fn assert_wiring_wakes_dormant_member(placed: &str, local: &str, trust: bool) {
    let seeded = placed_and_local_members(placed, local);
    let mut authority = as_replayed_dormant(seeded.state(), local);
    let edge = WiringEdge::new(identity(placed), identity(local));
    let wired =
        MobMachineMutator::apply(&mut authority, wire_input(&edge, trust)).expect("wire accepted");
    let shape = format!("{placed} - {local}, trust {trust}");
    let attempt = *authority
        .state()
        .member_wake_attempts
        .get(&identity(local))
        .unwrap_or_else(|| panic!("the wiring opens the member's wake ({shape})"));
    assert!(
        wired.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::MaterializeMember {
                agent_identity,
                cause: MemberWakeCause::PlacedPeerWired,
                attempt: materialized,
            } if agent_identity == &identity(local) && *materialized == attempt
        )),
        "the wiring emits the member's materialization ({shape})"
    );
    assert_eq!(
        authority
            .state()
            .member_materialization
            .get(&identity(local)),
        Some(&MemberMaterializationPhase::Waking)
    );
    assert_eq!(
        authority
            .state()
            .member_boot_obligation_owed
            .get(&identity(local)),
        Some(&MemberBootObligationCause::PlacedPeerWired),
        "the wake is owed until Live, so a retryable failure is retried ({shape})"
    );
    assert!(authority.state().wiring_edges.contains(&edge));
}

/// How a local member's wake ends when it returns the member to Dormant.
#[derive(Clone, Copy, Debug)]
enum WakeEndsDormant {
    /// A retryable failure other than a refused build preparation.
    Retryable,
    /// A build preparation the host asked to retry, with no host preparation
    /// owed yet.
    RetryableBuildPreparation,
    /// A shell path that ends the wake without a resolution.
    Abandoned,
}

/// What the machine holds for the local member once its wake has ended.
#[derive(Debug, PartialEq, Eq)]
struct LocalMemberAfterItsWake {
    edge_wired: bool,
    phase: Option<MemberMaterializationPhase>,
    owed: Option<MemberBootObligationCause>,
}

fn end_wake_dormant(authority: &mut MobMachineAuthority, local: &str, end: WakeEndsDormant) {
    let attempt = *authority
        .state()
        .member_wake_attempts
        .get(&identity(local))
        .expect("the member's wake is open");
    let signal = match end {
        WakeEndsDormant::Retryable => MobMachineSignal::ResolveMemberRevivalRetryable {
            agent_identity: identity(local),
            attempt,
            kind: MemberWakeRetryableKind::ResumeGateUnavailable,
        },
        WakeEndsDormant::RetryableBuildPreparation => {
            MobMachineSignal::ResolveMemberRevivalRetryable {
                agent_identity: identity(local),
                attempt,
                kind: MemberWakeRetryableKind::BuildPreparationRefused,
            }
        }
        WakeEndsDormant::Abandoned => MobMachineSignal::AbandonMemberWake {
            agent_identity: identity(local),
            attempt,
            kind: MemberWakeAbandonKind::NotCurrent,
            reason: "the wake is no longer current".to_string(),
        },
    };
    let ended = authority
        .apply_signal(signal)
        .expect("the wake's end is answered");
    assert!(
        ended.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::MemberWakeFeedbackResolved {
                verdict: MemberWakeFeedbackVerdict::Applied,
                ..
            }
        )),
        "the end closes the member's open wake ({end:?})"
    );
    // The owner arms its owed-wake retry on this effect. One path has no
    // scheduling call of its own and depends on it: an abandoned wake the
    // owner closes after a refused feedback.
    assert!(
        ended
            .effects()
            .iter()
            .any(|effect| matches!(effect, MobMachineEffect::OwedMemberWakesRecorded)),
        "the end tells the owner that a wake may be owed ({end:?})"
    );
}

fn local_member_after_its_wake(
    authority: &MobMachineAuthority,
    local: &str,
    edge: &WiringEdge,
) -> LocalMemberAfterItsWake {
    LocalMemberAfterItsWake {
        edge_wired: authority.state().wiring_edges.contains(edge),
        phase: authority
            .state()
            .member_materialization
            .get(&identity(local))
            .copied(),
        owed: authority
            .state()
            .member_boot_obligation_owed
            .get(&identity(local))
            .copied(),
    }
}

/// The edge to the placed member is recorded while the local member is
/// Dormant: the wiring wakes it, owed until Live. The wake then ends `end`.
fn wired_while_dormant_then_its_wake_ends(
    placed: &str,
    local: &str,
    trust: bool,
    end: WakeEndsDormant,
) -> LocalMemberAfterItsWake {
    let seeded = placed_and_local_members(placed, local);
    let mut authority = as_replayed_dormant(seeded.state(), local);
    let edge = WiringEdge::new(identity(placed), identity(local));
    MobMachineMutator::apply(&mut authority, wire_input(&edge, trust)).expect("wire accepted");
    end_wake_dormant(&mut authority, local, end);
    local_member_after_its_wake(&authority, local, &edge)
}

/// The local member is Waking for a cause that owes nothing (an operator's
/// wake) when the edge to the placed member is recorded. The wake then ends
/// `end`.
fn wired_while_waking_then_its_wake_ends(
    placed: &str,
    local: &str,
    trust: bool,
    end: WakeEndsDormant,
) -> LocalMemberAfterItsWake {
    let seeded = placed_and_local_members(placed, local);
    let mut authority = as_replayed_dormant(seeded.state(), local);
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::WakeMember {
            agent_identity: identity(local),
            cause: MemberWakeCause::Operator,
            observed_missing: false,
            input_class: PeerInputClass::Content,
            sender_waking: false,
        },
    )
    .expect("the operator's wake is admitted");
    assert_eq!(
        authority
            .state()
            .member_materialization
            .get(&identity(local)),
        Some(&MemberMaterializationPhase::Waking)
    );
    assert_eq!(
        authority
            .state()
            .member_boot_obligation_owed
            .get(&identity(local)),
        None,
        "an operator's wake carries no obligation of its own"
    );
    let edge = WiringEdge::new(identity(placed), identity(local));
    let wired =
        MobMachineMutator::apply(&mut authority, wire_input(&edge, trust)).expect("wire accepted");
    assert!(
        !wired
            .effects()
            .iter()
            .any(|effect| matches!(effect, MobMachineEffect::MaterializeMember { .. })),
        "a Waking member's wiring opens no second wake"
    );
    end_wake_dormant(&mut authority, local, end);
    local_member_after_its_wake(&authority, local, &edge)
}

/// A local member wired to a placed member must not rest Dormant with
/// nothing owed: the placed peer, in another process, cannot wake it through
/// an inproc route. Recorded while the member is Dormant, the edge wakes it
/// owed until Live, so a wake that ends back in Dormant leaves the member
/// owed and the owner wakes it again. Recorded while the member is Waking
/// for a cause that owes nothing, the edge must leave the same: when that
/// wake ends back in Dormant, the member is owed a wake as its Dormant
/// neighbour case records. Both wiring inputs, both edge orders.
fn assert_dormant_again_beside_a_placed_peer_is_owed(end: WakeEndsDormant) {
    let owed_dormant = LocalMemberAfterItsWake {
        edge_wired: true,
        phase: Some(MemberMaterializationPhase::Dormant),
        owed: Some(MemberBootObligationCause::PlacedPeerWired),
    };
    let mut reads = Vec::new();
    for trust in [false, true] {
        for (placed, local) in [("alpha", "beta"), ("zulu", "beta")] {
            let shape = format!("{placed} - {local}, trust {trust}");
            let dormant = wired_while_dormant_then_its_wake_ends(placed, local, trust, end);
            let waking = wired_while_waking_then_its_wake_ends(placed, local, trust, end);
            eprintln!(
                "{end:?} ({shape}): wired while Dormant: {dormant:?}; wired while Waking: {waking:?}"
            );
            reads.push((shape, dormant, waking));
        }
    }
    for (shape, dormant, waking) in reads {
        assert_eq!(
            dormant, owed_dormant,
            "wired while Dormant, the member is owed a wake after {end:?} ({shape})"
        );
        assert_eq!(
            waking, owed_dormant,
            "wired while Waking, the member is owed a wake after {end:?} ({shape})"
        );
    }
}

#[test]
fn a_member_wired_to_a_placed_member_while_waking_is_owed_after_a_retryable_wake() {
    assert_dormant_again_beside_a_placed_peer_is_owed(WakeEndsDormant::Retryable);
}

#[test]
fn a_member_wired_to_a_placed_member_while_waking_is_owed_after_a_refused_build_preparation() {
    assert_dormant_again_beside_a_placed_peer_is_owed(WakeEndsDormant::RetryableBuildPreparation);
}

#[test]
fn a_member_wired_to_a_placed_member_while_waking_is_owed_after_an_abandoned_wake() {
    assert_dormant_again_beside_a_placed_peer_is_owed(WakeEndsDormant::Abandoned);
}

/// Open an operator's wake of the Dormant local member: its attempt.
fn open_operators_wake(authority: &mut MobMachineAuthority, local: &str) -> u64 {
    MobMachineMutator::apply(
        authority,
        MobMachineInput::WakeMember {
            agent_identity: identity(local),
            cause: MemberWakeCause::Operator,
            observed_missing: false,
            input_class: PeerInputClass::Content,
            sender_waking: false,
        },
    )
    .expect("the operator's wake is admitted");
    *authority
        .state()
        .member_wake_attempts
        .get(&identity(local))
        .expect("the member's wake is open")
}

/// End an operator's wake of the Dormant local member retryable, for `kind`.
fn wake_ends_retryable(
    authority: &mut MobMachineAuthority,
    local: &str,
    kind: MemberWakeRetryableKind,
) {
    let attempt = open_operators_wake(authority, local);
    authority
        .apply_signal(MobMachineSignal::ResolveMemberRevivalRetryable {
            agent_identity: identity(local),
            attempt,
            kind,
        })
        .expect("the retryable end of the wake is answered");
}

/// The kind the machine records for the local member's last retryable wake,
/// with the member's phase.
fn retrying_and_phase(
    authority: &MobMachineAuthority,
    local: &str,
) -> (
    Option<MemberWakeRetryableKind>,
    Option<MemberMaterializationPhase>,
) {
    (
        authority
            .state()
            .member_wake_retrying
            .get(&identity(local))
            .copied(),
        authority
            .state()
            .member_materialization
            .get(&identity(local))
            .copied(),
    )
}

/// A wake that ends retryable records its kind for the member, each kind,
/// the later one over the earlier. A wake that is abandoned back to Dormant
/// keeps the record. The record ends where the retry ends: a wake that ends
/// Live, a wake that records the member Broken, and the end of the member's
/// seat.
#[test]
fn a_retryable_wake_is_recorded_until_the_member_is_live_broken_or_retired() {
    let seeded = placed_and_local_members("alpha", "beta");
    let dormant = || as_replayed_dormant(seeded.state(), "beta");
    let recorded = |kind| (Some(kind), Some(MemberMaterializationPhase::Dormant));

    // Recorded, each kind, the later one over the earlier.
    let mut authority = dormant();
    assert_eq!(
        retrying_and_phase(&authority, "beta"),
        (None, Some(MemberMaterializationPhase::Dormant)),
        "a member whose wakes never ended retryable has no record"
    );
    for kind in [
        MemberWakeRetryableKind::ResumeGateUnavailable,
        MemberWakeRetryableKind::HostingClaimHeld,
        MemberWakeRetryableKind::WakeTimedOut,
    ] {
        wake_ends_retryable(&mut authority, "beta", kind);
        assert_eq!(
            retrying_and_phase(&authority, "beta"),
            recorded(kind),
            "{kind:?}"
        );
    }

    // An abandoned wake keeps the record.
    let attempt = open_operators_wake(&mut authority, "beta");
    assert_eq!(
        retrying_and_phase(&authority, "beta"),
        (
            Some(MemberWakeRetryableKind::WakeTimedOut),
            Some(MemberMaterializationPhase::Waking)
        ),
        "the record stands while the member is woken again"
    );
    authority
        .apply_signal(MobMachineSignal::AbandonMemberWake {
            agent_identity: identity("beta"),
            attempt,
            kind: MemberWakeAbandonKind::NotCurrent,
            reason: "the wake is no longer current".to_string(),
        })
        .expect("the abandoned wake is answered");
    assert_eq!(
        retrying_and_phase(&authority, "beta"),
        recorded(MemberWakeRetryableKind::WakeTimedOut),
        "an abandoned wake keeps the record"
    );

    // A wake that ends Live ends the record.
    let attempt = open_operators_wake(&mut authority, "beta");
    authority
        .apply_signal(MobMachineSignal::ResolveMemberRevivalBound {
            agent_identity: identity("beta"),
            attempt,
        })
        .expect("the wake's binding is requested");
    authority
        .apply_signal(MobMachineSignal::ResolveMemberRevivalSucceeded {
            agent_identity: identity("beta"),
            attempt,
        })
        .expect("the wake ends Live");
    assert_eq!(
        retrying_and_phase(&authority, "beta"),
        (None, Some(MemberMaterializationPhase::Live)),
        "a wake that ends Live ends the record"
    );

    // A refused build preparation is recorded like any other kind.
    let mut authority = dormant();
    wake_ends_retryable(
        &mut authority,
        "beta",
        MemberWakeRetryableKind::BuildPreparationRefused,
    );
    assert_eq!(
        retrying_and_phase(&authority, "beta"),
        recorded(MemberWakeRetryableKind::BuildPreparationRefused)
    );

    // A wake that records the member Broken ends the record.
    let mut authority = dormant();
    wake_ends_retryable(
        &mut authority,
        "beta",
        MemberWakeRetryableKind::ResumeGateUnavailable,
    );
    let attempt = open_operators_wake(&mut authority, "beta");
    authority
        .apply_signal(MobMachineSignal::ResolveMemberRevivalFailed {
            agent_identity: identity("beta"),
            reason: "the member's session cannot be restored".to_string(),
            attempt,
        })
        .expect("the failed wake is answered");
    assert!(
        authority
            .state()
            .member_restore_failures
            .contains_key(&identity("beta")),
        "the member is recorded Broken"
    );
    assert_eq!(
        retrying_and_phase(&authority, "beta"),
        (None, None),
        "a member recorded Broken has no retry record"
    );

    // The end of the member's seat ends the record.
    let mut authority = dormant();
    wake_ends_retryable(
        &mut authority,
        "beta",
        MemberWakeRetryableKind::ResumeGateUnavailable,
    );
    let session = authority
        .state()
        .member_session_bindings
        .get(&identity("beta"))
        .cloned()
        .expect("the local member's session is bound");
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::Retire {
            mob_id: MobId("test-mob".to_string()),
            agent_runtime_id: runtime_id("beta", 0),
            agent_identity: identity("beta"),
            generation: Generation(0),
            releasing: Some(session.clone()),
            session_id: Some(session),
        },
    )
    .expect("the member's retirement starts");
    assert_eq!(
        retrying_and_phase(&authority, "beta"),
        (None, None),
        "a retiring member has no retry record"
    );
}

/// The local member is Waking for a cause that owes nothing when the edge to
/// the placed member is recorded, and its operation owner ends while it
/// wakes: the member is marked. The wake then ends `end`.
fn wired_and_marked_while_waking_then_its_wake_ends(
    placed: &str,
    local: &str,
    end: WakeEndsDormant,
) -> LocalMemberAfterItsWake {
    let seeded = placed_and_local_members(placed, local);
    let mut authority = as_replayed_dormant(seeded.state(), local);
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::WakeMember {
            agent_identity: identity(local),
            cause: MemberWakeCause::Operator,
            observed_missing: false,
            input_class: PeerInputClass::Content,
            sender_waking: false,
        },
    )
    .expect("the operator's wake is admitted");
    let edge = WiringEdge::new(identity(placed), identity(local));
    MobMachineMutator::apply(&mut authority, wire_input(&edge, false)).expect("wire accepted");
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::MarkMemberOperationOwnerEnded {
            agent_identity: identity(local),
        },
    )
    .expect("the end of the member's operation owner is taken");
    assert!(
        authority
            .state()
            .member_operation_owner_ended
            .contains(&identity(local)),
        "a Waking member is marked"
    );
    end_wake_dormant(&mut authority, local, end);
    local_member_after_its_wake(&authority, local, &edge)
}

/// A member marked as one whose operation owner ended is woken by nothing
/// until its host releases it, and an owed wake of it would only be refused.
/// When the wake of such a member ends back in Dormant beside a placed peer,
/// the member is left owed nothing, as the wiring arms leave a marked member
/// they do not wake. Every end that returns a wake to Dormant, both edge
/// orders.
#[test]
fn a_marked_member_wired_to_a_placed_member_while_waking_is_not_left_owed() {
    let mut reads = Vec::new();
    for end in [
        WakeEndsDormant::Retryable,
        WakeEndsDormant::RetryableBuildPreparation,
        WakeEndsDormant::Abandoned,
    ] {
        for (placed, local) in [("alpha", "beta"), ("zulu", "beta")] {
            let after = wired_and_marked_while_waking_then_its_wake_ends(placed, local, end);
            eprintln!("{end:?} ({placed} - {local}): marked while Waking: {after:?}");
            reads.push((end, placed, after));
        }
    }
    for (end, placed, after) in reads {
        assert_eq!(
            after,
            LocalMemberAfterItsWake {
                edge_wired: true,
                phase: Some(MemberMaterializationPhase::Dormant),
                owed: None,
            },
            "a marked member is left owed nothing after {end:?} (placed {placed})"
        );
    }
}

/// Phase 4 — the `host_bound` guard on `RecordRouteInstall{Install}`
/// has its own pin: an obligation naming an UNBOUND host is rejected, a
/// half-bound (`Requested`) host is still rejected, and only a committed
/// bind admits the obligation and emits `RouteInstallRequested`.
#[test]
fn route_install_requires_bound_host() {
    let mut authority = MobMachineAuthority::new();
    bind_owner_bridge(&mut authority);
    let host = host_id("host-c");
    // A wiring edge joins seated members (`edge_endpoints_seated_or_held`):
    // seat both ends, local, so only the host's bind phase decides.
    seed_local_member(
        &mut authority,
        "alpha",
        0,
        SpawnPolicyRuntimeMode::TurnDriven,
    );
    seed_local_member(
        &mut authority,
        "beta",
        0,
        SpawnPolicyRuntimeMode::TurnDriven,
    );
    let edge = WiringEdge::new(identity("alpha"), identity("beta"));
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::WireMembers { edge: edge.clone() },
    )
    .expect("wire accepted");
    let install = RouteInstallObligation {
        edge,
        host: host.clone(),
        kind: RouteObligationKind::Install,
    };

    assert!(
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RecordRouteInstall {
                obligation: install.clone(),
            },
        )
        .is_err(),
        "an obligation naming an unbound host must be rejected",
    );

    // A Requested (half-bound) host is NOT Bound — still rejected.
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::BeginHostBind {
            host_id: host.clone(),
            expected_endpoint: PeerAddress(format!("tcp://hosts/{}", host.0)),
            binding_generation: 1,
        },
    )
    .expect("BeginHostBind must open the bind window");
    assert!(
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RecordRouteInstall {
                obligation: install.clone(),
            },
        )
        .is_err(),
        "a half-bound (Requested) host must be rejected",
    );

    MobMachineMutator::apply(
        &mut authority,
        commit_host_bind_input(&host, 1, HostCaps::FULL),
    )
    .expect("CommitHostBind must commit the requested bind");
    let recorded = MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RecordRouteInstall {
            obligation: install.clone(),
        },
    )
    .expect("install obligation accepted once the host is Bound");
    assert!(
        recorded.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::RouteInstallRequested { obligation } if obligation == &install
        )),
        "the admitted obligation emits RouteInstallRequested",
    );
    assert!(authority.state().pending_route_installs.contains(&install));
}

// ==========================================================================
// Grants (§6.5/§8)
// ==========================================================================

#[test]
fn grant_lifecycle_stores_expiry_as_data_and_revalidates_revoke_partitions() {
    let mut authority = MobMachineAuthority::new();
    let principal = PrincipalId("console:luka".to_string());
    let scopes = BTreeSet::from([
        ControlScope::List,
        ControlScope::ReadHistory,
        ControlScope::Cancel,
    ]);

    let granted = MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::GrantOperatorScopes {
            principal: principal.clone(),
            scopes: scopes.clone(),
            expires_at_ms: Some(1_234_567),
        },
    )
    .expect("grant accepted");
    assert!(granted.effects().iter().any(|effect| matches!(
        effect,
        MobMachineEffect::GrantRecorded {
            expires_at_ms: Some(1_234_567),
            ..
        }
    )));
    // Expiry is DATA: the machine stores the raw timestamp and no grant
    // input carries a clock reading to compare it against.
    assert_eq!(
        authority.state().operator_grant_scopes.get(&principal),
        Some(&scopes),
    );
    assert_eq!(
        authority.state().operator_grant_expiries.get(&principal),
        Some(&Some(1_234_567)),
    );

    // A partition that does not cover the recorded grant is rejected.
    assert!(
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RevokeOperatorScopes {
                principal: principal.clone(),
                revoked: BTreeSet::from([ControlScope::Cancel]),
                remaining: BTreeSet::from([ControlScope::List]),
            },
        )
        .is_err(),
        "a proposed partition omitting a granted scope must be rejected",
    );
    // A partition claiming a never-granted scope is rejected.
    assert!(
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RevokeOperatorScopes {
                principal: principal.clone(),
                revoked: BTreeSet::from([ControlScope::AdminHost]),
                remaining: BTreeSet::from([
                    ControlScope::List,
                    ControlScope::ReadHistory,
                    ControlScope::Cancel
                ]),
            },
        )
        .is_err(),
        "revoking a scope that was never granted must be rejected",
    );

    // Partial revoke replaces the scope set and keeps the expiry.
    let partial = MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RevokeOperatorScopes {
            principal: principal.clone(),
            revoked: BTreeSet::from([ControlScope::Cancel]),
            remaining: BTreeSet::from([ControlScope::List, ControlScope::ReadHistory]),
        },
    )
    .expect("validated partial revoke accepted");
    assert!(
        partial
            .effects()
            .iter()
            .any(|effect| matches!(effect, MobMachineEffect::GrantRevoked { .. }))
    );
    assert_eq!(
        authority.state().operator_grant_scopes.get(&principal),
        Some(&BTreeSet::from([
            ControlScope::List,
            ControlScope::ReadHistory,
        ])),
    );
    assert_eq!(
        authority.state().operator_grant_expiries.get(&principal),
        Some(&Some(1_234_567)),
        "partial revoke retains the recorded expiry",
    );

    // Full revoke removes both maps.
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RevokeOperatorScopes {
            principal: principal.clone(),
            revoked: BTreeSet::from([ControlScope::List, ControlScope::ReadHistory]),
            remaining: BTreeSet::new(),
        },
    )
    .expect("full revoke accepted");
    assert!(
        !authority
            .state()
            .operator_grant_scopes
            .contains_key(&principal)
    );
    assert!(
        !authority
            .state()
            .operator_grant_expiries
            .contains_key(&principal)
    );

    // Revoking an absent grant with an empty partition is an idempotent no-op.
    let absent = MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RevokeOperatorScopes {
            principal,
            revoked: BTreeSet::new(),
            remaining: BTreeSet::new(),
        },
    )
    .expect("absent-grant revoke is a no-op");
    assert!(absent.effects().is_empty());
}

// ==========================================================================
// Subscription third outcome (§6.5)
// ==========================================================================

#[test]
fn subscription_third_outcome_routes_remote_members_and_keeps_peer_only_reject() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-b");
    bind_owner_bridge(&mut authority);
    bind_host(&mut authority, &host, 1, HostCaps::FULL);
    let local_binding = seed_local_member(
        &mut authority,
        "local",
        0,
        SpawnPolicyRuntimeMode::TurnDriven,
    );
    seed_remote_member(
        &mut authority,
        "remote",
        0,
        &host,
        SpawnPolicyRuntimeMode::TurnDriven,
    );
    // Peer-only member: opened + committed with no bridge session.
    authorize_spawn_profile(&mut authority, "peer-only", 0, None);
    MobMachineMutator::apply(
        &mut authority,
        begin_spawn_local("peer-only", 0, None, SpawnPolicyRuntimeMode::TurnDriven),
    )
    .expect("peer-only BeginSpawnExec accepted");
    MobMachineMutator::apply(
        &mut authority,
        commit_membership_local("peer-only", 0, None, SpawnPolicyRuntimeMode::TurnDriven),
    )
    .expect("peer-only CommitSpawnMembership accepted");

    // Local member: unchanged local authorize outcome.
    let local = MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::SubscribeAgentEvents {
            agent_identity: identity("local"),
        },
    )
    .expect("local subscribe accepted");
    assert!(local.effects().iter().any(|effect| matches!(
        effect,
        MobMachineEffect::AuthorizeAgentEventSubscription { session_id, .. }
            if session_id == &local_binding
    )));

    // Remote member: the third outcome, carrying the placement host.
    let remote = MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::SubscribeAgentEvents {
            agent_identity: identity("remote"),
        },
    )
    .expect("remote subscribe accepted");
    assert!(remote.effects().iter().any(|effect| matches!(
        effect,
        MobMachineEffect::AuthorizeExternalAgentEventSubscription { agent_identity, host: h }
            if agent_identity == &identity("remote") && h == &host
    )));
    assert!(
        !remote.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::AuthorizeAgentEventSubscription { .. }
        )),
        "a placed member must not receive the local authorize outcome",
    );

    // Peer-only member: unchanged NoSessionBinding reject (the pin).
    let peer_only = MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::SubscribeAgentEvents {
            agent_identity: identity("peer-only"),
        },
    )
    .expect("peer-only subscribe classified");
    assert!(peer_only.effects().iter().any(|effect| matches!(
        effect,
        MobMachineEffect::RejectAgentEventSubscription { .. }
    )));

    // SubscribeAll carries the machine-validated external member set.
    let session_bound_runtimes = BTreeSet::from([runtime_id("local", 0), runtime_id("remote", 0)]);
    let external_members = BTreeSet::from([identity("remote")]);
    let all = MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::SubscribeAllAgentEvents {
            session_bound_runtimes: session_bound_runtimes.clone(),
            external_members: external_members.clone(),
        },
    )
    .expect("subscribe-all accepted with a consistent external set");
    assert!(all.effects().iter().any(|effect| matches!(
        effect,
        MobMachineEffect::AuthorizeAllAgentEventSubscription { external_members: ext, .. }
            if ext == &external_members
    )));

    // An external set that silently omits a placed member is rejected — the
    // silent cap this seam existed to kill.
    assert!(
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::SubscribeAllAgentEvents {
                session_bound_runtimes,
                external_members: BTreeSet::new(),
            },
        )
        .is_err(),
        "an external-member observation omitting a placed member must be rejected",
    );
}

// ==========================================================================
// Member-operator upcall admission (§15 R6)
// ==========================================================================

#[test]
fn member_operator_admission_covers_accept_and_every_reject_cause() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-b");
    bind_owner_bridge(&mut authority);
    bind_host(&mut authority, &host, 1, HostCaps::FULL);
    seed_remote_member(
        &mut authority,
        "remote",
        0,
        &host,
        SpawnPolicyRuntimeMode::TurnDriven,
    );
    seed_local_member(
        &mut authority,
        "local",
        0,
        SpawnPolicyRuntimeMode::TurnDriven,
    );
    // Give the local member a registered peer so the sender-key check can
    // pass and the placement check is the discriminating reject.
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RegisterMemberPeer {
            agent_identity: identity("local"),
            agent_runtime_id: runtime_id("local", 0),
            generation: Generation(0),
            fence_token: FenceToken(1),
            peer_endpoint: member_endpoint("local", 5),
        },
    )
    .expect("local peer registration accepted");

    let resolve = |authority: &mut MobMachineAuthority,
                   name: &str,
                   generation: u64,
                   fence_token: u64,
                   requester_host: &str,
                   requester_host_binding_generation: u64,
                   requester_session: &str,
                   sender: &str| {
        let transition = MobMachineMutator::apply(
            authority,
            MobMachineInput::ResolveMemberOperatorAdmission {
                agent_identity: identity(name),
                requester_generation: Generation(generation),
                requester_fence_token: FenceToken(fence_token),
                requester_host_id: HostId(requester_host.to_string()),
                requester_host_binding_generation,
                requester_member_session_id: SessionId(requester_session.to_string()),
                sender_peer_id: PeerId(sender.to_string()),
                request_id: "req-1".to_string(),
            },
        )
        .expect("member-operator admission is total");
        transition
            .effects()
            .iter()
            .find_map(|effect| match effect {
                MobMachineEffect::MemberOperatorAdmitted { .. } => Some(None),
                MobMachineEffect::MemberOperatorRejected { cause, .. } => Some(Some(*cause)),
                _ => None,
            })
            .expect("admission must emit a verdict")
    };

    assert_eq!(
        resolve(
            &mut authority,
            "remote",
            0,
            1,
            "host-b",
            1,
            "member-host-session-remote",
            "peer-remote",
        ),
        None,
        "a placed member with the matching sender key is admitted",
    );
    assert_eq!(
        resolve(
            &mut authority,
            "ghost",
            1,
            1,
            "host-b",
            1,
            "ghost-session",
            "peer-ghost",
        ),
        Some(MemberOperatorRejectKind::UnknownIdentity),
    );
    assert_eq!(
        resolve(
            &mut authority,
            "remote",
            0,
            1,
            "host-b",
            1,
            "member-host-session-remote",
            "peer-imposter",
        ),
        Some(MemberOperatorRejectKind::SenderKeyMismatch),
    );
    assert_eq!(
        resolve(
            &mut authority,
            "remote",
            1,
            1,
            "host-b",
            1,
            "member-host-session-remote",
            "peer-remote",
        ),
        Some(MemberOperatorRejectKind::StaleGeneration),
    );
    assert_eq!(
        resolve(
            &mut authority,
            "remote",
            0,
            99,
            "host-b",
            1,
            "member-host-session-remote",
            "peer-remote",
        ),
        Some(MemberOperatorRejectKind::StaleFence),
    );
    assert_eq!(
        resolve(
            &mut authority,
            "remote",
            0,
            1,
            "host-b",
            1,
            "stale-member-session",
            "peer-remote",
        ),
        Some(MemberOperatorRejectKind::StaleSession),
    );
    assert_eq!(
        resolve(
            &mut authority,
            "local",
            0,
            1,
            "host-b",
            1,
            "bridge-local-gen0",
            "peer-local",
        ),
        Some(MemberOperatorRejectKind::NoPlacement),
    );
    assert_eq!(
        resolve(
            &mut authority,
            "remote",
            0,
            1,
            "host-other",
            1,
            "member-host-session-remote",
            "peer-remote",
        ),
        Some(MemberOperatorRejectKind::StaleHost),
    );
    assert_eq!(
        resolve(
            &mut authority,
            "remote",
            0,
            1,
            "host-b",
            2,
            "member-host-session-remote",
            "peer-remote",
        ),
        Some(MemberOperatorRejectKind::StaleHostBindingGeneration),
    );
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RevokeHost {
            host_id: host.clone(),
            binding_generation: 1,
        },
    )
    .expect("revoke accepted");
    assert_eq!(
        resolve(
            &mut authority,
            "remote",
            0,
            1,
            "host-b",
            1,
            "member-host-session-remote",
            "peer-remote",
        ),
        Some(MemberOperatorRejectKind::HostRevoked),
        "placement survives revoke, so the upcall reject is HostRevoked",
    );
}

// ==========================================================================
// Retirement disposal (§19.L2/L4)
// ==========================================================================

#[test]
fn active_member_archival_without_retire_admission_is_rejected() {
    let mut authority = MobMachineAuthority::new();
    let binding = seed_local_member(
        &mut authority,
        "alpha",
        0,
        SpawnPolicyRuntimeMode::TurnDriven,
    );

    let error = authority
        .apply_signal(MobMachineSignal::ObserveMemberRetirementArchived {
            agent_identity: identity("alpha"),
            agent_runtime_id: runtime_id("alpha", 0),
            fence_token: FenceToken(1),
            generation: Generation(0),
            session_id: Some(binding),
            disposal: MemberSessionDisposal::Archived,
            preserve_machine_topology: false,
        })
        .expect_err("archive observation without Retire admission must fail closed");
    assert!(
        error
            .to_string()
            .contains("guard rejected transition from phase Running"),
        "unexpected rejection: {error}"
    );
    assert!(
        authority
            .state()
            .live_runtime_ids
            .contains(&runtime_id("alpha", 0)),
        "rejected archival must leave the active incarnation untouched"
    );
}

#[test]
fn local_retirement_archival_carries_typed_disposal() {
    let mut authority = MobMachineAuthority::new();
    let binding = seed_local_member(
        &mut authority,
        "alpha",
        0,
        SpawnPolicyRuntimeMode::TurnDriven,
    );
    let retirement_started = MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::Retire {
            mob_id: MobId("test-mob".to_string()),
            agent_runtime_id: runtime_id("alpha", 0),
            agent_identity: identity("alpha"),
            generation: Generation(0),
            releasing: Some(binding.clone()),
            session_id: Some(binding.clone()),
        },
    )
    .expect("local retire accepted");
    assert!(retirement_started.effects().iter().any(|effect| matches!(
        effect,
        MobMachineEffect::AppendLifecycleJournal {
            kind: MobLifecycleJournalKind::MemberRetirementStartedReleasing,
            agent_identity: Some(agent_identity),
            agent_runtime_id: Some(agent_runtime_id),
            generation: Some(Generation(0)),
            session_id: Some(session_id),
            ..
        } if agent_identity == &identity("alpha")
            && agent_runtime_id == &runtime_id("alpha", 0)
            && session_id == &binding
    )));
    assert!(!retirement_started.effects().iter().any(|effect| matches!(
        effect,
        MobMachineEffect::AppendLifecycleJournal {
            kind: MobLifecycleJournalKind::MemberRetired,
            ..
        }
    )));
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::SessionIngressDetachedForMobDestroy {
            mob_id: MobId("test-mob".to_string()),
            agent_runtime_id: runtime_id("alpha", 0),
        },
    )
    .expect("the exact session-ingress detach proof closes before archival");

    let retired = authority
        .apply_signal(MobMachineSignal::ObserveMemberRetirementArchived {
            agent_identity: identity("alpha"),
            agent_runtime_id: runtime_id("alpha", 0),
            fence_token: FenceToken(1),
            generation: Generation(0),
            session_id: Some(binding.clone()),
            disposal: MemberSessionDisposal::Archived,
            preserve_machine_topology: false,
        })
        .expect("archival observation with a typed disposal accepted");
    assert!(retired.effects().iter().any(|effect| matches!(
        effect,
        MobMachineEffect::AppendLifecycleJournal {
            kind: MobLifecycleJournalKind::MemberRetired,
            agent_identity: Some(agent_identity),
            agent_runtime_id: Some(agent_runtime_id),
            generation: Some(Generation(0)),
            session_id: Some(session_id),
            ..
        } if agent_identity == &identity("alpha")
            && agent_runtime_id == &runtime_id("alpha", 0)
            && session_id == &binding
    )));
    assert!(!retired.effects().iter().any(|effect| matches!(
        effect,
        MobMachineEffect::AppendLifecycleJournal {
            kind: MobLifecycleJournalKind::MemberRetirementStarted,
            ..
        }
    )));
    assert!(
        !authority
            .state()
            .live_runtime_ids
            .contains(&runtime_id("alpha", 0)),
        "archival completes the member teardown",
    );
}

#[test]
fn remote_retire_emits_host_addressed_release_and_destroy_clears_placement() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-b");
    bind_owner_bridge(&mut authority);
    bind_host(&mut authority, &host, 1, HostCaps::FULL);
    let ack_session = seed_remote_member(
        &mut authority,
        "remote",
        0,
        &host,
        SpawnPolicyRuntimeMode::TurnDriven,
    );

    // Retire of a placed member goes through the host-addressed release, not
    // the local runtime retire.
    let retire = MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::Retire {
            mob_id: MobId("test-mob".to_string()),
            agent_runtime_id: runtime_id("remote", 0),
            agent_identity: identity("remote"),
            generation: Generation(0),
            releasing: Some(ack_session.clone()),
            session_id: Some(ack_session),
        },
    )
    .expect("remote retire accepted");
    let release = retire.effects().iter().find_map(|effect| match effect {
        MobMachineEffect::RequestMemberRelease {
            agent_identity,
            generation,
            host,
            ..
        } => Some((agent_identity.clone(), *generation, host.clone())),
        _ => None,
    });
    assert_eq!(
        release,
        Some((identity("remote"), Generation(0), host.clone())),
        "remote retire must emit the host-addressed release verb",
    );
    assert!(
        !retire.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::RequestRuntimeRetire { .. }
                | MobMachineEffect::RequestSessionIngressDetachForMobDestroy { .. }
        )),
        "a placed member never routes through the local runtime-retire path",
    );
    assert_eq!(
        authority.state().member_placement.get(&identity("remote")),
        Some(&host),
        "non-destroy retirement keeps the placement fact",
    );

    // Destroy-over-remote-members: the destroy archival signal (typed
    // disposal from the ack) clears placement and materialization failures.
    let mut destroy_authority = MobMachineAuthority::new();
    bind_owner_bridge(&mut destroy_authority);
    bind_host(&mut destroy_authority, &host, 1, HostCaps::FULL);
    let ack_session = seed_remote_member(
        &mut destroy_authority,
        "remote",
        0,
        &host,
        SpawnPolicyRuntimeMode::TurnDriven,
    );
    begin_lifecycle_quiesce(
        &mut destroy_authority,
        PlacedCompletionLifecycleIntentKind::Destroy,
    );
    destroy_authority
        .apply_signal(MobMachineSignal::AdmitDestroyCleanup)
        .expect("destroy cleanup admitted");
    let destroy_retire = destroy_authority
        .apply_signal(MobMachineSignal::AdmitDestroyMemberRetire {
            mob_id: MobId("test-mob".to_string()),
            agent_identity: identity("remote"),
            agent_runtime_id: runtime_id("remote", 0),
            fence_token: FenceToken(1),
            generation: Generation(0),
            session_id: Some(ack_session.clone()),
        })
        .expect("destroy member retire admitted for the placed member");
    assert!(
        destroy_retire
            .effects()
            .iter()
            .any(|effect| matches!(effect, MobMachineEffect::RequestMemberRelease { .. })),
        "destroy over a placed member releases via the host-addressed verb",
    );
    destroy_authority
        .apply_signal(MobMachineSignal::ObserveDestroyMemberRetirementArchived {
            agent_identity: identity("remote"),
            agent_runtime_id: runtime_id("remote", 0),
            fence_token: FenceToken(1),
            generation: Generation(0),
            session_id: Some(ack_session),
            disposal: MemberSessionDisposal::RuntimeReleasedOnlyNoDurableSessions,
        })
        .expect("destroy archival with the ack disposal accepted");
    let state = destroy_authority.state();
    assert!(
        !state.member_placement.contains_key(&identity("remote")),
        "the destroy family clears member_placement",
    );
    assert!(
        !state
            .member_materialization_failures
            .contains_key(&identity("remote"))
    );
    check_multi_host_invariants(state);
}

#[test]
fn placed_shutdown_requires_exact_release_terminal_before_skipping_interrupt() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-placed-shutdown");
    bind_owner_bridge(&mut authority);
    bind_host(&mut authority, &host, 1, HostCaps::FULL);
    let member_session = seed_remote_member(
        &mut authority,
        "placed-autonomous",
        0,
        &host,
        SpawnPolicyRuntimeMode::AutonomousHost,
    );
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::Retire {
            mob_id: MobId("test-mob".to_string()),
            agent_runtime_id: runtime_id("placed-autonomous", 0),
            agent_identity: identity("placed-autonomous"),
            generation: Generation(0),
            releasing: Some(member_session.clone()),
            session_id: Some(member_session.clone()),
        },
    )
    .expect("placed retirement admitted");

    let classify = |authority: &mut MobMachineAuthority, placed_release_confirmed| {
        MobMachineMutator::apply(
            authority,
            MobMachineInput::ResolveAutonomousShutdownMemberAction {
                agent_identity: identity("placed-autonomous"),
                agent_runtime_id: runtime_id("placed-autonomous", 0),
                fence_token: FenceToken(1),
                generation: Generation(0),
                session_id: Some(member_session.clone()),
                session_has_live_actor: false,
                session_projection_visible: false,
                runtime_residue_present: false,
                archive_authority_known: false,
                placed_release_confirmed,
                keeps_durable_run: false,
            },
        )
        .expect("placed shutdown action must classify")
    };
    let unresolved = classify(&mut authority, false);
    assert!(unresolved.effects().iter().any(|effect| matches!(
        effect,
        MobMachineEffect::AutonomousShutdownMemberActionResolved {
            action: AutonomousShutdownMemberActionKind::Interrupt,
            ..
        }
    )));

    let released = classify(&mut authority, true);
    assert!(released.effects().iter().any(|effect| matches!(
        effect,
        MobMachineEffect::AutonomousShutdownMemberActionResolved {
            action: AutonomousShutdownMemberActionKind::SkipTerminalRetirementAnchor,
            ..
        }
    )));
}

/// A Shutdown that keeps a live durable autonomous member's run for the next
/// start resolves `KeepForResume` instead of `Interrupt`: its kickoff stays
/// open and the runtime stop suspends its running turn. A Shutdown that keeps
/// nothing still interrupts it, and so does any Shutdown once the member is
/// retiring.
#[test]
fn shutdown_keeps_a_live_durable_autonomous_members_run_for_resume() {
    let mut authority = MobMachineAuthority::new();
    let session = seed_local_member(
        &mut authority,
        "kept",
        0,
        SpawnPolicyRuntimeMode::AutonomousHost,
    );
    let classify = |authority: &mut MobMachineAuthority, keeps_durable_run| {
        let transition = MobMachineMutator::apply(
            authority,
            MobMachineInput::ResolveAutonomousShutdownMemberAction {
                agent_identity: identity("kept"),
                agent_runtime_id: runtime_id("kept", 0),
                fence_token: FenceToken(1),
                generation: Generation(0),
                session_id: Some(session.clone()),
                session_has_live_actor: true,
                session_projection_visible: true,
                runtime_residue_present: true,
                archive_authority_known: true,
                placed_release_confirmed: false,
                keeps_durable_run,
            },
        )
        .expect("the live member's shutdown action classifies");
        transition
            .effects()
            .iter()
            .filter_map(|effect| match effect {
                MobMachineEffect::AutonomousShutdownMemberActionResolved { action, .. } => {
                    Some(*action)
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        (
            classify(&mut authority, false),
            classify(&mut authority, true)
        ),
        (
            vec![AutonomousShutdownMemberActionKind::Interrupt],
            vec![AutonomousShutdownMemberActionKind::KeepForResume],
        ),
        "only a Shutdown that keeps the member's durable run keeps it"
    );

    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::Retire {
            mob_id: MobId("test-mob".to_string()),
            agent_runtime_id: runtime_id("kept", 0),
            agent_identity: identity("kept"),
            generation: Generation(0),
            releasing: Some(session.clone()),
            session_id: Some(session.clone()),
        },
    )
    .expect("local retire accepted");
    assert_eq!(
        classify(&mut authority, true),
        vec![AutonomousShutdownMemberActionKind::Interrupt],
        "a retiring member is interrupted even when the Shutdown keeps durable runs"
    );
    check_multi_host_invariants(authority.state());
}

#[test]
fn destroy_requires_host_authority_to_be_revoked_first() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-destroy-guard");
    bind_owner_bridge(&mut authority);
    bind_host(&mut authority, &host, 1, HostCaps::FULL);
    begin_lifecycle_quiesce(&mut authority, PlacedCompletionLifecycleIntentKind::Destroy);
    authority
        .apply_signal(MobMachineSignal::AdmitDestroyCleanup)
        .expect("destroy cleanup admitted");

    MobMachineMutator::apply(&mut authority, MobMachineInput::Destroy)
        .expect_err("destroy must reject while durable host authority remains");

    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RevokeHost {
            host_id: host.clone(),
            binding_generation: 1,
        },
    )
    .expect("authenticated shell protocol may commit the host revoke");
    MobMachineMutator::apply(&mut authority, MobMachineInput::Destroy)
        .expect("destroy may commit after every host authority is drained");
    let state = authority.state();
    assert!(state.host_bind_phase.is_empty());
    assert!(state.mob_hosts.is_empty());
    assert!(state.host_authority_epochs.is_empty());
    check_multi_host_invariants(state);
}

// ==========================================================================
// 2-host × 3-member invariant walk (the kernel-test analog of TLC bounds)
// ==========================================================================

#[test]
fn two_hosts_three_members_invariant_walk() {
    let mut authority = MobMachineAuthority::new();
    let host_live = host_id("host-live");
    let host_dark = host_id("host-dark");
    bind_owner_bridge(&mut authority);
    bind_host(&mut authority, &host_live, 1, HostCaps::FULL);
    bind_host(
        &mut authority,
        &host_dark,
        1,
        HostCaps {
            live: false,
            ..HostCaps::FULL
        },
    );
    check_multi_host_invariants(authority.state());
    assert!(
        authority
            .state()
            .host_live_endpoints
            .contains_key(&host_live)
    );
    assert!(
        !authority
            .state()
            .host_live_endpoints
            .contains_key(&host_dark)
    );

    // One local member, two remote members across the two hosts.
    let local_binding = seed_local_member(
        &mut authority,
        "alpha",
        0,
        SpawnPolicyRuntimeMode::TurnDriven,
    );
    check_multi_host_invariants(authority.state());
    seed_remote_member(
        &mut authority,
        "beta",
        0,
        &host_live,
        SpawnPolicyRuntimeMode::TurnDriven,
    );
    check_multi_host_invariants(authority.state());
    let gamma_session = seed_remote_member(
        &mut authority,
        "gamma",
        0,
        &host_dark,
        SpawnPolicyRuntimeMode::TurnDriven,
    );
    check_multi_host_invariants(authority.state());
    assert_eq!(authority.state().member_placement.len(), 2);
    assert!(
        !authority
            .state()
            .member_placement
            .contains_key(&identity("alpha"))
    );

    // Retire the member on the dark host through the release verb, then
    // archive it with the ack disposal.
    let remote_retirement_started = MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::Retire {
            mob_id: MobId("test-mob".to_string()),
            agent_runtime_id: runtime_id("gamma", 0),
            agent_identity: identity("gamma"),
            generation: Generation(0),
            releasing: Some(gamma_session.clone()),
            session_id: Some(gamma_session.clone()),
        },
    )
    .expect("remote retire accepted");
    assert!(
        remote_retirement_started
            .effects()
            .iter()
            .any(|effect| matches!(
                effect,
                MobMachineEffect::AppendLifecycleJournal {
                    kind: MobLifecycleJournalKind::MemberRetirementStartedPreservingBinding,
                    generation: Some(Generation(0)),
                    session_id: Some(session_id),
                    ..
                } if session_id == &gamma_session
            ))
    );
    check_multi_host_invariants(authority.state());
    let remote_retired = authority
        .apply_signal(MobMachineSignal::ObserveMemberRetirementArchived {
            agent_identity: identity("gamma"),
            agent_runtime_id: runtime_id("gamma", 0),
            fence_token: FenceToken(1),
            generation: Generation(0),
            session_id: Some(gamma_session.clone()),
            disposal: MemberSessionDisposal::Archived,
            preserve_machine_topology: false,
        })
        .expect("remote archival accepted with the ack disposal");
    assert!(remote_retired.effects().iter().any(|effect| matches!(
        effect,
        MobMachineEffect::AppendLifecycleJournal {
            kind: MobLifecycleJournalKind::MemberRetired,
            generation: Some(Generation(0)),
            session_id: Some(session_id),
            ..
        } if session_id == &gamma_session
    )));
    check_multi_host_invariants(authority.state());

    // Local member still healthy and locally routed.
    let local = MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::SubscribeAgentEvents {
            agent_identity: identity("alpha"),
        },
    )
    .expect("local subscribe accepted");
    assert!(local.effects().iter().any(|effect| matches!(
        effect,
        MobMachineEffect::AuthorizeAgentEventSubscription { session_id, .. }
            if session_id == &local_binding
    )));

    // Revoking the live host leaves beta's placement (revival ladder), and
    // every invariant still holds.
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RevokeHost {
            host_id: host_live,
            binding_generation: 1,
        },
    )
    .expect("revoke accepted");
    check_multi_host_invariants(authority.state());
}

// ==========================================================================
// Phase 5 grant-fact pins (ADJ-P5-2 / ADJ-P5-8)
// ==========================================================================

/// T-MH1 — machine-layer twin of the runtime rotation row: the supervisor
/// rotation input family never touches the grant maps (grants are
/// principal→mob facts, not epoch-scoped — §8:268).
#[test]
fn rotation_transitions_leave_grant_maps_untouched() {
    let mut authority = MobMachineAuthority::new();
    let principal = PrincipalId("console:auditor".to_string());
    let scopes = BTreeSet::from([ControlScope::List, ControlScope::AdminHost]);

    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::GrantOperatorScopes {
            principal: principal.clone(),
            scopes: scopes.clone(),
            expires_at_ms: Some(9_876_543),
        },
    )
    .expect("grant accepted");

    // Seed epoch-0 supervisor authority, then rotate to epoch 1.
    let protocol_version =
        meerkat_mob::machines::mob_machine::SupervisorProtocolVersion("v1".to_string());
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::ProvisionSupervisorAuthority {
            peer_id: PeerId("sup-epoch0".to_string()),
            signing_key: PeerSigningKey::from([1u8; 32]),
            epoch: 0,
            protocol_version: protocol_version.clone(),
        },
    )
    .expect("provision supervisor authority");
    let operation_id = "operator-grants-survive-rotation".to_string();
    let next_peer_id = PeerId("sup-epoch1".to_string());
    let next_signing_key = PeerSigningKey::from([2u8; 32]);
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RecordSupervisorPendingRotation {
            current_peer_id: PeerId("sup-epoch0".to_string()),
            current_epoch: 0,
            current_protocol_version: protocol_version.clone(),
            operation_id: operation_id.clone(),
            pending_peer_id: next_peer_id.clone(),
            pending_signing_key: next_signing_key,
            pending_epoch: 1,
            pending_protocol_version: protocol_version.clone(),
            accepted_peer_ids: BTreeSet::new(),
            active_peer_ids: BTreeSet::new(),
            member_target_names: BTreeMap::new(),
            member_target_addresses: BTreeMap::new(),
        },
    )
    .expect("record pending supervisor rotation");
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::CommitSupervisorRotation {
            current_peer_id: PeerId("sup-epoch0".to_string()),
            current_epoch: 0,
            current_protocol_version: protocol_version.clone(),
            operation_id,
            next_peer_id,
            next_signing_key,
            next_epoch: 1,
            next_protocol_version: protocol_version,
        },
    )
    .expect("commit supervisor rotation");

    assert_eq!(
        authority.state().operator_grant_scopes.get(&principal),
        Some(&scopes),
        "rotation must not touch operator_grant_scopes"
    );
    assert_eq!(
        authority.state().operator_grant_expiries.get(&principal),
        Some(&Some(9_876_543)),
        "rotation must not touch operator_grant_expiries"
    );
}

/// T-MH2 — the compensating runtime pin for the missing 1:1 keying DSL
/// invariant (ADJ-P5-8: the invariant itself is ADJ-12-errata territory; the
/// catalog is frozen this phase): across grant / partial-revoke / full-revoke
/// / re-grant sequences, `operator_grant_scopes` and `operator_grant_expiries`
/// hold exactly the same key set at every step.
#[test]
fn grant_inputs_maintain_scope_and_expiry_key_parity_at_every_step() {
    fn assert_key_parity(state: &MobMachineState, step: &str) {
        let scope_keys: BTreeSet<_> = state.operator_grant_scopes.keys().cloned().collect();
        let expiry_keys: BTreeSet<_> = state.operator_grant_expiries.keys().cloned().collect();
        assert_eq!(
            scope_keys, expiry_keys,
            "grant maps must stay key-locked after {step}"
        );
    }

    let mut authority = MobMachineAuthority::new();
    let p1 = PrincipalId("console:p1".to_string());
    let p2 = PrincipalId("console:p2".to_string());
    assert_key_parity(authority.state(), "init");

    // Grant p1 (with expiry) and p2 (without).
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::GrantOperatorScopes {
            principal: p1.clone(),
            scopes: BTreeSet::from([ControlScope::List, ControlScope::Cancel]),
            expires_at_ms: Some(42),
        },
    )
    .expect("grant p1");
    assert_key_parity(authority.state(), "grant p1");
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::GrantOperatorScopes {
            principal: p2.clone(),
            scopes: BTreeSet::from([ControlScope::SubscribeEvents]),
            expires_at_ms: None,
        },
    )
    .expect("grant p2");
    assert_key_parity(authority.state(), "grant p2");

    // Full-replace re-grant of p1 changes the value, not the key discipline.
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::GrantOperatorScopes {
            principal: p1.clone(),
            scopes: BTreeSet::from([ControlScope::List]),
            expires_at_ms: None,
        },
    )
    .expect("re-grant p1");
    assert_key_parity(authority.state(), "re-grant p1");
    assert_eq!(
        authority.state().operator_grant_expiries.get(&p1),
        Some(&None),
        "full-replace re-grant replaces the expiry row in lockstep"
    );

    // Partial revoke keeps both rows.
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::GrantOperatorScopes {
            principal: p1.clone(),
            scopes: BTreeSet::from([ControlScope::List, ControlScope::Cancel]),
            expires_at_ms: Some(77),
        },
    )
    .expect("re-arm p1");
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RevokeOperatorScopes {
            principal: p1.clone(),
            revoked: BTreeSet::from([ControlScope::Cancel]),
            remaining: BTreeSet::from([ControlScope::List]),
        },
    )
    .expect("partial revoke p1");
    assert_key_parity(authority.state(), "partial revoke p1");

    // Full revoke removes BOTH rows.
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RevokeOperatorScopes {
            principal: p1.clone(),
            revoked: BTreeSet::from([ControlScope::List]),
            remaining: BTreeSet::new(),
        },
    )
    .expect("full revoke p1");
    assert_key_parity(authority.state(), "full revoke p1");
    assert!(!authority.state().operator_grant_scopes.contains_key(&p1));

    // Absent-grant no-op leaves parity intact.
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RevokeOperatorScopes {
            principal: p1,
            revoked: BTreeSet::new(),
            remaining: BTreeSet::new(),
        },
    )
    .expect("absent revoke no-op");
    assert_key_parity(authority.state(), "absent revoke");
    assert!(authority.state().operator_grant_scopes.contains_key(&p2));
}

// ==========================================================================
// Leg B - revival re-emits the runtime binding only on the LOCAL lane.
//
// The local half (the exact tuple re-emitted by the Bound step, and the typed
// Stale verdict for feedback without an open attempt) lives in
// `member_revival_rebinding.rs`; the placed half needs the bound-host ladder,
// so it lives here.
// ==========================================================================

#[test]
fn placed_member_revival_leaves_the_runtime_binding_to_its_member_host() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-revival");
    bind_owner_bridge(&mut authority);
    bind_host(&mut authority, &host, 1, HostCaps::FULL);
    seed_remote_member(
        &mut authority,
        "remote-revive",
        0,
        &host,
        SpawnPolicyRuntimeMode::TurnDriven,
    );

    let authorized = authority
        .apply_signal(MobMachineSignal::ClassifyMemberLiveMaterialization {
            agent_identity: identity("remote-revive"),
            observation: MemberLiveMaterializationObservationKind::DurableSnapshotPresent,
            reason: "live materialization missing at dispatch".to_string(),
        })
        .expect("a durable snapshot must authorize one revival attempt for a placed member");
    let attempt = authorized
        .effects()
        .iter()
        .find_map(|effect| match effect {
            MobMachineEffect::MemberLiveMaterializationClassified {
                verdict: MemberRevivalVerdictKind::ReviveAuthorized,
                attempt,
                ..
            } => *attempt,
            _ => None,
        })
        .expect("the placed fixture depends on the machine-owned revival authorization");

    // The open attempt is a placed member's: a local recreation completion
    // cannot bind its member-host-owned runtime.
    let before = authority.state().clone();
    authority
        .apply_signal(MobMachineSignal::ResolveRecreatedMemberSessionSucceeded {
            agent_identity: identity("remote-revive"),
            agent_runtime_id: runtime_id("remote-revive", 0),
            fence_token: FenceToken(1),
            generation: Generation(0),
            bridge_session_id: session_id("member-host-session-remote-revive"),
            attempt,
        })
        .expect_err("local recreation completion cannot bind a member-host-owned runtime");
    assert_eq!(authority.state(), &before);

    // A placed wake has no Bound step: its attempt closes Live directly.
    let resolved = authority
        .apply_signal(MobMachineSignal::ResolveMemberRevivalSucceeded {
            agent_identity: identity("remote-revive"),
            attempt,
        })
        .expect("a placed revival with an active carrier binding must resolve");
    assert!(
        !resolved
            .effects()
            .iter()
            .any(|effect| matches!(effect, MobMachineEffect::RequestRuntimeBinding { .. })),
        "the member host owns a placed member's runtime binding - the same reason \
         CommitSpawnMembershipRemote emits no binding request",
    );
    assert!(
        !authority
            .state()
            .member_wake_attempts
            .contains_key(&identity("remote-revive")),
        "a resolved placed revival still closes the machine-owned attempt",
    );
    check_multi_host_invariants(authority.state());
}

// ==========================================================================
// Internal work and external addressability
// ==========================================================================

fn submit_work(identity_name: &str, origin: WorkOrigin) -> MobMachineInput {
    MobMachineInput::SubmitWork {
        agent_identity: identity(identity_name),
        agent_runtime_id: runtime_id(identity_name, 0),
        fence_token: FenceToken(1),
        expected_session_id: None,
        work_id: WorkId::from(format!("{identity_name}-{origin:?}")),
        origin,
        content_attribution: WorkContentAttribution::Conversational,
    }
}

fn submit_work_rejection(
    authority: &mut MobMachineAuthority,
    identity_name: &str,
    origin: WorkOrigin,
) -> SubmitWorkRejectReasonKind {
    let resolved = MobMachineMutator::apply(
        authority,
        MobMachineInput::ResolveSubmitWorkRejection {
            agent_identity: identity(identity_name),
            agent_runtime_id: runtime_id(identity_name, 0),
            fence_token: FenceToken(1),
            expected_session_id: None,
            origin,
        },
    )
    .expect("the refused SubmitWork resolves its typed rejection");
    resolved
        .effects()
        .iter()
        .find_map(|effect| match effect {
            MobMachineEffect::SubmitWorkRejected { reason, .. } => Some(*reason),
            _ => None,
        })
        .expect("the typed rejection is emitted")
}

fn requests_ingress(transition: &meerkat_mob::machines::mob_machine::MobMachineTransition) -> bool {
    transition.effects().iter().any(|effect| {
        matches!(
            effect,
            MobMachineEffect::RequestRuntimeIngress { .. }
                | MobMachineEffect::RequestPeerRuntimeIngress { .. }
        )
    })
}

/// The trusted host's internal governed route rests on the MobMachine's own
/// origin rules. A session-bound member whose profile is not externally
/// addressable is admitted internal work (with its ingress effect) and is
/// refused external work as not externally addressable. A member with no
/// session binding and no registered peer is refused internal work too,
/// with the typed `NotExternallyAddressable` rejection and no ingress.
#[test]
fn internal_work_needs_a_session_binding_or_peer_and_never_addressability() {
    let mut authority = MobMachineAuthority::new();
    let bound = seed_local_member(
        &mut authority,
        "bound",
        0,
        SpawnPolicyRuntimeMode::TurnDriven,
    );
    authorize_spawn_profile(&mut authority, "unbound", 0, None);
    MobMachineMutator::apply(
        &mut authority,
        begin_spawn_local("unbound", 0, None, SpawnPolicyRuntimeMode::TurnDriven),
    )
    .expect("an unbound member's BeginSpawnExec is accepted");
    MobMachineMutator::apply(
        &mut authority,
        commit_membership_local("unbound", 0, None, SpawnPolicyRuntimeMode::TurnDriven),
    )
    .expect("an unbound member's CommitSpawnMembership is accepted");
    assert!(
        !authority
            .state()
            .externally_addressable_runtime_ids
            .contains(&runtime_id("bound", 0)),
        "the fixture member's profile is not externally addressable"
    );

    // External work to the session-bound, non-addressable member: refused.
    assert!(
        MobMachineMutator::apply(&mut authority, submit_work("bound", WorkOrigin::External))
            .is_err(),
        "external work needs external addressability"
    );
    assert_eq!(
        submit_work_rejection(&mut authority, "bound", WorkOrigin::External),
        SubmitWorkRejectReasonKind::NotExternallyAddressable
    );

    // Internal work to the same member: admitted, with its runtime ingress.
    let admitted =
        MobMachineMutator::apply(&mut authority, submit_work("bound", WorkOrigin::Internal))
            .expect("internal work needs no external addressability");
    assert!(admitted.effects().iter().any(|effect| matches!(
        effect,
        MobMachineEffect::RequestRuntimeIngress { session_id, origin, .. }
            if session_id == &bound && *origin == WorkOrigin::Internal
    )));

    // Internal work to the member with no session binding and no peer:
    // refused with the typed rejection and no ingress.
    if let Ok(transition) =
        MobMachineMutator::apply(&mut authority, submit_work("unbound", WorkOrigin::Internal))
    {
        assert!(
            !requests_ingress(&transition),
            "a member with no session binding and no peer gets no ingress"
        );
    }
    assert_eq!(
        submit_work_rejection(&mut authority, "unbound", WorkOrigin::Internal),
        SubmitWorkRejectReasonKind::NotExternallyAddressable
    );
    check_multi_host_invariants(authority.state());
}

// ==========================================================================
// The quiesce a placed member's host runs for the member's retirement:
// MobMachine holds where it stands, and the retiring member's trust cleanups
// require its outcome
// ==========================================================================

use meerkat_mob::machines::mob_machine::PlacedRetirementQuiesce;

/// A placed member at `generation` wired to a Live local member, with the
/// placed member's retirement started.
fn retiring_placed_member(
    placed: &str,
    local: &str,
    generation: u64,
) -> (MobMachineAuthority, WiringEdge) {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-b");
    bind_owner_bridge(&mut authority);
    bind_host(&mut authority, &host, 1, HostCaps::FULL);
    seed_remote_member(
        &mut authority,
        placed,
        generation,
        &host,
        SpawnPolicyRuntimeMode::TurnDriven,
    );
    seed_local_member(&mut authority, local, 0, SpawnPolicyRuntimeMode::TurnDriven);
    let edge = WiringEdge::new(identity(placed), identity(local));
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::WireMembers { edge: edge.clone() },
    )
    .expect("wire accepted");
    let placed_session = authority
        .state()
        .member_session_bindings
        .get(&identity(placed))
        .cloned()
        .expect("the placed member's session is bound");
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::Retire {
            mob_id: MobId("test-mob".to_string()),
            agent_runtime_id: runtime_id(placed, generation),
            agent_identity: identity(placed),
            generation: Generation(generation),
            releasing: Some(placed_session.clone()),
            session_id: Some(placed_session),
        },
    )
    .expect("the placed member's retirement starts");
    (authority, edge)
}

fn begin_placed_quiesce(placed: &str, generation: u64) -> MobMachineInput {
    MobMachineInput::BeginPlacedMemberRetirementQuiesce {
        agent_identity: identity(placed),
        agent_runtime_id: runtime_id(placed, generation),
        fence_token: FenceToken(generation + 1),
    }
}

fn resolve_placed_quiesce(
    placed: &str,
    generation: u64,
    outcome: PlacedRetirementQuiesce,
) -> MobMachineInput {
    MobMachineInput::ResolvePlacedMemberRetirementQuiesce {
        agent_identity: identity(placed),
        agent_runtime_id: runtime_id(placed, generation),
        outcome,
    }
}

/// The begin and the outcome of a retiring placed member's host quiesce.
fn quiesce_retiring_placed_member(
    authority: &mut MobMachineAuthority,
    placed: &str,
    generation: u64,
    outcome: PlacedRetirementQuiesce,
) {
    MobMachineMutator::apply(authority, begin_placed_quiesce(placed, generation))
        .expect("the quiesce of the retiring placed member begins");
    MobMachineMutator::apply(
        authority,
        resolve_placed_quiesce(placed, generation, outcome),
    )
    .expect("the outcome of the quiesce is recorded");
}

/// The cleanup of the retiring member's wiring edge: one of the arms that
/// authorize a retiring member's trust cleanups.
fn cleanup_retiring_wiring(edge: &WiringEdge, placed: &str, generation: u64) -> MobMachineInput {
    MobMachineInput::CleanupRetiringMemberWiring {
        edge: edge.clone(),
        a_identity: edge.a.clone(),
        b_identity: edge.b.clone(),
        agent_identity: identity(placed),
        agent_runtime_id: runtime_id(placed, generation),
        fence_token: FenceToken(generation + 1),
        generation: Generation(generation),
    }
}

fn placed_quiesce_standing(
    authority: &MobMachineAuthority,
    placed: &str,
    generation: u64,
) -> Option<PlacedRetirementQuiesce> {
    authority
        .state()
        .placed_retirement_quiesce
        .get(&runtime_id(placed, generation))
        .copied()
}

/// A retiring placed member's trust cleanup is refused until MobMachine
/// holds an outcome of its host's quiesce: with no entry, and with the entry
/// that only says the quiesce was requested. `Requested` is no outcome. Each
/// of the five outcomes admits the cleanup, the ones that say no host ended
/// anything included, so no outcome holds a retirement.
#[test]
fn a_retiring_placed_members_trust_cleanup_requires_the_outcome_of_its_hosts_quiesce() {
    let (mut authority, edge) = retiring_placed_member("alpha", "beta", 0);
    let refused_without_an_entry =
        MobMachineMutator::apply(&mut authority, cleanup_retiring_wiring(&edge, "alpha", 0))
            .is_err();
    MobMachineMutator::apply(&mut authority, begin_placed_quiesce("alpha", 0))
        .expect("the quiesce begins");
    let requested = placed_quiesce_standing(&authority, "alpha", 0);
    let refused_while_requested =
        MobMachineMutator::apply(&mut authority, cleanup_retiring_wiring(&edge, "alpha", 0))
            .is_err();
    let requested_is_no_outcome = MobMachineMutator::apply(
        &mut authority,
        resolve_placed_quiesce("alpha", 0, PlacedRetirementQuiesce::Requested),
    )
    .is_err();
    assert_eq!(
        (
            refused_without_an_entry,
            requested,
            refused_while_requested,
            requested_is_no_outcome,
            placed_quiesce_standing(&authority, "alpha", 0),
            authority.state().wiring_edges.contains(&edge),
        ),
        (
            true,
            Some(PlacedRetirementQuiesce::Requested),
            true,
            true,
            Some(PlacedRetirementQuiesce::Requested),
            true,
        ),
        "(the cleanup is refused with no entry, the begin marks the incarnation Requested, \
         the cleanup is refused while Requested, Requested is refused as an outcome, the entry \
         still says Requested, the edge still stands)"
    );

    for outcome in [
        PlacedRetirementQuiesce::Settled,
        PlacedRetirementQuiesce::SendsOutstanding,
        PlacedRetirementQuiesce::NotLive,
        PlacedRetirementQuiesce::HostDoesNotServe,
        PlacedRetirementQuiesce::HostUnavailable,
    ] {
        let (mut authority, edge) = retiring_placed_member("alpha", "beta", 0);
        quiesce_retiring_placed_member(&mut authority, "alpha", 0, outcome);
        let recorded = placed_quiesce_standing(&authority, "alpha", 0);
        let cleaned =
            MobMachineMutator::apply(&mut authority, cleanup_retiring_wiring(&edge, "alpha", 0))
                .is_ok();
        assert_eq!(
            (
                recorded,
                cleaned,
                authority.state().wiring_edges.contains(&edge)
            ),
            (Some(outcome), true, false),
            "(the entry holds the outcome, the cleanup is admitted, the edge is gone) for \
             {outcome:?}"
        );
    }
}

/// A retirement that is taken up again asks for the quiesce again: the begin
/// marks the incarnation Requested over the outcome of the earlier drive,
/// and the cleanup is refused again until the new outcome is recorded. An
/// outcome is recorded once for each request: a second one has no arm.
#[test]
fn a_retirement_taken_up_again_marks_the_quiesce_requested_again() {
    let (mut authority, edge) = retiring_placed_member("alpha", "beta", 0);
    quiesce_retiring_placed_member(
        &mut authority,
        "alpha",
        0,
        PlacedRetirementQuiesce::HostUnavailable,
    );
    MobMachineMutator::apply(&mut authority, begin_placed_quiesce("alpha", 0))
        .expect("the quiesce begins again");
    let requested_again = placed_quiesce_standing(&authority, "alpha", 0);
    let refused_again =
        MobMachineMutator::apply(&mut authority, cleanup_retiring_wiring(&edge, "alpha", 0))
            .is_err();
    MobMachineMutator::apply(
        &mut authority,
        resolve_placed_quiesce("alpha", 0, PlacedRetirementQuiesce::Settled),
    )
    .expect("the second outcome is recorded");
    let a_second_outcome_is_refused = MobMachineMutator::apply(
        &mut authority,
        resolve_placed_quiesce("alpha", 0, PlacedRetirementQuiesce::NotLive),
    )
    .is_err();
    let cleaned =
        MobMachineMutator::apply(&mut authority, cleanup_retiring_wiring(&edge, "alpha", 0))
            .is_ok();
    assert_eq!(
        (
            requested_again,
            refused_again,
            a_second_outcome_is_refused,
            placed_quiesce_standing(&authority, "alpha", 0),
            cleaned,
        ),
        (
            Some(PlacedRetirementQuiesce::Requested),
            true,
            true,
            Some(PlacedRetirementQuiesce::Settled),
            true,
        ),
        "(the begin of the second drive marks Requested, the cleanup is refused again, a \
         second outcome for one request is refused, the entry holds the second drive's \
         outcome, the cleanup is admitted)"
    );
}

/// The entry is the incarnation's: an outcome recorded for another
/// incarnation of the same identity does not answer for the retiring one.
/// The state holds `Settled` under another generation of the identity while
/// its generation 0 is retiring with no entry of its own: the cleanup that
/// names generation 0 is refused until generation 0's own quiesce has an
/// outcome, and the other incarnation's entry is left as it is.
#[test]
fn an_outcome_recorded_for_another_incarnation_does_not_answer_for_the_retiring_one() {
    let (authority, edge) = retiring_placed_member("alpha", "beta", 0);
    let mut state: MobMachineState = authority.state().clone();
    state
        .placed_retirement_quiesce
        .insert(runtime_id("alpha", 1), PlacedRetirementQuiesce::Settled);
    let mut authority = MobMachineAuthority::recover_from_state(state)
        .expect("a state with an entry of another incarnation recovers");
    let refused =
        MobMachineMutator::apply(&mut authority, cleanup_retiring_wiring(&edge, "alpha", 0))
            .is_err();
    quiesce_retiring_placed_member(&mut authority, "alpha", 0, PlacedRetirementQuiesce::NotLive);
    let cleaned =
        MobMachineMutator::apply(&mut authority, cleanup_retiring_wiring(&edge, "alpha", 0))
            .is_ok();
    assert_eq!(
        (
            refused,
            placed_quiesce_standing(&authority, "alpha", 1),
            placed_quiesce_standing(&authority, "alpha", 0),
            cleaned,
        ),
        (
            true,
            Some(PlacedRetirementQuiesce::Settled),
            Some(PlacedRetirementQuiesce::NotLive),
            true,
        ),
        "(the cleanup of generation 0 is refused on the other incarnation's outcome, that \
         entry stands, generation 0 has its own outcome, the cleanup is then admitted)"
    );
}

/// A member this controller's own runtime holds is marked for no quiesce
/// (the begin has no arm for it) and its trust cleanup needs none.
#[test]
fn a_local_members_retirement_marks_no_quiesce_and_its_cleanup_needs_none() {
    let mut authority = placed_and_local_members("alpha", "beta");
    let edge = WiringEdge::new(identity("alpha"), identity("beta"));
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::WireMembers { edge: edge.clone() },
    )
    .expect("wire accepted");
    let local_session = authority
        .state()
        .member_session_bindings
        .get(&identity("beta"))
        .cloned();
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::Retire {
            mob_id: MobId("test-mob".to_string()),
            agent_runtime_id: runtime_id("beta", 0),
            agent_identity: identity("beta"),
            generation: Generation(0),
            releasing: local_session.clone(),
            session_id: local_session,
        },
    )
    .expect("the local member's retirement starts");
    let begin_refused =
        MobMachineMutator::apply(&mut authority, begin_placed_quiesce("beta", 0)).is_err();
    let cleaned =
        MobMachineMutator::apply(&mut authority, cleanup_retiring_wiring(&edge, "beta", 0)).is_ok();
    assert_eq!(
        (
            begin_refused,
            authority.state().placed_retirement_quiesce.is_empty(),
            cleaned,
        ),
        (true, true, true),
        "(the begin is refused for a member that is not host-owned, no entry exists, the \
         local member's cleanup is admitted without one)"
    );
}

// ==========================================================================
// Every arm that reads the quiesce's outcome, refused and admitted
// ==========================================================================

use meerkat_mob::machines::mob_machine::{ExternalPeerEdge, ExternalPeerEndpoint, ExternalPeerKey};

/// Two placed members (`alpha`, `gamma`) and two local members with a
/// published endpoint (`beta`, `delta`), all at generation 0. Wired:
/// alpha-beta and alpha-gamma. `alpha` also holds an external peer edge and
/// one retained prior endpoint. `delta` is wired to nobody.
struct QuiesceArms {
    authority: MobMachineAuthority,
    host: HostId,
    local_edge: WiringEdge,
    placed_edge: WiringEdge,
    unwired_edge: WiringEdge,
    external_key: ExternalPeerKey,
    external_edge: ExternalPeerEdge,
    prior_endpoint: MemberPeerEndpoint,
}

fn quiesce_arms() -> QuiesceArms {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-b");
    bind_owner_bridge(&mut authority);
    bind_host(&mut authority, &host, 1, HostCaps::FULL);
    for placed in ["alpha", "gamma"] {
        seed_remote_member(
            &mut authority,
            placed,
            0,
            &host,
            SpawnPolicyRuntimeMode::TurnDriven,
        );
    }
    for local in ["beta", "delta"] {
        seed_local_member(&mut authority, local, 0, SpawnPolicyRuntimeMode::TurnDriven);
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RegisterMemberPeer {
                agent_identity: identity(local),
                agent_runtime_id: runtime_id(local, 0),
                generation: Generation(0),
                fence_token: FenceToken(1),
                peer_endpoint: member_endpoint(local, 5),
            },
        )
        .expect("the local member's endpoint is published");
    }
    let local_edge = WiringEdge::new(identity("alpha"), identity("beta"));
    let placed_edge = WiringEdge::new(identity("alpha"), identity("gamma"));
    let unwired_edge = WiringEdge::new(identity("alpha"), identity("delta"));
    for edge in [&local_edge, &placed_edge] {
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::WireMembers { edge: edge.clone() },
        )
        .expect("wire accepted");
    }
    let external_edge = ExternalPeerEdge::new(
        identity("alpha"),
        ExternalPeerEndpoint {
            name: PeerName("outside".to_string()),
            peer_id: PeerId("outside-peer".to_string()),
            address: PeerAddress("https://outside.example.test".to_string()),
            signing_key: PeerSigningKey([7; 32]),
        },
    );
    let external_key = ExternalPeerKey::new(identity("alpha"), PeerName("outside".to_string()));
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::WireExternalPeer {
            key: external_key.clone(),
            edge: external_edge.clone(),
        },
    )
    .expect("the placed member's external edge is wired");
    let prior_endpoint = MemberPeerEndpoint::new(
        PeerName("alpha".to_string()),
        PeerId("peer-alpha-earlier".to_string()),
        PeerAddress("tcp://members/alpha-earlier".to_string()),
        PeerSigningKey([2; 32]),
    );
    let mut state: MobMachineState = authority.state().clone();
    state
        .member_prior_peer_endpoints
        .entry(identity("alpha"))
        .or_default()
        .insert(prior_endpoint.clone());
    let authority = MobMachineAuthority::recover_from_state(state)
        .expect("a state with a retained prior endpoint recovers");
    QuiesceArms {
        authority,
        host,
        local_edge,
        placed_edge,
        unwired_edge,
        external_key,
        external_edge,
        prior_endpoint,
    }
}

/// Start the retirement of the placed member `placed` (generation 0).
fn start_placed_retirement(authority: &mut MobMachineAuthority, placed: &str) {
    let session = authority
        .state()
        .member_session_bindings
        .get(&identity(placed))
        .cloned()
        .expect("the placed member's session is bound");
    MobMachineMutator::apply(
        authority,
        MobMachineInput::Retire {
            mob_id: MobId("test-mob".to_string()),
            agent_runtime_id: runtime_id(placed, 0),
            agent_identity: identity(placed),
            generation: Generation(0),
            releasing: Some(session.clone()),
            session_id: Some(session),
        },
    )
    .expect("the placed member's retirement starts");
}

/// Whether `input` is admitted by a copy of the machine recovered from
/// `authority`'s state. The authority itself takes no step.
fn admitted_on_a_copy(authority: &MobMachineAuthority, input: &MobMachineInput) -> bool {
    let mut copy = MobMachineAuthority::recover_from_state(authority.state().clone())
        .expect("the state recovers");
    MobMachineMutator::apply(&mut copy, input.clone()).is_ok()
}

/// The states one retiring placed member (`alpha`) passes through: its
/// retirement started with no entry, the quiesce requested, the quiesce
/// resolved. Returns whether `input` is admitted in each.
fn admitted_through_alphas_quiesce(
    mut authority: MobMachineAuthority,
    input: &MobMachineInput,
) -> (bool, bool, bool) {
    start_placed_retirement(&mut authority, "alpha");
    let no_entry = admitted_on_a_copy(&authority, input);
    MobMachineMutator::apply(&mut authority, begin_placed_quiesce("alpha", 0))
        .expect("the quiesce begins");
    let requested = admitted_on_a_copy(&authority, input);
    MobMachineMutator::apply(
        &mut authority,
        resolve_placed_quiesce("alpha", 0, PlacedRetirementQuiesce::Settled),
    )
    .expect("the outcome is recorded");
    let resolved = admitted_on_a_copy(&authority, input);
    (no_entry, requested, resolved)
}

/// THE ARMS OF A RETIRING MEMBER'S OWN TRUST CLEANUPS, ONE BY ONE. Each of
/// the five that the cleanup of a wired edge does not reach is refused for
/// a retiring placed member with no entry and with the entry `Requested`,
/// and admitted once the quiesce has an outcome.
#[test]
fn each_trust_cleanup_arm_of_a_retiring_placed_member_requires_the_quiesces_outcome() {
    let arms = quiesce_arms();
    let alpha = identity("alpha");
    let inputs: Vec<(&str, MobMachineInput)> = vec![
        (
            "CleanupRetiringMemberWiring on an edge that is absent",
            MobMachineInput::CleanupRetiringMemberWiring {
                edge: arms.unwired_edge.clone(),
                a_identity: arms.unwired_edge.a.clone(),
                b_identity: arms.unwired_edge.b.clone(),
                agent_identity: alpha.clone(),
                agent_runtime_id: runtime_id("alpha", 0),
                fence_token: FenceToken(1),
                generation: Generation(0),
            },
        ),
        (
            // The retiring member's own overlay: the overlay of a surviving
            // recipient is asked only where a respawn keeps the topology.
            "AuthorizeRetiringMemberPeerOverlayCleanup",
            MobMachineInput::AuthorizeRetiringMemberPeerOverlayCleanup {
                recipient_identity: alpha.clone(),
                expected_recipient_endpoint: member_endpoint("alpha", 3),
                retiring_identity: alpha.clone(),
                retiring_runtime_id: runtime_id("alpha", 0),
                fence_token: FenceToken(1),
                generation: Generation(0),
            },
        ),
        (
            "AuthorizeRetiringMemberTrustCleanupObserved",
            MobMachineInput::AuthorizeRetiringMemberTrustCleanupObserved {
                edge: arms.local_edge.clone(),
                a_identity: arms.local_edge.a.clone(),
                a_peer_id: PeerId("peer-alpha".to_string()),
                b_identity: arms.local_edge.b.clone(),
                b_peer_id: PeerId("peer-beta".to_string()),
                agent_identity: alpha.clone(),
                agent_runtime_id: runtime_id("alpha", 0),
                fence_token: FenceToken(1),
                generation: Generation(0),
            },
        ),
        (
            "CleanupRetiringExternalPeer",
            MobMachineInput::CleanupRetiringExternalPeer {
                key: arms.external_key.clone(),
                edge: arms.external_edge.clone(),
                agent_identity: alpha.clone(),
                agent_runtime_id: runtime_id("alpha", 0),
                fence_token: FenceToken(1),
                generation: Generation(0),
            },
        ),
        (
            "CleanupRetiringExternalPeerObservedAbsent",
            MobMachineInput::CleanupRetiringExternalPeerObservedAbsent {
                key: arms.external_key.clone(),
                edge: arms.external_edge.clone(),
                agent_identity: alpha,
                agent_runtime_id: runtime_id("alpha", 0),
                fence_token: FenceToken(1),
                generation: Generation(0),
            },
        ),
    ];
    for (arm, input) in inputs {
        let authority = MobMachineAuthority::recover_from_state(arms.authority.state().clone())
            .expect("the state recovers");
        assert_eq!(
            admitted_through_alphas_quiesce(authority, &input),
            (false, false, true),
            "{arm}: (admitted with no entry, with the entry Requested, with an outcome)"
        );
    }
}

/// The inputs of the arms that unwire a member edge or prepare its
/// unwiring, for one edge of `alpha`.
fn edge_unwiring_inputs(
    arms: &QuiesceArms,
    edge: &WiringEdge,
) -> Vec<(&'static str, MobMachineInput)> {
    vec![
        (
            "UnwireMembers",
            MobMachineInput::UnwireMembers { edge: edge.clone() },
        ),
        (
            "AuthorizeMemberTrustUnwiring",
            MobMachineInput::AuthorizeMemberTrustUnwiring {
                edge: edge.clone(),
                a_identity: edge.a.clone(),
                b_identity: edge.b.clone(),
            },
        ),
        (
            "AuthorizeMemberTrustCleanup",
            MobMachineInput::AuthorizeMemberTrustCleanup {
                edge: edge.clone(),
                a_identity: edge.a.clone(),
                b_identity: edge.b.clone(),
            },
        ),
        (
            "AuthorizeMemberEndpointMigrationTrustCleanup",
            MobMachineInput::AuthorizeMemberEndpointMigrationTrustCleanup {
                edge: edge.clone(),
                agent_identity: identity("alpha"),
                agent_runtime_id: runtime_id("alpha", 0),
                retained_peer_endpoint: arms.prior_endpoint.clone(),
            },
        ),
        (
            "AuthorizeRouteRemovalBeforeUnwire",
            MobMachineInput::AuthorizeRouteRemovalBeforeUnwire {
                obligation: RouteInstallObligation {
                    edge: edge.clone(),
                    host: arms.host.clone(),
                    kind: RouteObligationKind::Remove,
                },
            },
        ),
    ]
}

/// THE ARMS THAT UNWIRE AN EDGE WAIT FOR A RETIRING PLACED ENDPOINT'S
/// OUTCOME. With one retiring placed endpoint (`alpha`, wired to the local
/// `beta`) each arm is refused with no entry and with the entry `Requested`,
/// and admitted once the quiesce has an outcome. The external route removal
/// has one placed endpoint by its nature and behaves the same.
#[test]
fn each_edge_unwiring_arm_waits_for_a_retiring_placed_endpoints_outcome() {
    let arms = quiesce_arms();
    let mut inputs = edge_unwiring_inputs(&arms, &arms.local_edge);
    inputs.push((
        "AuthorizeExternalRouteRemovalBeforeUnwire",
        MobMachineInput::AuthorizeExternalRouteRemovalBeforeUnwire {
            obligation: meerkat_mob::machines::mob_machine::ExternalRouteObligation {
                edge: arms.external_edge.clone(),
                host: arms.host.clone(),
                kind: RouteObligationKind::Remove,
            },
        },
    ));
    for (arm, input) in inputs {
        let authority = MobMachineAuthority::recover_from_state(arms.authority.state().clone())
            .expect("the state recovers");
        assert_eq!(
            admitted_through_alphas_quiesce(authority, &input),
            (false, false, true),
            "{arm}: (admitted with no entry, with the entry Requested, with an outcome)"
        );
    }
}

/// AN EDGE BETWEEN TWO RETIRING MEMBERS WAITS FOR NO OUTCOME. A destroy and
/// a retirement batch mark every member retiring at once, local ones
/// included, and the peer whose trust of a retiring placed member is taken
/// away is then leaving itself. With `alpha` retiring and no outcome, each
/// arm is admitted for its edge to `gamma` once `gamma` is retiring too
/// (placed, no outcome either) and for its edge to `beta` once `beta` is
/// retiring too (local).
#[test]
fn an_edge_between_two_retiring_members_is_unwired_without_an_outcome() {
    let arms = quiesce_arms();
    for (peer, edge) in [("gamma", &arms.placed_edge), ("beta", &arms.local_edge)] {
        for (arm, input) in edge_unwiring_inputs(&arms, edge) {
            let mut authority =
                MobMachineAuthority::recover_from_state(arms.authority.state().clone())
                    .expect("the state recovers");
            start_placed_retirement(&mut authority, "alpha");
            let peer_stays = admitted_on_a_copy(&authority, &input);
            let peer_session = authority
                .state()
                .member_session_bindings
                .get(&identity(peer))
                .cloned();
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::Retire {
                    mob_id: MobId("test-mob".to_string()),
                    agent_runtime_id: runtime_id(peer, 0),
                    agent_identity: identity(peer),
                    generation: Generation(0),
                    releasing: peer_session.clone(),
                    session_id: peer_session,
                },
            )
            .expect("the peer's retirement starts");
            let peer_retiring = admitted_on_a_copy(&authority, &input);
            assert_eq!(
                (
                    peer_stays,
                    peer_retiring,
                    authority.state().placed_retirement_quiesce.is_empty(),
                ),
                (false, true, true),
                "{arm}, peer {peer}: (admitted while the peer stays, once the peer is \
                 retiring too, no entry anywhere)"
            );
        }
    }
}

/// AN EDGE WITH NO RETIRING PLACED ENDPOINT IS UNWIRED AS BEFORE. Nobody is
/// retiring, and then only the local `beta` is: the unwire, its trust
/// authorization and the route removal of the alpha-beta edge are admitted
/// with no entry anywhere.
#[test]
fn an_edge_with_no_retiring_placed_endpoint_needs_no_outcome() {
    let arms = quiesce_arms();
    let inputs: Vec<(&str, MobMachineInput)> = edge_unwiring_inputs(&arms, &arms.local_edge)
        .into_iter()
        .filter(|(arm, _)| *arm != "AuthorizeMemberEndpointMigrationTrustCleanup")
        .collect();
    for (arm, input) in inputs {
        let mut authority = MobMachineAuthority::recover_from_state(arms.authority.state().clone())
            .expect("the state recovers");
        let nobody_retiring = admitted_on_a_copy(&authority, &input);
        let local_session = authority
            .state()
            .member_session_bindings
            .get(&identity("beta"))
            .cloned();
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::Retire {
                mob_id: MobId("test-mob".to_string()),
                agent_runtime_id: runtime_id("beta", 0),
                agent_identity: identity("beta"),
                generation: Generation(0),
                releasing: local_session.clone(),
                session_id: local_session,
            },
        )
        .expect("the local member's retirement starts");
        let local_retiring = admitted_on_a_copy(&authority, &input);
        assert_eq!(
            (
                nobody_retiring,
                local_retiring,
                authority.state().placed_retirement_quiesce.is_empty(),
            ),
            (true, true, true),
            "{arm}: (admitted with nobody retiring, with the local endpoint retiring, no entry)"
        );
    }
}

/// THE STOPPED PHASE'S ARMS WAIT FOR THE OUTCOME TOO. A stopped mob holds
/// the placed `alpha` retiring (the state is recovered in that phase: a stop
/// has guards of its own that this fixture does not drive): the unwiring
/// authorization and the trust cleanup authorization of its edge to the
/// local `beta`, which stays, are refused with no entry and admitted once
/// the quiesce has an outcome.
#[test]
fn the_stopped_phases_edge_authorizations_wait_for_a_retiring_placed_endpoints_outcome() {
    let arms = quiesce_arms();
    let mut authority = MobMachineAuthority::recover_from_state(arms.authority.state().clone())
        .expect("the state recovers");
    start_placed_retirement(&mut authority, "alpha");
    let mut stopped: MobMachineState = authority.state().clone();
    // What a stop commits beside the phase: the member run starts are held
    // (the Stopped phase's invariant) and no coordinator is bound.
    stopped.lifecycle_phase = MobPhase::Stopped;
    stopped.member_run_starts_held = true;
    stopped.coordinator_bound = false;
    let authority = MobMachineAuthority::recover_from_state(stopped)
        .expect("the stopped state with a retiring placed member recovers");
    assert_eq!(authority.state().lifecycle_phase, MobPhase::Stopped);
    let edge = &arms.local_edge;
    let inputs = [
        (
            "AuthorizeMemberTrustUnwiring",
            MobMachineInput::AuthorizeMemberTrustUnwiring {
                edge: edge.clone(),
                a_identity: edge.a.clone(),
                b_identity: edge.b.clone(),
            },
        ),
        (
            "AuthorizeMemberTrustCleanup",
            MobMachineInput::AuthorizeMemberTrustCleanup {
                edge: edge.clone(),
                a_identity: edge.a.clone(),
                b_identity: edge.b.clone(),
            },
        ),
    ];
    for (arm, input) in inputs {
        let no_entry = admitted_on_a_copy(&authority, &input);
        let mut resolved = MobMachineAuthority::recover_from_state(authority.state().clone())
            .expect("the state recovers");
        MobMachineMutator::apply(&mut resolved, begin_placed_quiesce("alpha", 0))
            .expect("the quiesce begins in the stopped phase");
        let requested = admitted_on_a_copy(&resolved, &input);
        MobMachineMutator::apply(
            &mut resolved,
            resolve_placed_quiesce("alpha", 0, PlacedRetirementQuiesce::Settled),
        )
        .expect("the outcome is recorded in the stopped phase");
        assert_eq!(
            (
                no_entry,
                requested,
                admitted_on_a_copy(&resolved, &input),
                resolved.state().lifecycle_phase,
            ),
            (false, false, true, MobPhase::Stopped),
            "{arm}: (admitted with no entry, with the entry Requested, with an outcome, the phase)"
        );
    }
}

// ---------------------------------------------------------------------------
// Member work orders as a declared host capability
// ---------------------------------------------------------------------------

/// `input` with the host's member work orders declaration set.
fn declaring_member_work_orders(mut input: MobMachineInput, declared: bool) -> MobMachineInput {
    match &mut input {
        MobMachineInput::CommitHostBind {
            member_work_orders, ..
        }
        | MobMachineInput::HostRebound {
            member_work_orders, ..
        }
        | MobMachineInput::RefreshHostCapabilities {
            member_work_orders, ..
        } => *member_work_orders = declared,
        other => panic!("not a host capability input: {other:?}"),
    }
    input
}

/// Bind `host` at binding generation 1 with its declaration as given.
fn bind_host_declaring_member_work_orders(
    authority: &mut MobMachineAuthority,
    host: &HostId,
    declared: bool,
) {
    MobMachineMutator::apply(
        authority,
        MobMachineInput::BeginHostBind {
            host_id: host.clone(),
            expected_endpoint: PeerAddress(format!("tcp://hosts/{}", host.0)),
            binding_generation: 1,
        },
    )
    .expect("BeginHostBind must open the bind window");
    MobMachineMutator::apply(
        authority,
        declaring_member_work_orders(commit_host_bind_input(host, 1, HostCaps::FULL), declared),
    )
    .expect("CommitHostBind must commit the requested bind");
}

/// Seed a fully committed placed member whose spawn required member work
/// orders (the host must be bound and declare them, the owner bridge
/// anchored).
fn seed_remote_member_requiring_work_orders(
    authority: &mut MobMachineAuthority,
    identity_name: &str,
    host: &HostId,
) {
    let resolved = resolved_spec_digest(identity_name, 0);
    authorize_spawn_profile(authority, identity_name, 0, Some(resolved.clone()));
    let mut begin = begin_spawn_remote(identity_name, 0, host, SpawnPolicyRuntimeMode::TurnDriven);
    let MobMachineInput::BeginSpawnExec {
        member_work_orders_required,
        ..
    } = &mut begin
    else {
        panic!("begin_spawn_remote builds a spawn opener");
    };
    *member_work_orders_required = true;
    MobMachineMutator::apply(authority, begin)
        .expect("a placed spawn that requires member work orders opens on a declaring host");
    let ack_session = session_id(&format!("member-host-session-{identity_name}"));
    MobMachineMutator::apply(
        authority,
        commit_membership_remote(
            identity_name,
            0,
            &ack_session,
            Some(resolved),
            "0.7.22-test",
        ),
    )
    .expect("remote CommitSpawnMembership must commit from the ack");
    MobMachineMutator::apply(
        authority,
        MobMachineInput::CommitSpawnActivation {
            agent_identity: identity(identity_name),
        },
    )
    .expect("remote CommitSpawnActivation must settle");
}

fn recover_host_binding_declaring_member_work_orders(
    host: &HostId,
    declared: bool,
) -> MobMachineSignal {
    MobMachineSignal::RecoverHostBinding {
        host_id: host.clone(),
        pubkey: PeerSigningKey([9; 32]),
        endpoint: PeerAddress(format!("tcp://hosts/{}", host.0)),
        epoch: 1,
        binding_generation: 1,
        protocol_min: 4,
        protocol_max: 4,
        engine_version: "0.7.22-test".to_string(),
        durable_sessions: true,
        autonomous_members: true,
        hard_cancel_member: true,
        tracked_input_cancel: true,
        memory_store: true,
        mcp: true,
        resolvable_providers: BTreeSet::from(["anthropic".to_string()]),
        approval_forwarding: false,
        member_work_orders: declared,
        live_endpoint: None,
    }
}

/// A revoke removes the host's declaration with its other capabilities. The
/// member admitted under it keeps its placement, and with it the record
/// that its spawn required member work orders.
#[test]
fn revoking_a_host_removes_its_member_work_orders_declaration_and_keeps_the_members_requirement() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-b");
    bind_owner_bridge(&mut authority);
    bind_host_declaring_member_work_orders(&mut authority, &host, true);
    seed_remote_member_requiring_work_orders(&mut authority, "remote-alpha", &host);
    assert_eq!(
        authority.state().host_member_work_orders.get(&host),
        Some(&true)
    );
    assert!(
        authority
            .state()
            .placed_members_with_work_orders
            .contains(&identity("remote-alpha"))
    );

    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RevokeHost {
            host_id: host.clone(),
            binding_generation: 1,
        },
    )
    .expect("RevokeHost accepted for a tracked host");

    let state = authority.state();
    assert!(
        !state.host_member_work_orders.contains_key(&host),
        "a revoked host declares nothing"
    );
    assert_eq!(
        state.member_placement.get(&identity("remote-alpha")),
        Some(&host)
    );
    assert!(
        state
            .placed_members_with_work_orders
            .contains(&identity("remote-alpha")),
        "the requirement stays with the placement"
    );
    check_multi_host_invariants(state);
}

/// The revoke arms of a mob that does not run remove the declaration too.
#[test]
fn revoking_a_host_of_a_mob_that_does_not_run_removes_its_member_work_orders_declaration() {
    for phase in [MobPhase::Stopped, MobPhase::Completed] {
        let host = host_id("host-b");
        let mut running = MobMachineAuthority::new();
        bind_owner_bridge(&mut running);
        bind_host_declaring_member_work_orders(&mut running, &host, true);
        let mut state = running.state().clone();
        state.lifecycle_phase = phase;
        // A stopped snapshot must carry the stop admission hold.
        state.member_run_starts_held = phase == MobPhase::Stopped;
        // A completed mob revokes a host only under an admitted destroy.
        state.destroy_admitted = phase == MobPhase::Completed;
        let mut authority =
            MobMachineAuthority::recover_from_state(state).expect("valid recovery state");
        assert_eq!(
            authority.state().host_member_work_orders.get(&host),
            Some(&true),
            "phase {phase:?}"
        );

        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RevokeHost {
                host_id: host.clone(),
                binding_generation: 1,
            },
        )
        .unwrap_or_else(|error| panic!("phase {phase:?}: RevokeHost refused: {error}"));

        assert!(
            !authority
                .state()
                .host_member_work_orders
                .contains_key(&host),
            "phase {phase:?}: a revoked host declares nothing"
        );
        assert_eq!(authority.state().lifecycle_phase, phase);
    }
}

/// A host bound again after a revoke, while the member admitted under its
/// declaration is still placed there, must declare member work orders
/// again: the replacement commit that drops the declaration is refused and
/// changes nothing, and the one that keeps it restores the binding.
#[test]
fn a_replacement_bind_must_keep_the_declaration_a_placed_member_was_admitted_under() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-b");
    bind_owner_bridge(&mut authority);
    bind_host_declaring_member_work_orders(&mut authority, &host, true);
    seed_remote_member_requiring_work_orders(&mut authority, "remote-alpha", &host);
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::RevokeHost {
            host_id: host.clone(),
            binding_generation: 1,
        },
    )
    .expect("the host revokes while the placement is retained");
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::BeginHostBind {
            host_id: host.clone(),
            expected_endpoint: PeerAddress(format!("tcp://hosts/{}", host.0)),
            binding_generation: 2,
        },
    )
    .expect("the replacement bind opens");

    let dropped = MobMachineMutator::apply(
        &mut authority,
        declaring_member_work_orders(
            commit_host_bind_input_at_generation(&host, 1, 2, HostCaps::FULL),
            false,
        ),
    );
    assert!(
        dropped.is_err(),
        "a replacement bind may not drop the declaration a placed member was admitted under"
    );
    let state = authority.state();
    assert!(
        !state.mob_hosts.contains(&host) && !state.host_bind_phase.contains_key(&host),
        "the refused commit binds nothing"
    );
    assert!(
        state.replacement_host_bind_endpoints.contains_key(&host),
        "the replacement request stays open for a commit that keeps the declaration"
    );
    assert!(!state.host_member_work_orders.contains_key(&host));
    assert!(
        state
            .placed_members_with_work_orders
            .contains(&identity("remote-alpha"))
    );

    MobMachineMutator::apply(
        &mut authority,
        declaring_member_work_orders(
            commit_host_bind_input_at_generation(&host, 1, 2, HostCaps::FULL),
            true,
        ),
    )
    .expect("the replacement bind that keeps the declaration commits");
    let state = authority.state();
    assert_eq!(
        state.host_bind_phase.get(&host),
        Some(&HostBindPhase::Bound)
    );
    assert_eq!(state.host_member_work_orders.get(&host), Some(&true));
    check_multi_host_invariants(state);
}

/// Recovery of a committed placed spawn restores whether the spawn required
/// member work orders, from the signal's own member.
#[test]
fn recovery_of_a_committed_placed_spawn_restores_whether_it_required_member_work_orders() {
    for required in [true, false] {
        let host = host_id("host-b");
        let mut authority = MobMachineAuthority::new();
        authority
            .apply_signal(MobMachineSignal::RecoverOwnerBridgeSession {
                bridge_session_id: session_id("owner-bridge"),
                destroy_on_owner_archive: false,
                implicit_delegation_mob: false,
            })
            .expect("the owner bridge recovers");
        authority
            .apply_signal(recover_host_binding_declaring_member_work_orders(
                &host, true,
            ))
            .expect("the host binding recovers");
        authority
            .apply_signal(MobMachineSignal::RecoverCommittedPlacedSpawn {
                spawn_id: placed_spawn_id("remote-alpha", 0),
                agent_identity: identity("remote-alpha"),
                agent_runtime_id: runtime_id("remote-alpha", 0),
                generation: Generation(0),
                fence_token: FenceToken(1),
                host_id: host.clone(),
                host_binding_generation: 1,
                member_session_id: session_id("member-host-session-remote-alpha"),
                member_peer_endpoint: member_endpoint("remote-alpha", 3),
                profile_name: "test".to_string(),
                runtime_mode: SpawnPolicyRuntimeMode::TurnDriven,
                external_addressable: false,
                provision_operation_id: provision_operation_id("remote-alpha", 0),
                operation_owner_session_id: session_id("owner-bridge"),
                member_work_orders: required,
            })
            .unwrap_or_else(|error| panic!("required {required}: recovery refused: {error}"));

        let state = authority.state();
        assert_eq!(
            state.member_placement.get(&identity("remote-alpha")),
            Some(&host),
            "required {required}"
        );
        assert_eq!(
            state
                .placed_members_with_work_orders
                .contains(&identity("remote-alpha")),
            required,
            "the recovered member is recorded exactly when its spawn required member work orders"
        );
        assert_eq!(state.host_member_work_orders.get(&host), Some(&true));
        check_multi_host_invariants(state);
    }
}

/// A recovered host binding whose record names no declaration reads as a
/// host that declared nothing.
#[test]
fn recovery_of_a_host_binding_restores_its_member_work_orders_declaration() {
    for declared in [true, false] {
        let host = host_id("host-b");
        let mut authority = MobMachineAuthority::new();
        authority
            .apply_signal(recover_host_binding_declaring_member_work_orders(
                &host, declared,
            ))
            .expect("the host binding recovers");
        assert_eq!(
            authority.state().host_member_work_orders.get(&host),
            Some(&declared)
        );
        check_multi_host_invariants(authority.state());
    }
}

/// The typed authority refuses a placed spawn that requires member work
/// orders on a host that did not declare them, with the effect of its own,
/// and opens nothing.
#[test]
fn a_placed_spawn_that_requires_member_work_orders_is_refused_on_a_host_that_declared_nothing() {
    let mut authority = MobMachineAuthority::new();
    let host = host_id("host-b");
    bind_owner_bridge(&mut authority);
    bind_host_declaring_member_work_orders(&mut authority, &host, false);
    authorize_spawn_profile(
        &mut authority,
        "remote-alpha",
        0,
        Some(resolved_spec_digest("remote-alpha", 0)),
    );
    let mut begin =
        begin_spawn_remote("remote-alpha", 0, &host, SpawnPolicyRuntimeMode::TurnDriven);
    let MobMachineInput::BeginSpawnExec {
        member_work_orders_required,
        ..
    } = &mut begin
    else {
        panic!("begin_spawn_remote builds a spawn opener");
    };
    *member_work_orders_required = true;

    let refused = MobMachineMutator::apply(&mut authority, begin)
        .expect("a denial arm accepts the opener's input");
    assert!(
        refused.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::SpawnMemberWorkOrdersNotDeclared { agent_identity, host_id }
                if agent_identity == &identity("remote-alpha") && host_id == &host
        )),
        "the refusal names the member and the host: {:?}",
        refused.effects()
    );
    assert!(
        !refused.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::SpawnMemberAdmissionResolved { .. }
                | MobMachineEffect::RequestMemberMaterialization { .. }
        )),
        "no admission verdict and no materialization request beside it"
    );
    let state = authority.state();
    assert!(
        !state
            .member_placement
            .contains_key(&identity("remote-alpha"))
    );
    assert!(
        !state
            .placed_members_with_work_orders
            .contains(&identity("remote-alpha"))
    );
    assert!(
        !state
            .pending_placed_spawn_ids
            .contains_key(&identity("remote-alpha")),
        "the refused spawn opens no pending placed spawn"
    );
    check_multi_host_invariants(state);
}
