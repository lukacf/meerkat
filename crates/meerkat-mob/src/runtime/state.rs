use super::flow_frame_engine::FlowFrameLoopStorePlan;
use super::terminalization::{TerminalizationOutcome, TerminalizationTarget};
use super::*;
use crate::machines::mob_machine as mob_dsl;
use crate::run::{MobMachineFlowRunCommand, MobRun, flow_run};
#[cfg(target_arch = "wasm32")]
use crate::tokio;

// ---------------------------------------------------------------------------
// MobState
// ---------------------------------------------------------------------------

/// Lifecycle state of a mob. Projected from the DSL authority on demand —
/// no shadow truth (see dogma #1, #13, #17).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum MobState {
    Creating = 0,
    Running = 1,
    Stopped = 2,
    Completed = 3,
    Destroyed = 4,
}

impl MobState {
    /// Human-readable name for the state.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Creating => "Creating",
            Self::Running => "Running",
            Self::Stopped => "Stopped",
            Self::Completed => "Completed",
            Self::Destroyed => "Destroyed",
        }
    }
}

impl std::fmt::Display for MobState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

// ---------------------------------------------------------------------------
// Diagnostic snapshots (DSL-projected, shell-owned)
// ---------------------------------------------------------------------------

/// Observable snapshot of mob orchestrator-facing state.
///
/// Projected from the MobMachine DSL state plus shell-owned metadata that is
/// not tracked by the DSL authority (`topology_revision`, `supervisor_active`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MobOrchestratorSnapshot {
    pub phase: MobState,
    pub coordinator_bound: bool,
    pub pending_spawn_count: u32,
    pub active_flow_count: u32,
    pub topology_revision: u32,
    pub supervisor_active: bool,
}

impl Default for MobOrchestratorSnapshot {
    fn default() -> Self {
        Self {
            phase: MobState::Creating,
            coordinator_bound: false,
            pending_spawn_count: 0,
            active_flow_count: 0,
            topology_revision: 0,
            supervisor_active: false,
        }
    }
}

/// Observable snapshot of mob lifecycle-facing state.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MobLifecycleSnapshot {
    pub phase: MobState,
    pub active_run_count: u32,
    pub cleanup_pending: bool,
}

#[cfg(test)]
impl Default for MobLifecycleSnapshot {
    fn default() -> Self {
        Self {
            phase: MobState::Running,
            active_run_count: 0,
            cleanup_pending: false,
        }
    }
}

/// Test-only projection of the Phase 5G / T2 DSL fields. Cloned from
/// `MobMachineAuthority.state` inside the actor so the shell sees the DSL
/// authority directly (dogma #1, #13) with no shadow truth on the handle.
/// Types mirror the DSL-scoped types declared by `machines::mob_machine` —
/// they are distinct from the public `crate::ids::*` types.
#[cfg(test)]
#[derive(Debug, Clone, Default)]
pub(crate) struct MobDslT2Snapshot {
    pub destroy_admitted: bool,
    pub definition_epoch: u64,
    pub flow_authority_schema_version: u64,
    pub owner_bridge_session_id: Option<crate::machines::mob_machine::SessionId>,
    pub owner_bridge_destroy_on_archive: bool,
    pub owner_archive_cleanup_cleared: bool,
    pub implicit_delegation_mob: bool,
    pub supervisor_authority_peer_id: Option<crate::machines::mob_machine::PeerId>,
    pub supervisor_authority_signing_key: Option<crate::machines::mob_machine::PeerSigningKey>,
    pub supervisor_authority_epoch: Option<u64>,
    pub supervisor_authority_protocol_version:
        Option<crate::machines::mob_machine::SupervisorProtocolVersion>,
    pub supervisor_pending_authority_peer_id: Option<crate::machines::mob_machine::PeerId>,
    pub supervisor_pending_authority_signing_key:
        Option<crate::machines::mob_machine::PeerSigningKey>,
    pub supervisor_pending_authority_epoch: Option<u64>,
    pub supervisor_pending_authority_protocol_version:
        Option<crate::machines::mob_machine::SupervisorProtocolVersion>,
    pub supervisor_pending_authority_operation_id: Option<String>,
    pub supervisor_pending_authority_member_target_names:
        std::collections::BTreeMap<crate::machines::mob_machine::PeerId, String>,
    pub supervisor_pending_authority_member_target_addresses:
        std::collections::BTreeMap<crate::machines::mob_machine::PeerId, String>,
    pub supervisor_pending_authority_accepted_peer_ids:
        std::collections::BTreeSet<crate::machines::mob_machine::PeerId>,
    // Dogma row R044: machine-owned trust-install-before-terminality
    // obligation window for supervisor-bridge recipients.
    pub pending_recipient_trust: std::collections::BTreeSet<crate::machines::mob_machine::PeerId>,
    // Exact host-binding authority and retained revoke/replacement state.
    // These are projected from MobMachine directly so runtime parity never
    // substitutes an empty shell-side shadow for a live host generation.
    pub host_binding_generations:
        std::collections::BTreeMap<crate::machines::mob_machine::HostId, u64>,
    pub host_binding_generation_highwater:
        std::collections::BTreeMap<crate::machines::mob_machine::HostId, u64>,
    pub confirmed_host_binding_revocations:
        std::collections::BTreeSet<crate::machines::mob_machine::HostBindingGenerationTombstone>,
    pub replacement_host_bind_endpoints: std::collections::BTreeMap<
        crate::machines::mob_machine::HostId,
        crate::machines::mob_machine::PeerAddress,
    >,
    pub replacement_host_binding_generations:
        std::collections::BTreeMap<crate::machines::mob_machine::HostId, u64>,
    pub member_state_markers: std::collections::BTreeMap<
        crate::machines::mob_machine::AgentRuntimeId,
        crate::machines::mob_machine::MobMemberState,
    >,
    pub wiring_edges: std::collections::BTreeSet<crate::machines::mob_machine::WiringEdge>,
    pub external_peer_edges:
        std::collections::BTreeSet<crate::machines::mob_machine::ExternalPeerEdge>,
    pub external_peer_edges_by_key: std::collections::BTreeMap<
        crate::machines::mob_machine::ExternalPeerKey,
        crate::machines::mob_machine::ExternalPeerEdge,
    >,
    pub pending_respawn_topology:
        std::collections::BTreeSet<crate::machines::mob_machine::AgentIdentity>,
    pub abandoned_respawn_topology: std::collections::BTreeMap<
        crate::machines::mob_machine::AgentIdentity,
        crate::machines::mob_machine::Generation,
    >,
    pub identity_to_runtime: std::collections::BTreeMap<
        crate::machines::mob_machine::AgentIdentity,
        crate::machines::mob_machine::AgentRuntimeId,
    >,
    pub identity_runtime_generations: std::collections::BTreeMap<
        crate::machines::mob_machine::AgentIdentity,
        crate::machines::mob_machine::Generation,
    >,
    pub identity_runtime_fence_tokens: std::collections::BTreeMap<
        crate::machines::mob_machine::AgentIdentity,
        crate::machines::mob_machine::FenceToken,
    >,
    pub identity_generation_highwater: std::collections::BTreeMap<
        crate::machines::mob_machine::AgentIdentity,
        crate::machines::mob_machine::Generation,
    >,
    pub identity_generation_highwater_sealed: bool,
    pub member_profile_names:
        std::collections::BTreeMap<crate::machines::mob_machine::AgentIdentity, String>,
    pub member_runtime_modes: std::collections::BTreeMap<
        crate::machines::mob_machine::AgentIdentity,
        crate::machines::mob_machine::SpawnPolicyRuntimeMode,
    >,
    pub member_peer_ids: std::collections::BTreeMap<
        crate::machines::mob_machine::AgentIdentity,
        crate::machines::mob_machine::PeerId,
    >,
    pub member_peer_endpoints: std::collections::BTreeMap<
        crate::machines::mob_machine::AgentIdentity,
        crate::machines::mob_machine::MemberPeerEndpoint,
    >,
    pub member_prior_peer_endpoints: std::collections::BTreeMap<
        crate::machines::mob_machine::AgentIdentity,
        std::collections::BTreeSet<crate::machines::mob_machine::MemberPeerEndpoint>,
    >,
    pub member_restore_failures:
        std::collections::BTreeMap<crate::machines::mob_machine::AgentIdentity, String>,
    pub member_restore_failure_codes:
        std::collections::BTreeMap<crate::machines::mob_machine::AgentIdentity, String>,
    // A seated member's unrestored custody: which restore, and the cause its
    // last attempt met.
    pub member_custody_unrestored: std::collections::BTreeMap<
        crate::machines::mob_machine::AgentIdentity,
        crate::machines::mob_machine::MemberCustodyRestoreKind,
    >,
    pub member_custody_unrestored_causes: std::collections::BTreeMap<
        crate::machines::mob_machine::AgentIdentity,
        crate::machines::mob_machine::MemberCustodyCauseKind,
    >,
    pub runtime_retire_refusal_codes:
        std::collections::BTreeMap<crate::machines::mob_machine::AgentRuntimeId, String>,
    pub runtime_retire_refusal_reasons:
        std::collections::BTreeMap<crate::machines::mob_machine::AgentRuntimeId, String>,
    pub runtime_retire_pending_sessions: std::collections::BTreeMap<
        crate::machines::mob_machine::AgentRuntimeId,
        crate::machines::mob_machine::SessionId,
    >,
    pub remote_runtime_retired_ids:
        std::collections::BTreeSet<crate::machines::mob_machine::AgentRuntimeId>,
    pub remote_supervisor_revoked_ids:
        std::collections::BTreeSet<crate::machines::mob_machine::AgentRuntimeId>,
    // Machine-owned member residency (Dormant, Waking, Live) and each Waking
    // member's open wake attempt.
    pub member_materialization: std::collections::BTreeMap<
        crate::machines::mob_machine::AgentIdentity,
        crate::machines::mob_machine::MemberMaterializationPhase,
    >,
    pub member_wake_attempts:
        std::collections::BTreeMap<crate::machines::mob_machine::AgentIdentity, u64>,
    pub member_kickoff_objective_ids:
        std::collections::BTreeMap<crate::machines::mob_machine::AgentIdentity, String>,
    pub objective_owner_ids:
        std::collections::BTreeMap<String, crate::machines::mob_machine::AgentIdentity>,
    pub objective_outcomes: std::collections::BTreeMap<String, String>,
    pub concluded_objective_ids: std::collections::BTreeSet<String>,
    pub member_run_open:
        std::collections::BTreeMap<crate::machines::mob_machine::AgentIdentity, bool>,
    pub member_in_flight_work:
        std::collections::BTreeMap<crate::machines::mob_machine::AgentIdentity, u64>,
    pub member_progress_tokens:
        std::collections::BTreeMap<crate::machines::mob_machine::AgentIdentity, String>,
    pub member_last_observed_at_ms:
        std::collections::BTreeMap<crate::machines::mob_machine::AgentIdentity, u64>,
    pub member_last_progress_at_ms:
        std::collections::BTreeMap<crate::machines::mob_machine::AgentIdentity, u64>,
    pub member_last_progress_event: std::collections::BTreeMap<
        crate::machines::mob_machine::AgentIdentity,
        crate::machines::mob_machine::MemberProgressEventKind,
    >,
    pub member_health_class: std::collections::BTreeMap<
        crate::machines::mob_machine::AgentIdentity,
        crate::machines::mob_machine::MemberHealthClass,
    >,
    // W3-H-1: canonical identity→bridge-session binding map, projected from
    // `MobMachineAuthority.state.member_session_bindings`. Used by the
    // runtime-parity snapshot to expose the DSL's realtime binding map to
    // integration tests.
    pub member_session_bindings: std::collections::BTreeMap<
        crate::machines::mob_machine::AgentIdentity,
        crate::machines::mob_machine::SessionId,
    >,
    // Machine-driven spawn-exec ladder phase per in-flight identity, projected
    // from `MobMachineAuthority.state.spawn_exec_phase`. Exposed so the runtime
    // parity field evaluator covers the formal `spawn_exec_phase` state field.
    pub spawn_exec_phase: std::collections::BTreeMap<
        crate::machines::mob_machine::AgentIdentity,
        crate::machines::mob_machine::SpawnExecPhase,
    >,
    pub pending_spawn_sessions: std::collections::BTreeMap<
        crate::machines::mob_machine::AgentIdentity,
        crate::machines::mob_machine::SessionId,
    >,
    pub pending_session_ingress_detach_runtime_ids:
        std::collections::BTreeSet<crate::machines::mob_machine::AgentRuntimeId>,
    pub topology_epoch: u64,
    pub spawn_policy_enabled: bool,
    pub spawn_policy_revision: u64,
    pub spawn_policy_resolution_revision:
        std::collections::BTreeMap<crate::machines::mob_machine::AgentIdentity, u64>,
    pub spawn_policy_resolution_profiles:
        std::collections::BTreeMap<crate::machines::mob_machine::AgentIdentity, String>,
    pub spawn_policy_resolution_runtime_modes: std::collections::BTreeMap<
        crate::machines::mob_machine::AgentIdentity,
        Option<crate::machines::mob_machine::SpawnPolicyRuntimeMode>,
    >,
    pub spawn_policy_resolution_absent:
        std::collections::BTreeSet<crate::machines::mob_machine::AgentIdentity>,
    pub spawn_profile_authority_profile_names:
        std::collections::BTreeMap<crate::machines::mob_machine::AgentIdentity, String>,
    pub spawn_profile_authority_models:
        std::collections::BTreeMap<crate::machines::mob_machine::AgentIdentity, String>,
    pub spawn_profile_authority_material_digests:
        std::collections::BTreeMap<crate::machines::mob_machine::AgentIdentity, String>,
    pub spawn_profile_authority_tool_config_digests:
        std::collections::BTreeMap<crate::machines::mob_machine::AgentIdentity, String>,
    pub spawn_profile_authority_skills_digests:
        std::collections::BTreeMap<crate::machines::mob_machine::AgentIdentity, String>,
    pub spawn_profile_authority_provider_params_digests:
        std::collections::BTreeMap<crate::machines::mob_machine::AgentIdentity, Option<String>>,
    pub spawn_profile_authority_output_schema_digests:
        std::collections::BTreeMap<crate::machines::mob_machine::AgentIdentity, Option<String>>,
    pub spawn_profile_authority_external_addressable:
        std::collections::BTreeMap<crate::machines::mob_machine::AgentIdentity, bool>,
    // Row #320: machine-owned orphan budget for hard flow-turn timeouts.
    pub orphan_budget: u64,
    // Row #293: machine-owned default topology policy applied to unmatched edges.
    pub topology_default_policy: crate::machines::mob_machine::PolicyDecision,
    // Row #314: machine-owned per-member external rebind capability.
    pub external_member_rebind_capability: std::collections::BTreeMap<
        crate::machines::mob_machine::AgentIdentity,
        crate::machines::mob_machine::ExternalMemberRebindCapability,
    >,
    // Row #351: machine-owned reconcile membership sets.
    pub desired_members: std::collections::BTreeSet<crate::machines::mob_machine::AgentIdentity>,
    pub members_to_spawn: std::collections::BTreeSet<crate::machines::mob_machine::AgentIdentity>,
    pub members_to_retire: std::collections::BTreeSet<crate::machines::mob_machine::AgentIdentity>,
    pub pending_placed_spawn_ids: std::collections::BTreeMap<
        crate::machines::mob_machine::AgentIdentity,
        crate::machines::mob_machine::PlacedSpawnId,
    >,
    pub pending_placed_spawn_generations: std::collections::BTreeMap<
        crate::machines::mob_machine::AgentIdentity,
        crate::machines::mob_machine::Generation,
    >,
    pub pending_placed_spawn_fence_tokens: std::collections::BTreeMap<
        crate::machines::mob_machine::AgentIdentity,
        crate::machines::mob_machine::FenceToken,
    >,
    pub pending_placed_spawn_hosts: std::collections::BTreeMap<
        crate::machines::mob_machine::AgentIdentity,
        crate::machines::mob_machine::HostId,
    >,
    pub pending_autonomous_placed_spawns:
        std::collections::BTreeSet<crate::machines::mob_machine::AgentIdentity>,
    pub pending_placed_spawn_host_binding_generations:
        std::collections::BTreeMap<crate::machines::mob_machine::AgentIdentity, u64>,
    pub pending_placed_spawn_spec_digests:
        std::collections::BTreeMap<crate::machines::mob_machine::AgentIdentity, String>,
    pub pending_placed_spawn_provision_operation_ids:
        std::collections::BTreeMap<crate::machines::mob_machine::AgentIdentity, String>,
    pub pending_placed_spawn_operation_owner_session_ids: std::collections::BTreeMap<
        crate::machines::mob_machine::AgentIdentity,
        crate::machines::mob_machine::SessionId,
    >,
    pub current_placed_spawn_ids: std::collections::BTreeMap<
        crate::machines::mob_machine::AgentIdentity,
        crate::machines::mob_machine::PlacedSpawnId,
    >,
    pub current_placed_spawn_host_binding_generations:
        std::collections::BTreeMap<crate::machines::mob_machine::AgentIdentity, u64>,
    pub current_placed_spawn_provision_operation_ids:
        std::collections::BTreeMap<crate::machines::mob_machine::AgentIdentity, String>,
    pub current_placed_spawn_operation_owner_session_ids: std::collections::BTreeMap<
        crate::machines::mob_machine::AgentIdentity,
        crate::machines::mob_machine::SessionId,
    >,
    pub pending_placed_carrier_cleanup:
        std::collections::BTreeSet<crate::machines::mob_machine::PlacedCarrierCleanupObligation>,
    pub remote_turn_dispatch_sequence: u64,
    pub committed_remote_turn_outcomes:
        std::collections::BTreeSet<crate::machines::mob_machine::RemoteTurnObligation>,
    pub resolved_remote_turn_outcomes:
        std::collections::BTreeSet<crate::machines::mob_machine::RemoteTurnObligation>,
    pub pending_placed_kickoff_outcomes:
        std::collections::BTreeSet<crate::machines::mob_machine::PlacedKickoffObligation>,
    pub resolved_placed_kickoff_outcomes:
        std::collections::BTreeSet<crate::machines::mob_machine::PlacedKickoffObligation>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct MobStartupKickoffSnapshot {
    /// Kickoffs whose one-shot completion handle has not reached a terminal.
    /// `CallbackPending` remains projected on the member but is settled here.
    pub pending_kickoff_member_ids: std::collections::BTreeSet<String>,
    pub ready_runtime_ids: std::collections::BTreeSet<String>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct MobMemberMachineProjection {
    pub runtime_id: Option<crate::machines::mob_machine::AgentRuntimeId>,
    pub state_marker: Option<crate::machines::mob_machine::MobMemberState>,
    pub live_runtime: bool,
    pub bound_session_id: Option<crate::machines::mob_machine::SessionId>,
}

/// Heap-allocated payload for `MobCommand::SubmitWork`. Boxing keeps the
/// command-channel variant width bounded by the pointer, not by the full
/// `ContentInput` + render metadata footprint.
pub(super) struct SubmitWorkPayload {
    pub runtime_id: AgentRuntimeId,
    pub fence_token: FenceToken,
    /// Member session a scope-bound submit was captured against; validated
    /// by generated SubmitWork authority (`StaleSessionBinding`).
    pub expected_session_id: Option<SessionId>,
    pub work_ref: WorkRef,
    pub content: ContentInput,
    pub origin: WorkOrigin,
    /// Optional ordinary System message authored for this exact work turn.
    /// Shell dispatch carrier only; it is not member/session configuration.
    pub system_prompt: Option<String>,
    /// Host-attached injected context riding with the work content. Shell
    /// dispatch carrier only — the MobMachine DSL admits identity facts
    /// (runtime id, fence, work id, origin), never content payloads.
    pub injected_context: Vec<ContentInput>,
    /// Host-supplied interaction identity riding with the work content.
    /// Shell dispatch carrier only (content-adjacent metadata); stamped into
    /// the turn's transcript identity at delivery so the committed transcript
    /// joins the host's live frames.
    pub interaction_id: Option<meerkat_core::interaction::InteractionId>,
    /// Durable objective causality riding with this work item.
    pub objective_id: Option<meerkat_core::interaction::ObjectiveId>,
    pub handling_mode: meerkat_core::types::HandlingMode,
    pub external_delivery_identity: Option<crate::store::MobExternalDeliveryIdentity>,
    /// Reserved by the actor after the exact SubmitWork admission probe.
    pub internal_member_intent: Option<Box<crate::store::MobExternalDeliveryIntent>>,
    /// Typed runtime/session semantics for this turn. The actor merges the
    /// WorkSpec-owned transcript identity into this carrier before dispatch.
    pub turn_metadata: Option<meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata>,
    /// Optional live event stream for this specific member turn.
    pub event_tx:
        Option<tokio::sync::mpsc::Sender<meerkat_core::EventEnvelope<meerkat_core::AgentEvent>>>,
    /// Optional committed-completion result channel for a tracked turn.
    pub completion_tx: Option<super::handle::ExactTurnCompletionSender>,
    pub bounded_result_spec: Option<super::handle::BoundedResultSpec>,
    /// Executor-bound acknowledgement for a host-requested LLM identity.
    pub llm_identity_applied_tx: Option<super::handle::MemberTurnLlmIdentityAppliedSender>,
    /// Carries the member session's canonical admission of this work's
    /// input back to the caller, sent before the delivery answers when the
    /// member's runtime admitted the input. Shell dispatch carrier only.
    pub admission_tx: Option<super::handle::MemberInputAdmissionSender>,
    /// Told, before the delivery answers, when the actor refuses this work
    /// because an autonomous member's inbox lane carries no turn context
    /// (`validate_member_turn_carriers`). Shell dispatch carrier only: a
    /// scheduled wake's submitter reads the fact here, typed, and never
    /// from the words of the refusal it is answered with.
    pub turn_context_refusal_tx: Option<super::handle::TurnContextRefusalSender>,
    pub ack_mode: crate::mob_machine::SubmitWorkAckMode,
    pub content_attribution: crate::mob_machine::WorkContentAttribution,
    /// The original requester the host authenticated for this work
    /// (`WorkSpec::with_requester`). Shell dispatch carrier only: only host
    /// human input carries it, onto the member runtime's admitted input.
    pub requester: Option<meerkat_core::PrincipalRef>,
    /// The label naming the person who sent this work, for the member's
    /// model (`WorkSpec::with_sender_label`). Shell dispatch carrier only:
    /// only host human input carries it.
    pub sender_label: Option<crate::ids::SenderLabel>,
    /// The host operator's notice mark on this work
    /// (`WorkSpec::with_operator_notice`). Shell dispatch carrier only:
    /// only host human input to a member this host serves may carry one.
    pub operator_notice: Option<meerkat_runtime::OperatorNoticeMark>,
    /// A caller-bound governed input realized for this work exactly as
    /// bound, in place of a turn built from `content`. Shell dispatch
    /// carrier only: the MobMachine admits the same identity facts as for
    /// any external work, and the member's native admission alone decides
    /// the input.
    pub governed_input: Option<Box<GovernedInputDelivery>>,
    /// A WorkGraph attention continuation realized for this work in place
    /// of a turn built from `content`. Shell dispatch carrier only: the
    /// MobMachine admits the same identity facts as for any internal work,
    /// and the member's native admission alone decides the input. It is
    /// never stored and never sent to another host.
    pub attention_continuation: Option<Box<AttentionContinuationDelivery>>,
}

/// A WorkGraph attention continuation and the channel that forwards the
/// member session's canonical admission of it back to the one who handed it
/// over.
#[derive(Debug)]
pub(super) struct AttentionContinuationDelivery {
    pub(super) input: meerkat_runtime::ContinuationInput,
    pub(super) admission_tx: oneshot::Sender<AttentionAdmission>,
}

/// Only the actor can attest that its rejection preceded the ingress
/// effect. A dropped sender is not evidence of a refusal.
#[derive(Debug)]
pub(super) enum AttentionAdmission {
    RejectedBeforeIngress,
    #[cfg(feature = "runtime-adapter")]
    Admitted(super::handle::MemberInputAdmission),
}

impl AttentionContinuationDelivery {
    pub(super) fn reject_before_ingress(delivery: Option<Box<Self>>) {
        if let Some(delivery) = delivery {
            let _ = delivery
                .admission_tx
                .send(AttentionAdmission::RejectedBeforeIngress);
        }
    }
}

/// Why a WorkGraph attention continuation is refused for a member that is
/// hosted elsewhere or has no session binding.
pub(super) const ATTENTION_CONTINUATION_NEEDS_LOCAL_SESSION: &str =
    "a WorkGraph attention continuation requires a local session-backed member";

/// Whether `input` is the hand-over of a started attention turn: its
/// overlay carries a start the attention ledger recorded, readable by this
/// build, and its idempotency key is that start's attempt key.
///
/// It is what both doors of an attention continuation (the handle's and
/// the provisioner's) require before they admit anything. The executor
/// that runs the turn keys its check before dispatch on the carried start:
/// a turn that carries one and is not on its first dispatch is not run
/// again. An attention continuation without it would reach an executor as
/// an ordinary input and could be sent again after a restart, so it is
/// refused here ([`crate::MobError::AttentionContinuationUnbound`]). The
/// key is compared too: the session takes one input per key once, and only
/// the attempt's key makes a second hand-over of the same start the same
/// input.
#[cfg(feature = "runtime-adapter")]
pub(super) fn attention_continuation_carries_its_start(
    input: &meerkat_runtime::ContinuationInput,
) -> bool {
    let Ok(Some(turn)) =
        meerkat::workgraph_attention_started_turn_from_overlay(input.turn_tool_overlay.as_ref())
    else {
        return false;
    };
    input.header.idempotency_key.as_ref().is_some_and(|key| {
        key.0 == meerkat::workgraph_attention_attempt_continuation_key(turn.attempt())
    })
}

/// A caller-bound governed input and the channel that forwards the member
/// session's canonical admission of it back to the caller.
#[derive(Debug)]
pub(super) struct GovernedInputDelivery {
    pub(super) input: meerkat_runtime::Input,
    pub(super) admission_tx: super::handle::MemberInputAdmissionSender,
    pub(super) custody: Option<super::handle::GovernedInputCustody>,
}

// ---------------------------------------------------------------------------
// MobCommand
// ---------------------------------------------------------------------------

/// Exact volatile correlation for one detached orphan-release operation.
///
/// This is mechanical in-flight state, not lifecycle truth: the host's
/// durable release receipt remains authoritative, and an actor restart drops
/// the set so the next status poll retries. The fields carry the exact
/// `ReleaseMember` idempotency authority plus the actor-local host binding
/// incarnation; the protocol forbids a different session/spec at the same
/// generation/fence tuple within one incarnation.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct HostOrphanReleaseKey {
    pub(super) host_id: mob_dsl::HostId,
    /// Volatile actor-owned binding incarnation. This is deliberately
    /// independent from the supervisor authority epoch: revoke followed by a
    /// fresh bind may reuse that epoch while targeting a different host
    /// process/route.
    pub(super) binding_incarnation: u64,
    pub(super) agent_identity: mob_dsl::AgentIdentity,
    pub(super) generation: mob_dsl::Generation,
    pub(super) fence_token: mob_dsl::FenceToken,
}

/// Internal delivery handshake for one successful member-live Open. The
/// actor retains exact cleanup custody until the handle acknowledges receipt;
/// dropping this value anywhere between the oneshot send and the public
/// method return closes the ack sender and triggers exact channel cleanup.
pub(super) struct MemberLiveOpenDelivery {
    pub(super) open: super::bridge_protocol::LiveOpenResult,
    /// For an open under a channel-scoped execution identity, the member
    /// session and the pending channel's opaque machine receipt; `None` for
    /// a stock open.
    pub(super) execution_receipt: Option<(SessionId, String)>,
    /// The handle sends a confirmation channel and waits for the actor to
    /// delete durable cleanup custody before it returns the public Open.
    pub(super) delivery_ack: oneshot::Sender<oneshot::Sender<Result<(), MobError>>>,
}

/// Commands sent from [`MobHandle`] to the [`MobActor`] for serialized processing.
pub(super) enum PlacedBehaviorCompletion {
    MemberHistory {
        result: Result<super::member_history_proxy::MemberHistoryPageDomain, MobError>,
        reply_tx:
            oneshot::Sender<Result<super::member_history_proxy::MemberHistoryPageDomain, MobError>>,
    },
    LiveClose {
        result: Result<super::bridge_protocol::LiveCloseStatus, MobError>,
        reply_tx: oneshot::Sender<Result<super::bridge_protocol::LiveCloseStatus, MobError>>,
    },
    LiveStatus {
        result: Result<super::member_live_proxy::MemberLiveStatusDomain, MobError>,
        reply_tx:
            oneshot::Sender<Result<super::member_live_proxy::MemberLiveStatusDomain, MobError>>,
    },
}

#[derive(Clone)]
pub(super) struct LifecycleAdmissionSignal {
    sender: Arc<std::sync::Mutex<Option<oneshot::Sender<()>>>>,
}

impl LifecycleAdmissionSignal {
    pub(super) fn new() -> (Self, oneshot::Receiver<()>) {
        let (sender, receiver) = oneshot::channel();
        (
            Self {
                sender: Arc::new(std::sync::Mutex::new(Some(sender))),
            },
            receiver,
        )
    }

    pub(super) fn admit(&self) {
        if let Some(sender) = self
            .sender
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            let _ = sender.send(());
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LifecycleProgressStage {
    LifecycleAuthorityAdmission,
    MemberAttachmentSessionPreparation,
    /// Metadata-only probe of the member's bound durable session.
    MemberSessionMetadataProbe,
    /// Realm-wide (once per resume) successor-session scan and match.
    MemberSuccessorSessionScan,
    MemberLiveMaterialization,
    MemberCommsReadiness,
    AutonomousRuntimeReadiness,
    DurableResumeTransition,
    /// The lift's runtime obligation scan: two store-wide reads of the
    /// runtime store before its member plan.
    #[cfg_attr(not(feature = "runtime-adapter"), allow(dead_code))]
    BootObligationScan,
    PostRebuildReadiness,
    ResumeTopologyReconciliation,
    ResumeRollback,
    ResumeOperationBindings,
    OrchestratorResumeNotification,
}

impl LifecycleProgressStage {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::LifecycleAuthorityAdmission => "lifecycle_authority_admission",
            Self::MemberAttachmentSessionPreparation => "member_attachment_session_preparation",
            Self::MemberSessionMetadataProbe => "member_session_metadata_probe",
            Self::MemberSuccessorSessionScan => "member_successor_session_scan",
            Self::MemberLiveMaterialization => "member_live_materialization",
            Self::MemberCommsReadiness => "member_comms_readiness",
            Self::AutonomousRuntimeReadiness => "autonomous_runtime_readiness",
            Self::DurableResumeTransition => "durable_resume_transition",
            Self::BootObligationScan => "boot_obligation_scan",
            Self::PostRebuildReadiness => "post_rebuild_readiness",
            Self::ResumeTopologyReconciliation => "resume_topology_reconciliation",
            Self::ResumeRollback => "resume_rollback",
            Self::ResumeOperationBindings => "resume_operation_bindings",
            Self::OrchestratorResumeNotification => "orchestrator_resume_notification",
        }
    }

    /// Host materialization owns its own completion or typed failure. Meerkat
    /// cannot classify opaque host latency as a stall without a host progress
    /// contract; doing so made ordinary cold profile builds fail resume.
    pub(super) const fn uses_host_owned_terminality(self) -> bool {
        matches!(
            self,
            Self::MemberLiveMaterialization | Self::OrchestratorResumeNotification
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LifecycleProgressObservation {
    pub(super) epoch: u64,
    pub(super) member_id: Option<AgentIdentity>,
    /// How many members a stage that owes work for a set of members still
    /// owes (`member_id` names one of them); `None` for every other stage.
    pub(super) members_owed: Option<usize>,
    pub(super) stage: LifecycleProgressStage,
    pub(super) observed_at: meerkat_core::time_compat::Instant,
}

#[derive(Clone)]
pub(super) struct LifecycleProgressSignal {
    sender: tokio::sync::watch::Sender<LifecycleProgressObservation>,
}

impl LifecycleProgressSignal {
    pub(super) fn new() -> (
        Self,
        tokio::sync::watch::Receiver<LifecycleProgressObservation>,
    ) {
        let (sender, receiver) = tokio::sync::watch::channel(LifecycleProgressObservation {
            epoch: 0,
            member_id: None,
            members_owed: None,
            stage: LifecycleProgressStage::LifecycleAuthorityAdmission,
            observed_at: meerkat_core::time_compat::Instant::now(),
        });
        (Self { sender }, receiver)
    }

    pub(super) fn awaiting_member(&self, member_id: &AgentIdentity, stage: LifecycleProgressStage) {
        let now = meerkat_core::time_compat::Instant::now();
        self.sender.send_modify(|observation| {
            observation.member_id = Some(member_id.clone());
            observation.members_owed = None;
            observation.stage = stage;
            observation.observed_at = now;
        });
        tracing::debug!(
            agent_identity = %member_id,
            stage = stage.as_str(),
            "explicit resume awaiting lifecycle work"
        );
    }

    /// [`Self::awaiting_member`] for a stage that owes work for a set of
    /// members: names one member still owed and how many are owed in all, so
    /// a stall reports the whole debt, not only one member of it.
    pub(super) fn awaiting_owed_members(
        &self,
        member_id: &AgentIdentity,
        members_owed: usize,
        stage: LifecycleProgressStage,
    ) {
        let now = meerkat_core::time_compat::Instant::now();
        self.sender.send_modify(|observation| {
            observation.member_id = Some(member_id.clone());
            observation.members_owed = Some(members_owed);
            observation.stage = stage;
            observation.observed_at = now;
        });
        tracing::debug!(
            agent_identity = %member_id,
            members_owed,
            stage = stage.as_str(),
            "explicit resume awaiting lifecycle work"
        );
    }

    pub(super) fn member_progress(&self, member_id: &AgentIdentity, stage: LifecycleProgressStage) {
        let now = meerkat_core::time_compat::Instant::now();
        let mut elapsed = meerkat_core::time_compat::Duration::ZERO;
        self.sender.send_modify(|observation| {
            elapsed = now.saturating_duration_since(observation.observed_at);
            observation.epoch = observation.epoch.wrapping_add(1);
            observation.member_id = Some(member_id.clone());
            observation.members_owed = None;
            observation.stage = stage;
            observation.observed_at = now;
        });
        tracing::debug!(
            agent_identity = %member_id,
            stage = stage.as_str(),
            elapsed_ms = elapsed.as_millis(),
            "explicit resume lifecycle work progressed"
        );
    }

    /// Progress of a unit of work that belongs to no member (`stage`): the
    /// caller's inactivity budget starts again, as after a member's
    /// progress.
    #[cfg_attr(not(feature = "runtime-adapter"), allow(dead_code))]
    pub(super) fn stage_progress(&self, stage: LifecycleProgressStage) {
        let now = meerkat_core::time_compat::Instant::now();
        let mut elapsed = meerkat_core::time_compat::Duration::ZERO;
        self.sender.send_modify(|observation| {
            elapsed = now.saturating_duration_since(observation.observed_at);
            observation.epoch = observation.epoch.wrapping_add(1);
            observation.member_id = None;
            observation.members_owed = None;
            observation.stage = stage;
            observation.observed_at = now;
        });
        tracing::debug!(
            stage = stage.as_str(),
            elapsed_ms = elapsed.as_millis(),
            "explicit resume lifecycle work progressed"
        );
    }

    pub(super) fn awaiting_stage(&self, stage: LifecycleProgressStage) {
        let now = meerkat_core::time_compat::Instant::now();
        self.sender.send_modify(|observation| {
            observation.member_id = None;
            observation.members_owed = None;
            observation.stage = stage;
            observation.observed_at = now;
        });
        tracing::debug!(
            stage = stage.as_str(),
            "explicit resume awaiting lifecycle work"
        );
    }
}

pub(super) struct MemberStatusSessionObservation {
    pub(super) output_preview: Option<String>,
    pub(super) tokens_used: u64,
    pub(super) genuinely_absent: bool,
    pub(super) execution_snapshot: Option<meerkat_core::agent::AgentExecutionSnapshot>,
    /// The runtime machine's own run phase, read when the session actor is
    /// busy and cannot answer the execution snapshot.
    pub(super) runtime_run_state: Option<super::handle::MemberRunState>,
    /// Set when the session view was not observed, so `output_preview` and
    /// `tokens_used` are not observations.
    pub(super) preview_unavailable: Option<super::handle::MemberPreviewUnavailable>,
    /// The store's refusal of the session's read, when the store refuses it
    /// now (`preview_unavailable` is then `StoreRefused`).
    pub(super) store_refusal: Option<meerkat_runtime::store::RuntimeStoreError>,
    pub(super) observed_at_ms: u64,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct MemberStatusProjectionTarget {
    pub(super) bridge_session_id: Option<SessionId>,
    pub(super) include_local_session_details: bool,
    pub(super) agent_runtime_id: Option<AgentRuntimeId>,
    pub(super) fence_token: Option<FenceToken>,
    /// MobMachine holds the member Dormant: seated and not materialized in
    /// this process, so no run of it is open here. Its progress is answered
    /// from that fact. A wake between the observation and its completion
    /// changes the target, and the observation is driven again.
    pub(super) dormant: bool,
    /// MobMachine holds the member's seat session unborn: its seat created
    /// nothing, and its first wake creates the session. There is nothing to
    /// read, and its view is an empty session's, as an eagerly created
    /// session shows before its first turn. The born row changes the
    /// target.
    pub(super) unborn_seat: bool,
}

/// Which internal-error site of the explicit resume's readiness fan-out a
/// test fails (#1500).
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResumeReadinessFaultForTest {
    BeginReadiness,
    TicketExhausted,
}

/// See [`MobCommand::shutdown_answer_class`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ShutdownAnswerClass {
    /// Sent by a caller that waits for the reply: refused typed while a
    /// Shutdown joins its work.
    CallerRequest,
    /// The result of work the actor owns: retained for the actor.
    ActorCompletion,
}

/// What a [`MobCommand::AdmitControlScope`] admission is for: chokepoint (a)
/// applies to it the lane rules the admitted operation meets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ScopeAdmissionSubject {
    /// The operation addresses the mob, or nothing the lane rules name.
    Mob,
    /// A member command addressed to this member: an agent never acts on
    /// an identity entry's member.
    Member(crate::ids::AgentIdentity),
    /// The legacy adoption of this member as an identity entry: a host
    /// verb, which an agent never runs.
    LegacyAdoption(crate::ids::AgentIdentity),
    /// The declared apply of a host's roster of identity entries: a host
    /// verb, which an agent never runs.
    DeclaredApply,
    /// A door that acts on this member's session as its host (a turn start,
    /// a system context append, a live channel's open, control or close): it
    /// reaches an identity entry, or a member whose name is reserved
    /// unreadable, only for a principal that holds `AdminHost`, and an agent
    /// never acts on an entry's member through it.
    MemberHost(crate::ids::AgentIdentity),
    /// External work for this member, asked before anything is submitted:
    /// MobMachine's SubmitWork admission of `WorkOrigin::External` answers
    /// it, as it answers an unkeyed member send.
    ExternalWork(crate::ids::AgentIdentity),
}

/// Which release of a member a [`MobCommand::ReleaseMember`] is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::runtime) enum MemberReleaseKind {
    /// A committed store-owned edit may release only the registration it
    /// observed. A wake can replace that registration on the same scope.
    BuildUpdate(Arc<meerkat_runtime::RuntimeSessionRegistrationWitness>),
    /// The member is put to rest: its live materialization is released and
    /// nothing is recorded about the owner its dispatched work reports to.
    Resting,
    /// The host releases the member from an operation owner that ended
    /// ([`super::handle::MobHandle::release_member_from_operation_owner`]):
    /// what a resting release does, and the release is recorded for the
    /// member incarnation it is aimed at.
    FromOperationOwner,
}

pub(super) enum MobCommand {
    Spawn {
        spec: Box<super::handle::SpawnMemberSpec>,
        spawn_source: super::handle::SpawnSource,
        owner_bridge_session_id: Option<SessionId>,
        ops_registry: Option<Arc<dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry>>,
        /// Hold the member at its producer hold point for the caller
        /// ([`super::handle::MobHandle::spawn_held_until`]), within the
        /// setup's bound.
        held: Option<super::held_spawn::HeldSpawnRequest>,
        reply_tx: oneshot::Sender<Result<super::handle::MemberSpawnReceipt, MobError>>,
    },
    SpawnProvisioned {
        spawn_ticket: u64,
        result: Result<super::handle::MemberSpawnReceipt, MobError>,
    },
    /// Typed completion of one off-loop local spawn preparation (#1249).
    SpawnPreparationSettled {
        ticket: u64,
        outcome: Box<super::actor::spawn_preparation::SpawnPreparationOutcome>,
    },
    /// Internal trigger (multi-host §9, W-D.2): a delivery to a PLACED
    /// member failed on the bridge, or a `HostStatus` sweep reported it
    /// unhealthy/missing. The actor feeds the raw observation to the
    /// machine's `ClassifyMemberLiveMaterialization` ladder; there is no
    /// public caller and no reply — the outcome lands in machine state
    /// (`member_materialization`/Broken) and the restore diagnostics.
    RevivePlacedMember {
        agent_identity: AgentIdentity,
        reason: String,
    },
    /// Completion of one detached periodic `HostStatus` observation.
    ///
    /// The network wait never runs on the serialized actor task. The
    /// `binding_epoch` is checked again when this command is consumed so a
    /// late response from a revoked/rebound host cannot reconcile current
    /// machine state.
    HostStatusPollCompleted {
        host_id: String,
        binding_epoch: u64,
        binding_generation: u64,
        binding_incarnation: u64,
        result: Result<super::bridge_protocol::BridgeHostStatusResponse, crate::MobError>,
    },
    /// A successful, authenticated member-events page carrying the exact
    /// member-host boot token. The actor revalidates the full residency and
    /// converges volatile route installs before acknowledging the pump, so
    /// event-pump reachability cannot race host restart recovery.
    HostRuntimeIncarnationObserved {
        expected_member: super::bridge_protocol::BridgeMemberIncarnation,
        runtime_incarnation: super::bridge_protocol::BridgeHostRuntimeIncarnation,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    /// Typed completion of one exact detached orphan release. The actor keeps
    /// the key reserved until this command is absorbed, suppressing overlap
    /// from periodic and rebind-triggered status observations.
    HostOrphanReleaseCompleted {
        key: HostOrphanReleaseKey,
        result: Result<crate::machines::mob_machine::MemberSessionDisposal, crate::MobError>,
    },
    /// Completion of a detached placed-member behavior. The actor compares
    /// the captured exact host/member incarnation immediately before sending
    /// any success to the caller, linearizing response attribution against
    /// host revoke/rebind/promotion.
    PlacedBehaviorCompleted {
        agent_identity: AgentIdentity,
        expected_member: super::bridge_protocol::BridgeMemberIncarnation,
        completion: PlacedBehaviorCompletion,
    },
    Retire {
        agent_identity: AgentIdentity,
        /// What this command may retire: the exact roster incarnation the
        /// handle observed, or one step of a scoped retire.
        target: RetireTarget,
        /// What the retire does with a stuck retirement: answer it
        /// `MemberRetirementStuck`, or re-drive it (typed re-drive
        /// transition), or re-drive it unless it is held for its host.
        redrive: RetirementRedrive,
        deadline: meerkat_core::time_compat::Instant,
        admission_tx: tokio::sync::watch::Sender<bool>,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    /// The retire of an identity whose roster lists no incarnation. The
    /// actor answers it with MobMachine's `RetireAbsent` verdict in its own
    /// step and starts nothing: the command names no incarnation, so it can
    /// retire or cancel no later incarnation of the identity.
    RetireAbsent {
        agent_identity: AgentIdentity,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    Respawn {
        agent_identity: AgentIdentity,
        initial_message: Option<ContentInput>,
        successor_spec: Option<Box<super::handle::SpawnMemberSpec>>,
        /// A same-session successor's request
        /// ([`super::handle::MobHandle::respawn_member`]): the member's next
        /// incarnation keeps its session. `None` is `respawn`, which an
        /// identity entry's member takes on its own session too.
        same_session: Option<Box<super::MemberRespawn>>,
        reply_tx: oneshot::Sender<
            Result<super::handle::MemberRespawnReceipt, super::handle::MobRespawnError>,
        >,
    },
    RetireAll {
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    /// Unified work-lane ingress: the MobMachine DSL decides work-origin
    /// legality (External vs Internal, addressability, live-runtime, phase),
    /// the shell observes the machine's `RequestRuntimeIngress` effect and
    /// dispatches the turn. There is no shell-side re-decision of origin;
    /// the `origin` field is forwarded into the DSL input verbatim.
    ///
    /// Boxed so the `ContentInput` + render/handling metadata doesn't widen
    /// the command channel's per-message stack footprint for every variant.
    SubmitWork {
        payload: Box<SubmitWorkPayload>,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    /// Terminal classification of one policy auto-spawn (#1105). Releases
    /// the work deliveries parked behind the absent member's auto-spawn.
    PolicySpawnSettled {
        agent_identity: AgentIdentity,
        result: Result<super::handle::MemberSpawnReceipt, MobError>,
    },
    /// Test-only census read of the spawn-activation custody sets (#1105).
    ///
    /// This is the exact predicate a graph-scoped lifecycle gate waits on, so
    /// a regression can observe it directly instead of inferring it from
    /// timing.
    /// Test-only census of off-loop spawn preparations and parked explicit
    /// resume custody (#1249, #1251).
    /// Test-only: begin a Stop lifecycle quiesce through the sealed actor
    /// verb, closing the lifecycle origin without failing pending spawns.
    #[cfg(test)]
    BeginStopQuiesceForTest {
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    /// Test-only: make the next explicit resume's readiness fan-out fail at
    /// one of its internal-error sites (#1500 re-hold coverage).
    #[cfg(test)]
    FailNextResumeReadinessForTest {
        fault: ResumeReadinessFaultForTest,
        reply_tx: oneshot::Sender<()>,
    },
    /// Test-only: bind every peer-only member through the same path the
    /// post-rotation adoption takes, whatever the lifecycle phase (#1500).
    #[cfg(test)]
    BindPeerOnlyMembersForTest {
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    #[cfg(test)]
    SpawnPreparationProbe {
        agent_identity: AgentIdentity,
        reply_tx: oneshot::Sender<super::actor::spawn_preparation::SpawnPreparationCensus>,
    },
    #[cfg(test)]
    SpawnActivationCustodyProbe {
        reply_tx:
            oneshot::Sender<super::actor::spawn_activation::SpawnActivationQuiescence>,
    },
    /// Test-only census of the member-status lanes: the in-flight
    /// observation map, the free observation capacity, and the underlying
    /// session-view reads still running.
    #[cfg(test)]
    MemberStatusLaneProbe {
        reply_tx: oneshot::Sender<super::actor::member_status_lane::MemberStatusLaneProbe>,
    },
    /// Typed compensation receipt for one pending-spawn cleanup anchor
    /// (#1105). The anchor stays retained until a typed success arrives.
    PendingSpawnAnchorSettled {
        spawn_ticket: u64,
        result: Result<(), MobError>,
    },
    /// Typed compensation receipt for one retained spawn cleanup (#1105).
    ///
    /// The obligation stays visible to every lifecycle gate until this ack
    /// lands; only a typed success settles it. There is no projection
    /// predicate and no timeout that can clear it.
    SpawnCleanupSettled {
        custody: Box<super::actor::spawn_activation::SpawnActivationCustody>,
        result: Result<(), MobError>,
    },
    /// Typed completion of one off-actor spawn activation stage (#1105).
    ///
    /// The worker carries the exact incarnation custody it was dispatched
    /// with; the actor re-verifies it against the live roster before
    /// committing the stage, so a late completion for a superseded
    /// incarnation is declined instead of mutating its successor.
    SpawnActivationStageSettled {
        ticket: super::actor::spawn_activation::SpawnActivationTicket,
        outcome: Box<super::actor::spawn_activation::SpawnActivationStageOutcome>,
    },
    /// Internal terminal settlement of one member-lane turn or reload. The actor
    /// releases the member's single-flight admission lane and starts the next
    /// parked delivery for that member (skipping abandoned callers). `ticket`
    /// fences a late completion from a superseded lane occupant.
    MemberTurnAdmissionSettled {
        agent_identity: AgentIdentity,
        ticket: super::actor::MemberAdmissionTicket,
    },
    /// Internal re-entry from a detached admission task that observed the
    /// member's live session materialization missing (#37). Revival needs
    /// MobMachine authority, so it runs on the actor; the detached task awaits
    /// the typed reply and then continues with runtime admission.
    ReviveMemberLiveMaterialization {
        agent_identity: AgentIdentity,
        bridge_session_id: SessionId,
        scope: super::actor::MemberLiveRevivalScope,
        reply_tx: oneshot::Sender<Result<super::actor::MemberLiveRevivalOutcome, MobError>>,
    },
    /// A wake of a seated member that a delivery needs: MobMachine's
    /// `WakeMember` verdict, then, when the wake is authorized or joined, an
    /// answer once the member is ready. Peer sends reach it through the
    /// mob's inproc wake routes; host deliveries and operators wake on the
    /// actor directly.
    WakeMember {
        agent_identity: AgentIdentity,
        cause: mob_dsl::MemberWakeCause,
        observed_missing: bool,
        input_class: mob_dsl::PeerInputClass,
        sender_waking: bool,
        reply_tx: super::actor::member_wake::MemberWakeReply,
    },
    /// Internal: the mob's wake bound for one wake attempt ended.
    MemberWakeTimedOut {
        agent_identity: AgentIdentity,
        attempt: u64,
    },
    /// Internal: the retry of a member whose boot work is still owed is due.
    RetryOwedMemberWake { agent_identity: AgentIdentity },
    /// Internal: the retry timer of a member's build preparation the host
    /// asked to retry (BuildPreparationRetry) is due.
    RetryMemberBuildPreparation { agent_identity: AgentIdentity },
    /// An owed edge repair's timer fired (the actor's own self-send).
    RepairOwedEdge {
        edge: super::actor::member_wake::MemberWiringEdge,
    },
    /// Internal: the run a member whose role move MobMachine holds had when
    /// its run starts were held on `session_id` settled (or it had none):
    /// release the member while the hold still stands there.
    ReleaseHeldMember {
        agent_identity: AgentIdentity,
        session_id: SessionId,
    },
    /// The host keeps the mob past the archive of its owner session
    /// ([`super::handle::MobHandle::clear_owner_archive_cleanup`]).
    ClearOwnerArchiveCleanup {
        reply_tx: oneshot::Sender<Result<super::handle::OwnerArchiveCleanupClear, MobError>>,
    },
    /// The host gives the mob the owner of its placed members' operations
    /// ([`super::handle::MobHandle::ensure_owner_bridge_session`]).
    EnsureOwnerBridgeSession {
        offered: SessionId,
        reply_tx: oneshot::Sender<Result<SessionId, MobError>>,
    },
    /// Release a live member's materialization, keeping it seated
    /// ([`super::handle::MobHandle::release_member`]). With a scope
    /// ([`super::handle::MobHandle::release_member_at_scope`]) only the
    /// scope's incarnation is released: MobMachine answers any other one
    /// Stale, and nothing is released. `kind` says whether the release is
    /// also the host's release of the member from an operation owner that
    /// ended.
    ReleaseMember {
        agent_identity: AgentIdentity,
        scope: Option<Box<super::MemberDeliveryScope>>,
        kind: MemberReleaseKind,
        reply_tx: oneshot::Sender<Result<super::handle::MemberReleaseDetail, MobError>>,
    },
    /// Internal: a member's release that closes nothing (the session
    /// service keeps no durable sessions, so the member stays materialized)
    /// answered. The actor records a release from an operation owner and
    /// answers the caller.
    MemberReleaseSettled {
        settled: Box<super::actor::member_wake::MemberReleaseSettled>,
        reply_tx: oneshot::Sender<Result<super::handle::MemberReleaseDetail, MobError>>,
    },
    /// Internal: a dispatch of the member was refused because the registry
    /// its dispatched work reports to is retired. The actor marks the member
    /// as one whose operation owner ended, when its binding still holds that
    /// registry and it is not marked yet, and answers when it has: the
    /// dispatch's caller is answered after that.
    MarkMemberRefusedByEndedOwner {
        agent_identity: AgentIdentity,
        reply_tx: oneshot::Sender<()>,
    },
    /// Internal re-entry carrying the settled recovery, and the readiness
    /// step, of one member a Running start left out (a stopped registration
    /// it took over, or one that needed a durability reload). Boxed so the
    /// roster entry does not widen every command on the channel.
    StartupMemberRecovered {
        cause: super::actor::StartupMemberRecoveryCause,
        outcome: Box<super::actor::MemberReadinessOutcome>,
    },
    /// Non-destructive cold reload of one member's durability-degraded
    /// runtime registration (same session id, same continuity generation).
    /// The actor performs only the authority reads inline; the quiesce,
    /// discard, re-registration, and readiness run detached.
    ReloadMemberRegistration {
        agent_identity: AgentIdentity,
        /// Caller observation bound across lane queueing, probe, discard,
        /// revival and readiness. Once effects start, expiry does not release
        /// their lane custody. Set from `MEMBER_RELOAD_TOTAL_TIMEOUT`.
        deadline: meerkat_core::time_compat::Instant,
        reply_tx: oneshot::Sender<Result<super::handle::MemberReloadOutcome, MobError>>,
    },
    /// Internal re-entry carrying the concurrent per-member readiness outcomes
    /// of one explicit Resume phase. `ticket` fences a stale fan-out from a
    /// superseded resume.
    ResumeLifecycleReadinessResolved {
        ticket: super::actor::ResumeStepTicket,
        outcomes: Vec<super::actor::MemberReadinessOutcome>,
    },
    ResumeLifecyclePreparationResolved {
        ticket: super::actor::ResumeStepTicket,
        result: Result<Vec<super::actor::ExplicitResumeMemberRebuild>, MobError>,
    },
    /// Internal re-entry sent by an exact autonomous stop interrupt task
    /// after its result is available: re-drives a stop or resume rollback
    /// parked on interrupts.
    AutonomousStopInterruptSettled,
    /// Internal re-entry carrying the concurrent per-member end-of-turn
    /// outcomes of a parked Stop or Shutdown. `ticket` fences a stale
    /// resolution.
    AutonomousMemberStopsResolved {
        ticket: u64,
        outcomes: Vec<super::actor::AutonomousMemberStopOutcome>,
    },
    /// Internal re-entry carrying every session's runtime-unregister outcome
    /// for a Shutdown parked on its off-actor teardown. `ticket` fences a
    /// stale resolution.
    ShutdownTeardownResolved {
        ticket: u64,
        outcomes: Vec<(SessionId, super::actor::ShutdownUnregisterOutcome)>,
    },
    ResumeLifecycleMemberObserved {
        work: std::sync::Arc<super::actor::ExplicitResumeMemberWork>,
        observation: Result<super::actor::ExplicitResumeLiveObservation, MobError>,
    },
    ResumeLifecycleMemberReady {
        work: std::sync::Arc<super::actor::ExplicitResumeMemberWork>,
        /// Only a provisioned migration applied its draft. Keeping an
        /// existing actor authorizes no change to its retained inputs.
        applied_migration: Option<super::fork_build::RetainedOverlayOrigin>,
        recovered_endpoint: Option<meerkat_core::comms::TrustedPeerDescriptor>,
        decision_tx: oneshot::Sender<super::actor::ExplicitResumeMemberDecision>,
    },
    ResumeLifecycleMemberSettled {
        work: std::sync::Arc<super::actor::ExplicitResumeMemberWork>,
        completion: super::actor::ExplicitResumeMemberCompletion,
    },
    /// The readiness of one explicit resume member held Waking after its
    /// acceptance resolved; its work settles once MobMachine holds the
    /// member Live, or Broken with the failure.
    ResumeLifecycleMemberReadinessResolved {
        work: std::sync::Arc<super::actor::ExplicitResumeMemberWork>,
        outcomes: Vec<super::actor::MemberReadinessOutcome>,
    },
    ResumeLifecycleMemberCleanupHeld {
        work: std::sync::Arc<super::actor::ExplicitResumeMemberWork>,
        retry_tx: oneshot::Sender<()>,
        error: String,
        attempts: u32,
        automatic_retry: bool,
    },
    ResumeLifecycleMemberUnproven {
        work: std::sync::Arc<super::actor::ExplicitResumeMemberWork>,
        failure: super::provisioner::ProvisionAttemptFailure,
        stage: super::actor::UnprovenResumeCustodyStage,
    },
    /// A member the clean-stop lift's plan materializes closed its wake
    /// attempt (`failure`: the wake's typed answer when it did not end Live);
    /// the lift dispatches the next members of its plan and settles the
    /// member's resume work.
    ResumeLifecycleBootMemberSettled {
        member: Box<super::actor::boot_lift::ExplicitResumeBootMember>,
        failure: Option<MobError>,
    },
    /// The rebuild of a member the clean-stop lift's plan materializes
    /// through the explicit-resume work path (with the forks of its round
    /// that follow its overlay) was prepared off the actor (`resume_attempt`
    /// is the lift's); the explicit resume reserves and rebuilds each, and
    /// the plan goes on.
    ResumeLifecycleBootMembersPrepared {
        resume_attempt: mob_dsl::ResumeAttemptId,
        prepared: Vec<super::actor::boot_lift::ExplicitResumeBootMemberPrepared>,
    },
    ResumeLifecycleRollbackStep {
        attempt: mob_dsl::ResumeAttemptId,
    },
    ResumeLifecycleRollbackFinalized {
        attempt: mob_dsl::ResumeAttemptId,
        outcomes: Vec<super::actor::ResumeRollbackMemberOutcome>,
    },
    ResumePostCommitMemberCompleted {
        attempt: mob_dsl::ResumeAttemptId,
        step: super::actor::ResumePostCommitStep,
        identity: AgentIdentity,
        outcome: super::actor::ResumePostCommitMemberOutcome,
    },
    #[cfg(feature = "runtime-adapter")]
    ResumeTopologyAuthority {
        request: Box<super::actor::resume_topology::ResumeTopologyAuthorityRequest>,
    },
    #[cfg(feature = "runtime-adapter")]
    ResumeTopologyCompleted {
        attempt: mob_dsl::ResumeAttemptId,
        outcome: super::actor::resume_topology::ResumeTopologyOutcome,
    },
    #[cfg(feature = "runtime-adapter")]
    ResumeTopologyEffectHeld {
        effect: Box<super::actor::resume_topology::ResumeTopologyPendingEffect>,
        retry_tx: oneshot::Sender<()>,
        attempts: u32,
        automatic_retry: bool,
    },
    #[cfg(feature = "openai-live")]
    StartLiveBridgeOperation {
        agent_identity: AgentIdentity,
        request: super::LiveBridgeOperationRequest,
        cancellation: super::LiveBridgeOperationCancellationSignal,
        reply_tx: oneshot::Sender<
            Result<super::LiveBridgeOperationTerminalFuture, super::LiveBridgeOperationStartError>,
        >,
    },
    #[cfg(feature = "openai-live")]
    ValidateLiveBridgeMemberEligibility {
        agent_identity: AgentIdentity,
        reply_tx: oneshot::Sender<Result<(), super::LiveBridgeOperationStartError>>,
    },
    /// Side-effect-free preflight for a durable member whose transcript is
    /// the source of a separate live executor. Unlike direct bridge
    /// eligibility, this validates only exact current source ownership and
    /// availability; callback policy belongs to the forked executor.
    #[cfg(feature = "openai-live")]
    ValidateLiveDurableSourceAvailability {
        agent_identity: AgentIdentity,
        reply_tx: oneshot::Sender<Result<(), super::LiveBridgeOperationStartError>>,
    },
    /// Sender-aware peer communication between mob members.
    ///
    /// This is not work-lane ingress. The actor resolves the sender member's
    /// comms runtime and the recipient peer route from the mob wiring graph,
    /// then submits a typed `CommsCommand::PeerMessage`.
    SendPeerMessage {
        from: AgentIdentity,
        to: AgentIdentity,
        content: ContentInput,
        handling_mode: meerkat_core::types::HandlingMode,
        reply_tx: oneshot::Sender<Result<meerkat_core::comms::SendReceipt, MobError>>,
    },
    /// Install (or clear) the host-owned outbound content-taint declaration
    /// on a member's comms runtime.
    ///
    /// Host-set carrier config, not machine state: the HOST owns the
    /// "this member's session content is tainted" fact; the member runtime
    /// stamps the declaration inside the signed region of every outbound
    /// content-bearing envelope until changed. Local members install on
    /// their session comms runtime; external members relay over the
    /// supervisor bridge.
    DeclareMemberOutboundTaint {
        identity: AgentIdentity,
        taint: Option<meerkat_core::comms::SenderContentTaint>,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    /// Unified work-lane cancellation: the MobMachine DSL owns live-runtime
    /// membership, fence-token freshness, and phase legality via the
    /// `CancelAllWork` transition. The actor feeds the machine, then
    /// interrupts the member when the transition lands.
    CancelAllWork {
        runtime_id: AgentRuntimeId,
        fence_token: FenceToken,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    #[cfg(feature = "runtime-adapter")]
    KickoffOutcomeResolved {
        runtime_id: crate::ids::AgentRuntimeId,
        outcome: Result<
            meerkat_runtime::completion::CompletionOutcome,
            meerkat_runtime::completion::CompletionWaitError,
        >,
        ack_tx: oneshot::Sender<()>,
    },
    RunFlow {
        run_id: Option<RunId>,
        flow_id: FlowId,
        activation_params: serde_json::Value,
        external_delivery_intent: Option<crate::store::MobExternalDeliveryIntent>,
        scoped_event_tx: Option<tokio::sync::mpsc::Sender<meerkat_core::ScopedAgentEvent>>,
        exact_operation: Option<super::handle::FlowOperationCustody>,
        role_targets: Option<std::sync::Arc<crate::run::FlowRoleTargets>>,
        reply_tx: oneshot::Sender<Result<RunId, MobError>>,
    },
    PreviewRunFlowAdmission {
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    CancelFlow {
        run_id: RunId,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    FlowStatus {
        run_id: RunId,
        live_only: bool,
        reply_tx: oneshot::Sender<Result<Option<MobRun>, MobError>>,
    },
    CommitFlowRunCommand {
        run_id: RunId,
        command: Box<MobMachineFlowRunCommand>,
        context: &'static str,
        reply_tx: oneshot::Sender<Result<Option<Vec<flow_run::Effect>>, MobError>>,
    },
    CommitFlowTerminalization {
        run_id: RunId,
        flow_id: FlowId,
        target: TerminalizationTarget,
        command: Box<MobMachineFlowRunCommand>,
        context: &'static str,
        reply_tx: oneshot::Sender<Result<TerminalizationOutcome, MobError>>,
    },
    CommitFlowFrameStorePlan {
        run_id: RunId,
        plan: Box<FlowFrameLoopStorePlan>,
        reply_tx: oneshot::Sender<Result<bool, MobError>>,
    },
    ProjectMachineInput {
        input: Box<mob_dsl::MobMachineInput>,
        reply_tx: oneshot::Sender<Result<mob_dsl::MobMachineState, MobError>>,
    },
    ApplyMachineInputEffects {
        input: Box<mob_dsl::MobMachineInput>,
        reply_tx: oneshot::Sender<Result<Vec<mob_dsl::MobMachineEffect>, MobError>>,
    },
    /// What this mob observes of a fork source's tool dispatch admission
    /// lineage (its build in this process, its lineage record, or the host's
    /// answer for its next build), for a fork of it. Driven by the handle's
    /// fork paths after their own admission; not a surface command.
    ObserveForkSourceDispatchLineage {
        source_identity: AgentIdentity,
        source_session_id: SessionId,
        reply_tx: oneshot::Sender<Result<mob_dsl::MemberDispatchAdmissionLineage, MobError>>,
    },
    /// One fork seat's tool dispatch admission, decided by MobMachine from
    /// the observed `lineage`, asking the host's spawn customizer for
    /// `child` when the machine says so. Driven by the handle's fork paths
    /// before anything is forked; not a surface command.
    ResolveSeatDispatchAdmission {
        lineage: mob_dsl::MemberDispatchAdmissionLineage,
        child: Box<super::handle::SpawnMemberSpec>,
        spawn_source: super::handle::SpawnSource,
        spawner: Option<AgentIdentity>,
        reply_tx: oneshot::Sender<Result<super::fork_build::SeatDispatchAdmission, MobError>>,
    },
    /// Actor-linearized no-op used by fenced member-operator execution before
    /// any operation whose implementation may otherwise be projection-only.
    /// The command gate performs the exact residency validation; the handler
    /// has no machine or shell effect.
    ValidateCommandAuthority {
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    /// Actor-linearized operator admission for composite/projection paths
    /// whose first semantic action is not itself a scoped MobCommand.
    /// `subject` names what the admitted operation acts on, so chokepoint
    /// (a) applies the lane rules the operation itself meets before the
    /// caller does anything (a retirement before it elects its shared slot).
    AdmitControlScope {
        required: mob_dsl::ControlScope,
        subject: ScopeAdmissionSubject,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    /// Actor-authorized capacity reclamation for the durable member-operator
    /// ledger. The handler snapshots exact current placed residencies from
    /// MobMachine and lets the store delete only rows outside that closed set.
    PruneStaleMemberOperatorRequests {
        reply_tx: oneshot::Sender<Result<u64, MobError>>,
    },
    /// Actor-serialized remote-turn sequence reservation. The caller supplies
    /// every exact obligation field except `dispatch_sequence`; the actor
    /// mints the next sequence and records custody in one authority turn.
    ReserveRemoteTurnObligation {
        intent: Box<crate::run::MobRunRemoteTurnIntent>,
        reply_tx: oneshot::Sender<
            Result<super::remote_flow_ticket::ReservedRemoteTurnIntent, MobError>,
        >,
    },
    /// Atomically persist a replay-complete run receipt, then commit the exact
    /// controller custody transition. Store-first ordering makes a crash
    /// between IO and in-memory commit recoverable from the receipt.
    CommitRemoteTurnReceipt {
        receipt: Box<crate::run::MobRunRemoteTurnReceipt>,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    /// Lifecycle recovery received an authenticated exact tracked-input
    /// cancellation receipt. Persist the canonical step terminal and close
    /// this one remote-turn obligation through actor-owned machine custody.
    CloseRemoteTurnAfterTrackedCancel {
        receipt: Box<crate::run::MobRunRemoteTurnReceipt>,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    EnsureRemoteTurnRecord {
        obligation: Box<crate::event::RemoteTurnObligationEvent>,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    FinalizeRemoteTurnPrivacyCleanup {
        cleanup: Box<super::remote_turn_reconciler::FinalizedRemoteTurnPrivacyCleanup>,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    ConvergeRecoveredFlowRun {
        run_id: RunId,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    ResolveRemoteTurnOutcome {
        obligation: Box<mob_dsl::RemoteTurnObligation>,
        record: super::bridge_protocol::BridgeTurnOutcomeRecord,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    AcknowledgeRemoteTurnOutcome {
        obligation: Box<mob_dsl::RemoteTurnObligation>,
        ack: super::bridge_protocol::BridgeTurnOutcomeAck,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    RequestPlacedCompletionCancellation {
        obligation: Box<crate::event::PlacedCompletionObligationEvent>,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    ResolvePlacedCompletionOutcome {
        obligation: Box<crate::event::PlacedCompletionObligationEvent>,
        record: super::bridge_protocol::BridgeTurnOutcomeRecord,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    ClosePlacedCompletionOutcome {
        obligation: Box<crate::event::PlacedCompletionObligationEvent>,
        closure: crate::event::PlacedCompletionClosureEvent,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    AcknowledgePlacedCompletionOutcome {
        obligation: Box<crate::event::PlacedCompletionObligationEvent>,
        ack: super::bridge_protocol::BridgeTurnOutcomeAck,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    ResolvePlacedKickoffOutcome {
        obligation: Box<crate::event::PlacedKickoffObligationEvent>,
        record: super::bridge_protocol::BridgeTurnOutcomeRecord,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    ResolvePlacedKickoffCancelled {
        obligation: Box<crate::event::PlacedKickoffObligationEvent>,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    AcknowledgePlacedKickoffOutcome {
        obligation: Box<crate::event::PlacedKickoffObligationEvent>,
        ack: super::bridge_protocol::BridgeTurnOutcomeAck,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    RejectPlacedKickoffBeforeAdmission {
        obligation: Box<crate::event::PlacedKickoffObligationEvent>,
        error: String,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    PreviewMachineInput {
        input: Box<mob_dsl::MobMachineInput>,
        reply_tx: oneshot::Sender<Result<mob_dsl::MobMachineState, MobError>>,
    },
    QueryMachineState {
        reply_tx: oneshot::Sender<mob_dsl::MobMachineState>,
    },
    #[cfg(test)]
    AuthorizeMemberTrustCleanupForTest {
        edge: mob_dsl::WiringEdge,
        reply_tx: oneshot::Sender<
            Result<
                crate::generated::protocol_mob_member_trust_unwiring::MobMemberTrustUnwiringObligation,
                MobError,
            >,
        >,
    },
    /// Deterministically stage a provisioned pending-spawn shell capability
    /// for an already committed member. The public Retire command then drives
    /// the real classifier, machine cancellation, abort, and anchor retention.
    #[cfg(test)]
    StagePendingSpawnForRetireTest {
        agent_identity: AgentIdentity,
        pending_spawn_session_id: SessionId,
        operation_id: meerkat_core::ops::OperationId,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    ApplyExternalPeerReciprocalTrust {
        key: mob_dsl::ExternalPeerKey,
        target_comms: std::sync::Arc<dyn meerkat_core::agent::CommsRuntime>,
        peer: meerkat_core::comms::TrustedPeerDescriptor,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    /// Record, or clear with `None`, the wake contact of an external peer
    /// of a member.
    RecordExternalPeerWakeContact {
        key: mob_dsl::ExternalPeerKey,
        contact: Option<meerkat_core::comms::TrustedPeerDescriptor>,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    ProjectMachineSignal {
        signal: mob_dsl::MobMachineSignal,
    },
    /// Ready-wait observed a missing bridge-session snapshot for an active member.
    /// Routed through the actor's binding-currency-guarded
    /// `record_missing_member_bridge_session` (the same path `member_status` uses)
    /// so a concurrent rebind during the `read` cannot tip a still-current member
    /// into `RecoverMemberRestoreFailure`. Shell observation only — the actor owns
    /// whether to emit the restore-failure signal.
    RecordMissingMemberBridgeSession {
        agent_identity: crate::ids::AgentIdentity,
        bridge_session_id: SessionId,
    },
    FlowFinished {
        run_id: RunId,
    },
    FlowCanceledCleanup {
        run_id: RunId,
        terminalized: bool,
    },
    #[cfg(test)]
    FlowTrackerCounts {
        reply_tx: oneshot::Sender<(usize, usize)>,
    },
    #[cfg(test)]
    OrchestratorSnapshot {
        reply_tx: oneshot::Sender<MobOrchestratorSnapshot>,
    },
    #[cfg(test)]
    LifecycleSnapshot {
        reply_tx: oneshot::Sender<MobLifecycleSnapshot>,
    },
    #[cfg(test)]
    LifecycleNotificationBurst {
        count: usize,
        message: String,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    /// Test-only: an actor-owned member-live task that, once a Shutdown is
    /// admitted, sends this actor a phase query and awaits its reply. The
    /// answer it observes is forwarded on `observed_tx`.
    /// Test-only actor completion: records that the actor processed it.
    #[cfg(test)]
    HonourCompletionForTest {
        honoured: Arc<tokio::sync::watch::Sender<bool>>,
    },
    /// Test-only: an actor-owned member-live task that, once a Shutdown is
    /// admitted, sends this actor a `HonourCompletionForTest` completion.
    #[cfg(test)]
    SpawnLiveMutationSendingCompletionForTest {
        honoured: Arc<tokio::sync::watch::Sender<bool>>,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    #[cfg(test)]
    SpawnLiveMutationAwaitingActorForTest {
        observed_tx: oneshot::Sender<Result<MobState, MobError>>,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    /// Test-only: an actor-owned member-live task that ends only once
    /// `release_rx` resolves, so a Shutdown's inline drain joins it until then.
    #[cfg(any(test, feature = "test-support"))]
    SpawnHeldLiveMutationForTest {
        release_rx: oneshot::Receiver<()>,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    /// Test-only: `agent_identity`'s owed-boot wake retry state now: whether
    /// its retry timer is armed and the backoff step it has reached, or
    /// `None` when the owner holds no retry state for the member.
    #[cfg(test)]
    OwedMemberWakeRetryArmedForTest {
        agent_identity: AgentIdentity,
        reply_tx: oneshot::Sender<Result<Option<(bool, u32)>, MobError>>,
    },
    /// Test-only: realize one kickoff notice of `agent_identity`, as the
    /// actor does for MobMachine's `EmitKickoffLifecycleNotice`. It stands
    /// in for kickoff phases a row's fixture cannot reach (a callback
    /// pending, a failure).
    #[cfg(test)]
    EmitKickoffNoticeForTest {
        agent_identity: AgentIdentity,
        intent: &'static str,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    /// Test-only: the kind of endpoint the retirement unwire resolver answers
    /// for `agent_identity` while `retiring` is the retiring member. The
    /// resolver's callers are edges with a placed or a peer-only member,
    /// which the wake rows' fixture does not have.
    #[cfg(test)]
    ResolveRetirementEndpointForTest {
        agent_identity: AgentIdentity,
        retiring: AgentIdentity,
        reply_tx: oneshot::Sender<Result<&'static str, MobError>>,
    },
    #[cfg(test)]
    ParkActorForObservationTest {
        entered_tx: oneshot::Sender<()>,
        release_rx: oneshot::Receiver<()>,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    /// State injection, test builds only: arm the actor to reserve
    /// `agent_identity` as unreadable in its machine state, as the boot
    /// scan's Unreadable arm does, the moment that name's local spawn ladder
    /// opens (`BeginSpawnExec`), before the ladder's close is prepared. No
    /// production path reserves a name under an open ladder: the boot scan
    /// runs before any ladder opens, and `BeginSpawnExec` refuses a reserved
    /// name. `injected_tx` answers once the name is reserved.
    #[cfg(test)]
    InjectUnreadableNameAtLadderOpenForTest {
        agent_identity: crate::ids::AgentIdentity,
        injected_tx: oneshot::Sender<Result<(), MobError>>,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    /// Queue one routed effect behind the actor's pending routed effects; the
    /// boundary flush after this command dispatches it.
    #[cfg(test)]
    QueueRoutedEffectForTest {
        effect: super::composition::MobSeamEffect,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    /// Apply an operator wake of `agent_identity` from a member-effect
    /// completion rather than from a command, so a row can show that a wake
    /// queued there starts with no further command.
    #[cfg(test)]
    WakeMemberFromEffectForTest {
        agent_identity: AgentIdentity,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    /// Snapshot the T2 DSL field projections (member state markers, wiring
    /// edges, identity→runtime map, tasks + task id sets) directly from the
    /// DSL authority. Test-only read seam used by the runtime-parity
    /// snapshot so external shell code never has to keep a shadow copy
    /// (dogma #1, #13).
    #[cfg(test)]
    DslT2Snapshot {
        reply_tx: oneshot::Sender<MobDslT2Snapshot>,
    },
    StartupKickoffSnapshot {
        reply_tx: oneshot::Sender<MobStartupKickoffSnapshot>,
    },
    ProjectMemberList {
        include_retiring: bool,
        reply_tx: oneshot::Sender<Result<Vec<super::MobMemberListEntry>, crate::MobError>>,
    },
    ProjectMemberStatus {
        agent_identity: crate::ids::AgentIdentity,
        reply_tx: oneshot::Sender<Result<super::MobMemberSnapshot, crate::MobError>>,
    },
    /// The host retries the build preparation it asked to retry for a member
    /// ([`super::MobHandle::resolve_member_build_preparation`]).
    ResolveMemberBuildPreparation {
        agent_identity: crate::ids::AgentIdentity,
        reply_tx: oneshot::Sender<Result<(), crate::MobError>>,
    },
    /// Release a host's run-start hold on a member (#1500).
    ReleaseMemberRunStarts {
        agent_identity: crate::ids::AgentIdentity,
        reason: super::stop_report::HostRunStartHoldReason,
        reply_tx: oneshot::Sender<Result<(), crate::MobError>>,
    },
    /// Plan one chunk of a dormant seat: each spec's
    /// typed answer, the spawn of a fresh spec that owes a kickoff, or what
    /// its seat needs. Reads nothing durable beyond profile resolution.
    PlanDormantSeats {
        specs: Vec<super::handle::SpawnMemberSpec>,
        reply_tx: oneshot::Sender<Result<super::dormant_seat::DormantSeatPlan, crate::MobError>>,
    },
    /// Plan a rotation (`rotate_member`): the next incarnation's seat.
    PlanMemberRotation {
        spec: Box<super::handle::SpawnMemberSpec>,
        reply_tx: oneshot::Sender<Result<super::dormant_seat::MemberRotationPlan, crate::MobError>>,
    },
    /// Start a prepared rotation of a seated member: its retirement, which
    /// seats the next incarnation in its terminal step.
    StartMemberRotation {
        candidate: Box<super::dormant_seat::DormantSeatCandidate>,
        endpoint: Option<meerkat_core::comms::TrustedPeerDescriptor>,
        reply_tx: oneshot::Sender<Result<SessionId, crate::MobError>>,
    },
    /// Commit one prepared chunk of a dormant seat in one actor step.
    CommitDormantSeats {
        entries: Vec<super::dormant_seat::DormantSeatCommitEntry>,
        reply_tx: oneshot::Sender<
            Result<Vec<super::dormant_seat::DormantSeatOutcome>, crate::MobError>,
        >,
    },
    /// The adoption of one legacy member as an identity entry
    /// (`MobHandle::adopt_legacy_identity_entry`, and a declared roster's
    /// legacy members). MobMachine decides it from the handle's observation
    /// of the member's incarnation at `generation`; an adoption's row is
    /// journaled before it commits.
    AdoptLegacyIdentityEntry {
        agent_identity: crate::ids::AgentIdentity,
        generation: crate::ids::Generation,
        observation: super::identity_entry::LegacyMemberObservation,
        reply_tx:
            oneshot::Sender<Result<mob_dsl::LegacyIdentityEntryAdoptionKind, crate::MobError>>,
    },
    /// One step of a store-owned identity change
    /// (`MobHandle::create_store_owned_identities`, the changes hold): its
    /// plan, its commit step, or the host's hold.
    IdentityChange(Box<super::identity_change::IdentityChangeCommand>),
    /// Decide one chunk of a declared roster's identities in one MobMachine
    /// step (`MobHandle::apply_declared_roster`): each identity's verdict,
    /// and the change the chunk writes with them, when it carries one (a
    /// roster-owned identity's change, or a store-owned identity's update).
    DeclareIdentityEntries {
        declarations: Vec<super::declared_apply::IdentityDeclaration>,
        change: Option<Box<super::identity_change::DeclaredChangeWrite>>,
        reply_tx: oneshot::Sender<Result<super::declared_apply::DeclarationStep, crate::MobError>>,
    },
    /// Seal a complete declared roster in one MobMachine step: `desired` is
    /// every identity the roster lists, and `intent_named` every identity a
    /// host's identity intent row names, readable or not, which the seal
    /// leaves as it is.
    SealDeclaredRoster {
        desired: std::collections::BTreeSet<crate::ids::AgentIdentity>,
        intent_named: std::collections::BTreeSet<crate::ids::AgentIdentity>,
        reply_tx: oneshot::Sender<Result<super::declared_apply::SealAnswer, crate::MobError>>,
    },
    /// Open a declared apply (`MobHandle::apply_declared_roster`): one apply
    /// of the mob at a time, MobMachine's verdict. An opened apply is
    /// answered with the lease of its open fact, whose close is the lease's
    /// own command on the internal lane.
    OpenDeclaredApply {
        reply_tx: oneshot::Sender<
            Result<super::declared_apply::DeclaredApplyOpening, crate::MobError>,
        >,
    },
    /// Close the open declared apply, whatever its outcome: sent only by the
    /// apply's lease, on the internal lane, and never refused (not by a
    /// grant, not in a Shutdown step), so nothing leaves the mob's applies
    /// refused.
    CloseDeclaredApply {
        reply_tx: oneshot::Sender<Result<(), crate::MobError>>,
    },
    /// Decide a declared roster's identities without applying it
    /// (`MobHandle::preview_declared_roster`): each identity's verdict, on a
    /// copy of the machine authority that is dropped with the step. Nothing
    /// is committed, journaled or opened.
    PreviewDeclaredEntries {
        declarations: Vec<super::declared_apply::PreviewedDeclaration>,
        reply_tx:
            oneshot::Sender<Result<super::declared_apply::DeclarationPreview, crate::MobError>>,
    },
    /// An off-actor member-status observation returning to the actor, with
    /// every caller that joined it.
    ProjectMemberStatusObserved {
        agent_identity: crate::ids::AgentIdentity,
        expected_target: MemberStatusProjectionTarget,
        outcome: Box<super::actor::member_status_lane::MemberStatusObservationOutcome>,
        waiters: Arc<super::actor::member_status_lane::MemberStatusObservationWaiters>,
    },
    GetIdentityIntent {
        agent_identity: crate::ids::AgentIdentity,
        reply_tx: oneshot::Sender<
            Result<
                crate::identity::IdentityStoredObservation<crate::identity::IdentityIntentRecord>,
                crate::MobError,
            >,
        >,
    },
    GetIdentityConvergenceStatus {
        agent_identity: crate::ids::AgentIdentity,
        reply_tx: oneshot::Sender<
            Result<
                crate::identity::IdentityStoredObservation<
                    crate::identity::IdentityConvergenceStatus,
                >,
                crate::MobError,
            >,
        >,
    },
    AdoptMemberIdentityDeclaration {
        request: Box<crate::identity::AdoptMemberIdentityDeclaration>,
        reply_tx: oneshot::Sender<
            Result<crate::identity::AdoptMemberIdentityDeclarationResult, crate::MobError>,
        >,
    },
    ApplyMemberToolDeclaration {
        request: Box<crate::identity::ApplyMemberToolDeclaration>,
        reply_tx: oneshot::Sender<
            Result<crate::identity::ApplyMemberToolDeclarationResult, crate::MobError>,
        >,
    },
    ResolveIdentityConvergenceBlock {
        request: Box<crate::identity::ResolveIdentityConvergenceBlock>,
        reply_tx: oneshot::Sender<
            Result<crate::identity::ResolveIdentityConvergenceBlockResult, crate::MobError>,
        >,
    },
    ConcludeObjective {
        agent_identity: crate::ids::AgentIdentity,
        objective_id: meerkat_core::interaction::ObjectiveId,
        outcome: String,
        reply_tx: oneshot::Sender<Result<(), crate::MobError>>,
    },
    BindObjectiveOwner {
        owner_identity: crate::ids::AgentIdentity,
        objective_id: meerkat_core::interaction::ObjectiveId,
        reply_tx: oneshot::Sender<Result<(), crate::MobError>>,
    },
    MemberMachineProjection {
        agent_identity: crate::ids::AgentIdentity,
        reply_tx: oneshot::Sender<Result<MobMemberMachineProjection, crate::MobError>>,
    },
    /// Read one member's transcript page through the placement-switched
    /// history proxy (§19.L2 / §7.4 phase 6). Local members serve the local
    /// session read; placed members proxy `ReadMemberHistory` over the
    /// supervisor bridge. `ReadHistory`-scoped at chokepoint (a).
    MemberHistory {
        agent_identity: crate::ids::AgentIdentity,
        from_index: Option<u64>,
        limit: Option<u32>,
        reply_tx: oneshot::Sender<
            Result<super::member_history_proxy::MemberHistoryPageDomain, crate::MobError>,
        >,
    },
    /// Create one source-owned forked-participant capability (issue #159).
    /// Routed by CURRENT source residency: a local source is served by this
    /// runtime's own [`ForkedParticipantService`], a placed source by the V6
    /// `CreateForkedParticipant` command on its owning host. `SendCommand`-
    /// scoped at chokepoint (a) — the capability is a delegable execution
    /// grant over a branch of the source's conversation.
    ///
    /// [`ForkedParticipantService`]: crate::forked_participant::ForkedParticipantService
    CreateForkedParticipant {
        request: Box<super::forked_participant_routing::ForkedParticipantCreateRequest>,
        reply_tx: oneshot::Sender<
            Result<crate::forked_participant::ForkedParticipantRef, crate::MobError>,
        >,
    },
    /// Revoke one source-owned forked-participant capability (issue #159).
    /// Routed by the capability's OWN immutable owner route, never by current
    /// source residency, so revocation still works after the source roster
    /// member has retired. `Cancel`-scoped at chokepoint (a).
    RevokeForkedParticipant {
        capability: Box<crate::forked_participant::ForkedParticipantRef>,
        reply_tx: oneshot::Sender<
            Result<
                crate::forked_participant::ForkedParticipantRevocationOutcome,
                crate::MobError,
            >,
        >,
    },
    /// Attach a LOCAL source-owned forked participant to a temporary
    /// coordinator. `SendCommand`-scoped at chokepoint (a).
    AttachForkedParticipant {
        capability: Box<crate::forked_participant::ForkedParticipantRef>,
        attachment_id: crate::forked_participant::ForkedParticipantAttachmentId,
        reply_tx: oneshot::Sender<
            Result<crate::forked_participant::ForkedParticipantGrant, crate::MobError>,
        >,
    },
    /// Release one LOCAL source-owned forked-participant attachment.
    /// `Cancel`-scoped at chokepoint (a).
    ReleaseForkedParticipant {
        capability: Box<crate::forked_participant::ForkedParticipantRef>,
        attachment_id: crate::forked_participant::ForkedParticipantAttachmentId,
        reply_tx: oneshot::Sender<
            Result<crate::forked_participant::ForkedParticipantReleaseOutcome, crate::MobError>,
        >,
    },
    /// Seat a LOCAL source-owned forked participant as an ordinary member of
    /// THIS mob. `SendCommand`-scoped at chokepoint (a) — seating a branch is
    /// the same authority class as spawning a member and as taking the lease.
    ///
    /// One command owns the whole admission: spec validation, the capability
    /// machine's `Attach`, durable attachment custody, and the ordinary Resume
    /// spawn. The spawn's own completion returns through
    /// [`Self::CompleteAttachedForkedParticipantSpawn`] so every verdict stays
    /// on the serialized actor task.
    SpawnAttachedForkedParticipant {
        capability: Box<crate::forked_participant::ForkedParticipantRef>,
        attachment_id: crate::forked_participant::ForkedParticipantAttachmentId,
        spec: Box<super::handle::SpawnMemberSpec>,
        reply_tx: oneshot::Sender<
            Result<
                super::forked_participant_routing::AttachedForkedParticipantSpawn,
                crate::MobError,
            >,
        >,
    },
    /// Internal completion of one capability-aware attached spawn.
    ///
    /// The forwarding task performs NO semantic work: it only carries the
    /// ordinary spawn outcome back onto the actor task, where the association
    /// is recorded (success) or the exact attachment is released / its durable
    /// obligation retained (failure). There is no principal lane here.
    CompleteAttachedForkedParticipantSpawn {
        custody: Box<super::actor::AttachedForkedParticipantCustody>,
        spawn: Box<Result<super::handle::MemberSpawnReceipt, crate::MobError>>,
        reply_tx: oneshot::Sender<
            Result<
                super::forked_participant_routing::AttachedForkedParticipantSpawn,
                crate::MobError,
            >,
        >,
    },
    /// Reconciliation half of a HOST-owned capability seating. Internal: the
    /// admission already happened on `SpawnAttachedForkedParticipant`, and the
    /// forwarding task makes no decisions — it only carries the ordinary
    /// placed spawn outcome back onto the actor task, which is the only place
    /// allowed to read the seated roster incarnation.
    CompleteHostForkedParticipantSpawn {
        capability: Box<crate::forked_participant::ForkedParticipantRef>,
        attachment_id: crate::forked_participant::ForkedParticipantAttachmentId,
        host_id: crate::machines::mob_machine::HostId,
        agent_identity: AgentIdentity,
        spawn: Box<Result<super::handle::MemberSpawnReceipt, crate::MobError>>,
        reply_tx: oneshot::Sender<
            Result<super::forked_participant_routing::AttachedForkedParticipantSpawn, crate::MobError>,
        >,
    },
    /// Hard-cancel a member's in-flight run (§7.4 phase 6). Distinct from
    /// [`Self::ForceCancel`] (cooperative boundary cancel) by design: this is
    /// bounded exact-run convergence over the immediate user-interrupt
    /// authority. A placed-member reply is successful only after the observed
    /// run is unbound/terminal, and retrying that operation cannot interrupt a
    /// newer run. `Cancel`-scoped at chokepoint (a); placed members are
    /// capability-gated on the recorded host `hard_cancel_member` fact BEFORE
    /// any bridge dispatch.
    HardCancelMember {
        agent_identity: AgentIdentity,
        reason: String,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    /// Run-fenced Stop of one exact member run: the member's runtime stops
    /// `run_id` and terminalizes every contributor bound to it, and the reply
    /// is the typed receipt. A stale run id is the `NotCurrent` receipt,
    /// never an error. `Cancel`-scoped at chokepoint (a); placed members are
    /// gated on the recorded host `hard_cancel_member` fact BEFORE any bridge
    /// dispatch.
    StopMemberRun {
        agent_identity: AgentIdentity,
        run_id: meerkat_core::lifecycle::RunId,
        reason: String,
        reply_tx: oneshot::Sender<Result<meerkat_contracts::WireRunStopReceipt, MobError>>,
    },
    /// A host's settle of the run a local member's runtime retained, without
    /// resuming it and without a model request: the member runtime's
    /// machine decides (`SettleRetainedRun`). `Cancel`-scoped at chokepoint
    /// (a); never wakes the member.
    SettleMemberRetainedRun {
        agent_identity: AgentIdentity,
        reply_tx: oneshot::Sender<Result<meerkat_runtime::RetainedRunSettlement, MobError>>,
    },
    /// A host's request that a LOCAL member's next compaction check compact,
    /// without a respawn and without changing its thresholds: the member
    /// runtime's machine decides (`RequestCompaction`). `SendCommand`-scoped
    /// at chokepoint (a); never wakes the member.
    RequestMemberCompaction {
        agent_identity: AgentIdentity,
        reply_tx: oneshot::Sender<Result<meerkat_runtime::CompactionRequestReceipt, MobError>>,
    },
    /// Open a live channel on a member (§16 phase 6b, DEC-P6B-C2).
    /// Identity-addressed and placement-blind (DL3); `Live`-scoped at
    /// chokepoint (a). There is deliberately NO MobMachine input for the
    /// live family: controlling-side admission is scope gate + roster +
    /// placement/capability gate, and channel-binding admission is the
    /// OWNING session's MeerkatMachine authority (§16.3) — the MobMachine
    /// holds zero live-channel facts (DL2).
    MemberLiveOpen {
        agent_identity: AgentIdentity,
        turning_mode: Option<super::bridge_protocol::RealtimeTurningMode>,
        transport: Option<super::bridge_protocol::LiveOpenTransport>,
        /// A channel-scoped execution identity (for example `gpt-live-1`),
        /// served by a local member's live host only.
        execution_identity: Option<meerkat_contracts::WireLiveExecutionIdentityOverrideV1>,
        reply_tx: oneshot::Sender<Result<MemberLiveOpenDelivery, MobError>>,
    },
    /// Close one NAMED live channel (DEC-P6B-C9: close-what-you-name is the
    /// CAS-like property that keeps a reconciling console from race-killing
    /// a concurrently re-minted channel). `Live`-scoped.
    MemberLiveClose {
        agent_identity: AgentIdentity,
        channel_id: String,
        reply_tx: oneshot::Sender<Result<super::bridge_protocol::LiveCloseStatus, MobError>>,
    },
    /// The dedicated live point read (§16.9 / DEC-P6B-C10): `channel_id:
    /// None` = "the member's active channel" (ADJ-P6B-2) — the reply-loss
    /// discovery primitive. `member_status` stays live-free and bridge-free;
    /// this is the ONLY remote channel-state path. `Live`-scoped.
    MemberLiveStatus {
        agent_identity: AgentIdentity,
        channel_id: Option<String>,
        reply_tx: oneshot::Sender<
            Result<super::member_live_proxy::MemberLiveStatusDomain, MobError>,
        >,
    },
    /// Drive one turn-level live control verb (DL10's closed vocabulary:
    /// commit_input / interrupt / truncate / refresh — frame-level input
    /// rides the direct WS, never the bridge). `Live`-scoped.
    MemberLiveControl {
        agent_identity: AgentIdentity,
        channel_id: String,
        verb: super::bridge_protocol::BridgeLiveControlVerb,
        reply_tx:
            oneshot::Sender<Result<super::bridge_protocol::BridgeLiveControlOutcome, MobError>>,
    },
    /// Internal pump-liveness poke (A17): ensure the member-event pump for a
    /// placed member is running because a remote-turn obligation is
    /// outstanding. Named cross-lane seam realization
    /// (`ensure_pump_for_obligation`); internal lane, no principal semantics.
    EnsureMemberEventPump {
        agent_identity: AgentIdentity,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    /// Internal realization of a MACHINE-authorized external event
    /// subscription (the `AuthorizeExternalAgentEventSubscription` third
    /// outcome / `external_members` fan-out): ensure the pump and open an
    /// `AttributedEvent` tap. Authorization already happened at the machine
    /// input — this command is pure realization.
    EnsureMemberEventTap {
        agent_identity: AgentIdentity,
        cursor: meerkat_core::comms::SessionEventCursor,
        reply_tx: oneshot::Sender<Result<super::event_pump::MemberEventTap, MobError>>,
    },
    Stop {
        /// Leave every member's current run running
        /// ([`super::stop_report::StopOptions::leave_runs_running`]).
        leave_runs_running: bool,
        reply_tx: oneshot::Sender<Result<super::stop_report::MobStopReport, MobError>>,
    },
    ResumeLifecycle {
        deadline: meerkat_core::time_compat::Instant,
        admission: LifecycleAdmissionSignal,
        progress: LifecycleProgressSignal,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    Complete {
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    Destroy {
        reply_tx: oneshot::Sender<
            Result<super::handle::MobDestroyReport, super::handle::MobDestroyError>,
        >,
    },
    Reset {
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    RotateSupervisor {
        reply_tx: oneshot::Sender<Result<super::handle::SupervisorRotationReport, MobError>>,
    },
    /// §7.2 step 2: bind a member-host daemon to this mob's supervisor
    /// authority. Boxed: the request carries descriptor-derived identity and
    /// ceremony material that would widen every command variant.
    BindHost {
        request: Box<super::handle::HostBindRequest>,
        reply_tx: oneshot::Sender<Result<super::handle::HostBindReport, MobError>>,
    },
    /// Internal council bootstrap: request the current one-time descriptor from
    /// a host already bound to this source mob.
    IssueHostBindingDescriptor {
        host_id: String,
        target_mob_id: MobId,
        target_supervisor: super::bridge_protocol::BridgePeerSpec,
        reply_tx: oneshot::Sender<
            Result<super::bridge_protocol::BridgeHostBindingDescriptorIssuedResponse, MobError>,
        >,
    },
    /// Revoke a bound (or bind-requested) member host. Bound hosts must first
    /// complete the authenticated remote revoke terminal; the local machine
    /// and durable authority row clear only after the host's durable receipt
    /// is validated. Replies with the typed [`HostRevokeReport`] naming the
    /// member identities whose placements pointed at the revoked host
    /// (ADJ-P7-2 — never fabricated surface-side).
    ///
    /// [`HostRevokeReport`]: super::handle::HostRevokeReport
    RevokeHost {
        host_id: String,
        reply_tx: oneshot::Sender<Result<super::handle::HostRevokeReport, MobError>>,
    },
    /// Record (full-replace) a principal's control-scope grant (§8). The
    /// actor arm gates `caller` on `AdminGrants` via the sealed
    /// `ResolvedControlPolicy` BEFORE the machine input is built, then runs
    /// the prepare → durable-record → commit choreography under the
    /// `GrantRecorded` transition witness.
    GrantScopes {
        caller: crate::control_policy::MobControlPrincipal,
        principal: meerkat_core::auth::PrincipalId,
        scopes: std::collections::BTreeSet<mob_dsl::ControlScope>,
        expires_at_ms: Option<u64>,
        reply_tx: oneshot::Sender<Result<crate::control_policy::OperatorGrant, MobError>>,
    },
    /// Revoke scopes (`None` = the entire grant). The actor computes the
    /// `(revoked, remaining)` partition from recorded machine state (the
    /// machine revalidates it), gated on `AdminGrants` like its siblings.
    /// Replies whether the principal's grant record was removed entirely.
    RevokeScopes {
        caller: crate::control_policy::MobControlPrincipal,
        principal: meerkat_core::auth::PrincipalId,
        scopes: Option<std::collections::BTreeSet<mob_dsl::ControlScope>>,
        reply_tx: oneshot::Sender<Result<bool, MobError>>,
    },
    /// List raw grant records from machine state (expired rows included,
    /// verbatim `expires_at_ms`, no expired flag — one clock, one evaluator,
    /// at the enforcement seam only). `AdminGrants`-gated like its siblings.
    Grants {
        caller: crate::control_policy::MobControlPrincipal,
        reply_tx: oneshot::Sender<Result<Vec<crate::control_policy::OperatorGrant>, MobError>>,
    },
    /// Commit one operator-instruction write: MobMachine decides it, a
    /// committed record is journaled store-first, then the transition
    /// commits. Host verb (`AdminHost`), never an agent tool. `digest` is the
    /// body's, computed by the handle.
    SetOperatorInstruction {
        write: Box<crate::operator_instruction::OperatorInstructionWrite>,
        digest: meerkat_core::InstructionContentDigest,
        reply_tx: oneshot::Sender<
            Result<
                crate::operator_instruction::OperatorInstructionReceipt,
                crate::operator_instruction::OperatorInstructionError,
            >,
        >,
    },
    /// Revoke one operator-instruction slot at a higher revision, as
    /// [`Self::SetOperatorInstruction`].
    RevokeOperatorInstruction {
        slot: meerkat_core::InstructionSlot,
        revision: meerkat_core::InstructionRevision,
        reply_tx: oneshot::Sender<
            Result<
                crate::operator_instruction::OperatorInstructionReceipt,
                crate::operator_instruction::OperatorInstructionError,
            >,
        >,
    },
    /// Issue a scoped tool grant to a member identity, decided against the
    /// live roster as it commits: the identity must be in the roster and
    /// bound to a member, and the grant's subject names the mob's live
    /// incarnation. Ordered with the retirement, identity-entry end and
    /// reset that end an identity's grants, so a grant never outlives a
    /// retirement. Host verb (`AdminHost`), never an agent tool.
    #[cfg(feature = "runtime-adapter")]
    GrantMemberTool {
        identity: AgentIdentity,
        grant: Box<super::member_grant_gate::MemberToolGrant>,
        reply_tx: oneshot::Sender<
            Result<meerkat_runtime::tool_grant::StoredToolGrant, super::member_grant_gate::MemberToolGrantError>,
        >,
    },
    /// The mob's delivery owner asks MobMachine to prepare one owed member's
    /// operator-instruction delivery (internal).
    PrepareMemberInstructionDelivery {
        agent_identity: AgentIdentity,
        reply_tx: oneshot::Sender<
            Result<super::operator_instruction_delivery::MemberInstructionPreparation, MobError>,
        >,
    },
    /// The mob's delivery owner reports what member sessions did with the
    /// snapshots it delivered (internal); the recorded ones are journaled
    /// store-first in one row.
    SettleMemberInstructionDeliveries {
        outcomes: Vec<super::operator_instruction_delivery::MemberInstructionFeedback>,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    /// A durable fork asks MobMachine, before it seats its child, for the
    /// fork lineage root the child's seat records and the child's operator
    /// instruction snapshot for its committed session (internal): one read
    /// of the machine's state, no transition.
    PrepareForkMemberInstructionBirth {
        source: AgentIdentity,
        child: AgentIdentity,
        profile_name: ProfileName,
        fork_session_id: SessionId,
        reply_tx: oneshot::Sender<
            Result<super::operator_instruction_delivery::ForkMemberInstructionBirth, MobError>,
        >,
    },
    PollEvents {
        after_cursor: u64,
        limit: usize,
        reply_tx: oneshot::Sender<Result<Vec<crate::event::MobEvent>, MobError>>,
    },
    ReplayAllEvents {
        reply_tx: oneshot::Sender<Result<Vec<crate::event::MobEvent>, MobError>>,
    },
    RecordOperatorActionProvenance {
        tool_name: String,
        authority_context: meerkat_core::service::MobToolAuthorityContext,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    ForceCancel {
        agent_identity: AgentIdentity,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    /// Wire a local mob member to a peer target.
    ///
    /// D-wire-handler (#26): the MobMachine DSL owns wiring-graph authority.
    /// Local member targets route through `WireMembers { edge }`; raw
    /// external peer descriptors route through `WireExternalPeer { key, edge }`
    /// so local/name uniqueness and descriptor/key/address truth are not
    /// collapsed into a member `WiringEdge`.
    Wire {
        local: AgentIdentity,
        target: super::handle::PeerTarget,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    /// Materialize many local-member wiring edges through one actor turn.
    WireMembersBatch {
        edges: Vec<(AgentIdentity, AgentIdentity)>,
        reply_tx: oneshot::Sender<Result<super::handle::MobWireMembersBatchReport, MobError>>,
    },
    /// Unwire a local mob member from a peer target. Mirror of `Wire`:
    /// local member targets forward to `UnwireMembers`, while raw external
    /// descriptors forward to `UnwireExternalPeer`.
    Unwire {
        local: AgentIdentity,
        target: super::handle::PeerTarget,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    /// Drain outstanding cross-host route-install obligations (multi-host
    /// §10.4, ADJ-P4-9b): the ONE canonical drain verb — DRAIN-ONLY
    /// (ADJ-P4-15). Re-derivation from durable `wiring_edges` ×
    /// `member_placement` belongs to the rebind/recovery/revival triggers,
    /// never to this verb: an idle drive sends nothing (T-W3 depends on
    /// that idempotency). Realizes every already-pending Install as an
    /// `InstallPeerTrust` bridge send. Per-install failures leave the row
    /// pending (fail closed, observable via the route-installs projection)
    /// and never fail the drain; a non-Install row is an invariant error.
    DriveRouteInstalls {
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    SetSpawnPolicy {
        policy: Option<Arc<dyn super::spawn_policy::SpawnPolicy>>,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    Shutdown {
        /// Caller-owned bound for the Shutdown's waits; `None` uses the
        /// member lifecycle hang guard.
        deadline: Option<meerkat_core::time_compat::Instant>,
        /// What the Shutdown does with inputs still queued behind a member's
        /// running turn.
        queued_inputs: super::QueuedInputsOnShutdown,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    /// Test-support-only process-death simulation. Unlike `Shutdown`, this
    /// stops volatile actor work without committing lifecycle/run terminals.
    #[cfg(any(test, feature = "test-support"))]
    CrashStopPreservingDurableWorkForTest {
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    /// Test-support-only: move a member's session binding under its current
    /// runtime id through the generated `RecoverMemberSessionBinding` signal,
    /// the same authority path a snapshotless session-head repair takes.
    #[cfg(any(test, feature = "test-support"))]
    RebindMemberSessionForTest {
        agent_identity: AgentIdentity,
        session_id: SessionId,
        reply_tx: oneshot::Sender<Result<(), MobError>>,
    },
    /// Read the current lifecycle phase directly from the DSL authority.
    /// Routes through the command channel so the actor returns the single
    /// canonical DSL-authority value; there is no atomic shadow (dogma #1,
    /// #13, #17).
    QueryPhase {
        reply_tx: oneshot::Sender<Result<MobState, MobError>>,
    },
    /// The members of a Stopped mob as a drain of its runs starts
    /// ([`super::run_drain`]), atomic with the Stopped check.
    #[cfg(feature = "runtime-adapter")]
    DrainRunsSnapshot {
        reply_tx: oneshot::Sender<Result<super::run_drain::DrainSnapshot, MobError>>,
    },
    /// Observe whether the mob is idle and decide nothing: the facts an idle
    /// close is decided on, read on the serialized admission path.
    ObserveIdle {
        reply_tx: oneshot::Sender<Result<super::admission_close::MobIdleObservation, MobError>>,
    },
    /// Close admission if the mob is idle (D67). Decided on the serialized
    /// admission path in the same step that closes.
    CloseIfIdle {
        reply_tx: oneshot::Sender<Result<super::admission_close::CloseIfIdleOutcome, MobError>>,
    },
    /// Close admission unconditionally into the same Closing state (D67).
    CloseAdmission {
        reason: super::admission_close::MobAdmissionCloseReason,
        reply_tx: oneshot::Sender<Result<Option<super::admission_close::MobBusy>, MobError>>,
    },
}

/// Exact roster and MobMachine incarnation authorized by one public retire
/// admission. The actor revalidates every field before it may touch pending
/// spawn cleanup or publish Retiring, so a delayed command for incarnation A
/// can never retire a successor B that reused the stable identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RetireMemberIncarnation {
    pub agent_identity: AgentIdentity,
    pub agent_runtime_id: AgentRuntimeId,
    pub generation: Generation,
    pub fence_token: FenceToken,
    pub member_ref: MemberRef,
}

/// What a [`MobCommand::Retire`] does with a retirement that is stuck.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RetirementRedrive {
    /// Answer it `MemberRetirementStuck` (a plain retire).
    Plain,
    /// Re-drive it (the typed re-drive transition).
    Redrive,
    /// Re-drive it unless it is a rotation held for its host
    /// (`rotation_held_for_host`, decided in the command's own actor step):
    /// a caller other than the host leaves that one held and is answered as
    /// a plain retire is.
    RedriveUnlessHeldForHost,
}

/// What one [`MobCommand::Retire`] may retire.
#[derive(Debug)]
pub(super) enum RetireTarget {
    /// The exact roster incarnation the handle observed: `MobHandle::retire`
    /// and its descendant cascade.
    Exact(RetireMemberIncarnation),
    /// One step of `MobHandle::retire_at_scope`.
    Scoped(ScopedRetireStep),
}

/// One step of a scoped retire. The actor classifies the root scope with
/// MobMachine's `RetireAtScope` input in the step's own command, before it
/// retires anything; the step's kind says which verdict admits it.
#[derive(Debug)]
pub(super) struct ScopedRetireStep {
    /// The delivery scope the caller passed: the root member's incarnation.
    pub root: super::MemberDeliveryScope,
    pub kind: ScopedRetireStepKind,
    /// Receives the root scope's verdict once the actor classified it.
    pub verdict_tx: oneshot::Sender<ScopedRetireVerdict>,
}

#[derive(Debug)]
pub(super) enum ScopedRetireStepKind {
    /// A descendant of the root, retired while the root's incarnation is
    /// current.
    DescendantBeforeRoot(RetireMemberIncarnation),
    /// The root incarnation the scope names.
    Root,
    /// A descendant of the root, retired once no incarnation of the root
    /// identity is current.
    DescendantAfterRoot(RetireMemberIncarnation),
}

impl ScopedRetireStepKind {
    /// Whether the root scope's `verdict` admits this step.
    pub(super) fn admits(&self, verdict: mob_dsl::RetireAtScopeVerdictKind) -> bool {
        match self {
            Self::DescendantBeforeRoot(_) => verdict == mob_dsl::RetireAtScopeVerdictKind::Current,
            Self::Root => matches!(
                verdict,
                mob_dsl::RetireAtScopeVerdictKind::Current
                    | mob_dsl::RetireAtScopeVerdictKind::NoCurrentIncarnation
            ),
            Self::DescendantAfterRoot(_) => {
                verdict == mob_dsl::RetireAtScopeVerdictKind::NoCurrentIncarnation
            }
        }
    }
}

/// MobMachine's `RetireAtScope` verdict on a scoped retire's root scope, as
/// one step's actor command took it.
#[derive(Debug, Clone)]
pub(super) struct ScopedRetireVerdict {
    pub verdict: mob_dsl::RetireAtScopeVerdictKind,
    /// The identity's current fence when another incarnation is current.
    pub expected_fence_token: Option<FenceToken>,
    /// The member's bound session when the scope names another session.
    pub current_session_id: Option<SessionId>,
    /// The mob's lifecycle state when the verdict was taken.
    pub mob_state: MobState,
    /// Whether the step went ahead.
    pub admitted: bool,
}

impl ScopedRetireVerdict {
    /// The typed refusal of a scoped retire whose root step this verdict
    /// declined.
    pub(super) fn root_refusal(&self, scope: &super::MemberDeliveryScope) -> MobError {
        match self.verdict {
            mob_dsl::RetireAtScopeVerdictKind::StaleFenceToken => match self.expected_fence_token {
                Some(expected) => MobError::StaleFenceToken {
                    runtime_id: scope.runtime_id().clone(),
                    expected,
                    actual: scope.fence_token(),
                },
                None => MobError::Internal(
                    "MobMachine refused a scoped retire as stale without the current fence"
                        .to_string(),
                ),
            },
            mob_dsl::RetireAtScopeVerdictKind::StaleSessionBinding => {
                MobError::StaleDeliveryScope {
                    agent_identity: scope.agent_identity().clone(),
                    expected_session: scope.session_id().clone(),
                    actual_session: self.current_session_id.clone(),
                }
            }
            mob_dsl::RetireAtScopeVerdictKind::MobNotRunning => MobError::InvalidTransition {
                from: self.mob_state,
                to: MobState::Running,
            },
            mob_dsl::RetireAtScopeVerdictKind::Current
            | mob_dsl::RetireAtScopeVerdictKind::NoCurrentIncarnation => MobError::Internal(
                "a scoped retire's root step was declined under an admitting verdict".to_string(),
            ),
        }
    }
}

impl MobCommand {
    /// Whether this command is an explicitly classified observation whose
    /// work has no value after its caller drops the reply receiver.
    ///
    /// Keep this allowlist narrow. `QueryPhase` is deliberately excluded:
    /// actor-liveness probes retain and resume that same reply future after
    /// their initial budget. Reads backed by other authorities are also
    /// excluded because they may carry reconciliation or custody semantics.
    pub(super) fn is_abandoned_observation(&self) -> bool {
        match self {
            Self::ProjectMemberList { reply_tx, .. } => reply_tx.is_closed(),
            Self::ProjectMemberStatus { reply_tx, .. } => reply_tx.is_closed(),
            _ => false,
        }
    }

    /// Whether this is a work delivery whose caller has already gone away.
    ///
    /// A `SubmitWork` whose reply receiver is closed must not run: its caller
    /// abandoned the delivery (deadline, cancellation, or process exit) and a
    /// later execution would be a ghost turn nobody asked for and nobody can
    /// observe (#1102). Unlike lifecycle mutations, a delivery has no durable
    /// intent of its own before MobMachine admission, so skipping it is
    /// exactly equivalent to the caller never having sent it.
    pub(super) fn is_abandoned_delivery(&self) -> bool {
        match self {
            Self::SubmitWork { reply_tx, .. } => reply_tx.is_closed(),
            _ => false,
        }
    }

    /// Who is waiting on this command, for a Shutdown that keeps answering
    /// while it joins actor-owned work. A caller request is refused
    /// typed; an actor completion carries the result of work the actor owns
    /// and is retained for the actor to process, never refused. Exhaustive,
    /// so a new command has to be classified.
    pub(super) fn shutdown_answer_class(&self) -> ShutdownAnswerClass {
        match self {
            #[cfg(test)]
            Self::HonourCompletionForTest { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::SpawnProvisioned { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::SpawnPreparationSettled { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::RevivePlacedMember { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::HostStatusPollCompleted { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::HostOrphanReleaseCompleted { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::PlacedBehaviorCompleted { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::PolicySpawnSettled { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::PendingSpawnAnchorSettled { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::SpawnCleanupSettled { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::SpawnActivationStageSettled { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::MemberTurnAdmissionSettled { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::ResumeLifecycleReadinessResolved { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::StartupMemberRecovered { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::ResumeLifecyclePreparationResolved { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::AutonomousStopInterruptSettled => ShutdownAnswerClass::ActorCompletion,
            Self::AutonomousMemberStopsResolved { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::ShutdownTeardownResolved { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::ResumeLifecycleMemberObserved { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::ResumeLifecycleMemberReady { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::ResumeLifecycleMemberSettled { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::ResumeLifecycleMemberReadinessResolved { .. } => {
                ShutdownAnswerClass::ActorCompletion
            }
            Self::ResumeLifecycleMemberCleanupHeld { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::ResumeLifecycleMemberUnproven { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::ResumeLifecycleBootMemberSettled { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::ResumeLifecycleBootMembersPrepared { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::ResumeLifecycleRollbackStep { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::ResumeLifecycleRollbackFinalized { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::ResumePostCommitMemberCompleted { .. } => ShutdownAnswerClass::ActorCompletion,
            #[cfg(feature = "runtime-adapter")]
            Self::ResumeTopologyAuthority { .. } => ShutdownAnswerClass::ActorCompletion,
            #[cfg(feature = "runtime-adapter")]
            Self::ResumeTopologyCompleted { .. } => ShutdownAnswerClass::ActorCompletion,
            #[cfg(feature = "runtime-adapter")]
            Self::ResumeTopologyEffectHeld { .. } => ShutdownAnswerClass::ActorCompletion,
            #[cfg(feature = "runtime-adapter")]
            Self::KickoffOutcomeResolved { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::ProjectMachineSignal { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::RecordMissingMemberBridgeSession { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::FlowFinished { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::FlowCanceledCleanup { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::ProjectMemberStatusObserved { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::Spawn { .. } => ShutdownAnswerClass::CallerRequest,
            Self::HostRuntimeIncarnationObserved { .. } => ShutdownAnswerClass::CallerRequest,
            Self::Retire { .. } => ShutdownAnswerClass::CallerRequest,
            Self::RetireAbsent { .. } => ShutdownAnswerClass::CallerRequest,
            Self::Respawn { .. } => ShutdownAnswerClass::CallerRequest,
            Self::RetireAll { .. } => ShutdownAnswerClass::CallerRequest,
            Self::SubmitWork { .. } => ShutdownAnswerClass::CallerRequest,
            #[cfg(test)]
            Self::BeginStopQuiesceForTest { .. } => ShutdownAnswerClass::CallerRequest,
            #[cfg(test)]
            Self::FailNextResumeReadinessForTest { .. } => ShutdownAnswerClass::CallerRequest,
            #[cfg(test)]
            Self::BindPeerOnlyMembersForTest { .. } => ShutdownAnswerClass::CallerRequest,
            #[cfg(test)]
            Self::SpawnPreparationProbe { .. } => ShutdownAnswerClass::CallerRequest,
            #[cfg(test)]
            Self::SpawnActivationCustodyProbe { .. } => ShutdownAnswerClass::CallerRequest,
            #[cfg(test)]
            Self::MemberStatusLaneProbe { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ReviveMemberLiveMaterialization { .. } => ShutdownAnswerClass::CallerRequest,
            Self::WakeMember { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ReleaseMember { .. } => ShutdownAnswerClass::CallerRequest,
            Self::MemberWakeTimedOut { .. }
            | Self::RetryOwedMemberWake { .. }
            | Self::RetryMemberBuildPreparation { .. }
            | Self::RepairOwedEdge { .. }
            | Self::MemberReleaseSettled { .. }
            | Self::ReleaseHeldMember { .. } => ShutdownAnswerClass::ActorCompletion,
            // A member's admission task waits for this command's reply: it
            // is refused at once (its reply dropped), never retained behind
            // the step that may be joining the task's own work.
            Self::MarkMemberRefusedByEndedOwner { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ReloadMemberRegistration { .. } => ShutdownAnswerClass::CallerRequest,
            #[cfg(feature = "openai-live")]
            Self::StartLiveBridgeOperation { .. } => ShutdownAnswerClass::CallerRequest,
            #[cfg(feature = "openai-live")]
            Self::ValidateLiveBridgeMemberEligibility { .. } => ShutdownAnswerClass::CallerRequest,
            #[cfg(feature = "openai-live")]
            Self::ValidateLiveDurableSourceAvailability { .. } => {
                ShutdownAnswerClass::CallerRequest
            }
            Self::SendPeerMessage { .. } => ShutdownAnswerClass::CallerRequest,
            Self::DeclareMemberOutboundTaint { .. } => ShutdownAnswerClass::CallerRequest,
            Self::CancelAllWork { .. } => ShutdownAnswerClass::CallerRequest,
            Self::RunFlow { .. } => ShutdownAnswerClass::CallerRequest,
            Self::PreviewRunFlowAdmission { .. } => ShutdownAnswerClass::CallerRequest,
            Self::CancelFlow { .. } => ShutdownAnswerClass::CallerRequest,
            Self::FlowStatus { .. } => ShutdownAnswerClass::CallerRequest,
            Self::CommitFlowRunCommand { .. } => ShutdownAnswerClass::CallerRequest,
            Self::CommitFlowTerminalization { .. } => ShutdownAnswerClass::CallerRequest,
            Self::CommitFlowFrameStorePlan { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ProjectMachineInput { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ApplyMachineInputEffects { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ObserveForkSourceDispatchLineage { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ResolveSeatDispatchAdmission { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ValidateCommandAuthority { .. } => ShutdownAnswerClass::CallerRequest,
            Self::AdmitControlScope { .. } => ShutdownAnswerClass::CallerRequest,
            Self::PruneStaleMemberOperatorRequests { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ReserveRemoteTurnObligation { .. } => ShutdownAnswerClass::CallerRequest,
            Self::CommitRemoteTurnReceipt { .. } => ShutdownAnswerClass::CallerRequest,
            Self::CloseRemoteTurnAfterTrackedCancel { .. } => ShutdownAnswerClass::CallerRequest,
            Self::EnsureRemoteTurnRecord { .. } => ShutdownAnswerClass::CallerRequest,
            Self::FinalizeRemoteTurnPrivacyCleanup { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ConvergeRecoveredFlowRun { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ResolveRemoteTurnOutcome { .. } => ShutdownAnswerClass::CallerRequest,
            Self::AcknowledgeRemoteTurnOutcome { .. } => ShutdownAnswerClass::CallerRequest,
            Self::RequestPlacedCompletionCancellation { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ResolvePlacedCompletionOutcome { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ClosePlacedCompletionOutcome { .. } => ShutdownAnswerClass::CallerRequest,
            Self::AcknowledgePlacedCompletionOutcome { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ResolvePlacedKickoffOutcome { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ResolvePlacedKickoffCancelled { .. } => ShutdownAnswerClass::CallerRequest,
            Self::AcknowledgePlacedKickoffOutcome { .. } => ShutdownAnswerClass::CallerRequest,
            Self::RejectPlacedKickoffBeforeAdmission { .. } => ShutdownAnswerClass::CallerRequest,
            Self::PreviewMachineInput { .. } => ShutdownAnswerClass::CallerRequest,
            Self::QueryMachineState { .. } => ShutdownAnswerClass::CallerRequest,
            #[cfg(test)]
            Self::AuthorizeMemberTrustCleanupForTest { .. } => ShutdownAnswerClass::CallerRequest,
            #[cfg(test)]
            Self::StagePendingSpawnForRetireTest { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ApplyExternalPeerReciprocalTrust { .. } => ShutdownAnswerClass::CallerRequest,
            Self::RecordExternalPeerWakeContact { .. } => ShutdownAnswerClass::CallerRequest,
            #[cfg(test)]
            Self::FlowTrackerCounts { .. } => ShutdownAnswerClass::CallerRequest,
            #[cfg(test)]
            Self::OrchestratorSnapshot { .. } => ShutdownAnswerClass::CallerRequest,
            #[cfg(test)]
            Self::LifecycleSnapshot { .. } => ShutdownAnswerClass::CallerRequest,
            #[cfg(test)]
            Self::LifecycleNotificationBurst { .. } => ShutdownAnswerClass::CallerRequest,
            #[cfg(test)]
            Self::SpawnLiveMutationAwaitingActorForTest { .. } => {
                ShutdownAnswerClass::CallerRequest
            }
            #[cfg(any(test, feature = "test-support"))]
            Self::SpawnHeldLiveMutationForTest { .. } => ShutdownAnswerClass::CallerRequest,
            #[cfg(test)]
            Self::SpawnLiveMutationSendingCompletionForTest { .. } => {
                ShutdownAnswerClass::CallerRequest
            }
            #[cfg(test)]
            Self::ParkActorForObservationTest { .. } => ShutdownAnswerClass::CallerRequest,
            #[cfg(test)]
            Self::OwedMemberWakeRetryArmedForTest { .. } => ShutdownAnswerClass::CallerRequest,
            #[cfg(test)]
            Self::EmitKickoffNoticeForTest { .. } => ShutdownAnswerClass::CallerRequest,
            #[cfg(test)]
            Self::ResolveRetirementEndpointForTest { .. } => ShutdownAnswerClass::CallerRequest,
            #[cfg(test)]
            Self::InjectUnreadableNameAtLadderOpenForTest { .. } => {
                ShutdownAnswerClass::CallerRequest
            }
            #[cfg(test)]
            Self::QueueRoutedEffectForTest { .. } => ShutdownAnswerClass::CallerRequest,
            #[cfg(test)]
            Self::WakeMemberFromEffectForTest { .. } => ShutdownAnswerClass::CallerRequest,
            #[cfg(test)]
            Self::DslT2Snapshot { .. } => ShutdownAnswerClass::CallerRequest,
            Self::StartupKickoffSnapshot { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ProjectMemberList { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ProjectMemberStatus { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ReleaseMemberRunStarts { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ResolveMemberBuildPreparation { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ClearOwnerArchiveCleanup { .. } => ShutdownAnswerClass::CallerRequest,
            Self::EnsureOwnerBridgeSession { .. } => ShutdownAnswerClass::CallerRequest,
            Self::PlanDormantSeats { .. } => ShutdownAnswerClass::CallerRequest,
            Self::PlanMemberRotation { .. } => ShutdownAnswerClass::CallerRequest,
            Self::StartMemberRotation { .. } => ShutdownAnswerClass::CallerRequest,
            Self::CommitDormantSeats { .. } => ShutdownAnswerClass::CallerRequest,
            Self::AdoptLegacyIdentityEntry { .. } => ShutdownAnswerClass::CallerRequest,
            Self::IdentityChange(_) => ShutdownAnswerClass::CallerRequest,
            Self::DeclareIdentityEntries { .. } => ShutdownAnswerClass::CallerRequest,
            Self::OpenDeclaredApply { .. } => ShutdownAnswerClass::CallerRequest,
            // The lease's close is retained through a Shutdown step: a
            // Shutdown that then fails leaves the actor serving, and the
            // close closes the fact, so the mob's next apply opens.
            Self::CloseDeclaredApply { .. } => ShutdownAnswerClass::ActorCompletion,
            Self::SealDeclaredRoster { .. } => ShutdownAnswerClass::CallerRequest,
            Self::PreviewDeclaredEntries { .. } => ShutdownAnswerClass::CallerRequest,
            Self::GetIdentityIntent { .. } => ShutdownAnswerClass::CallerRequest,
            Self::GetIdentityConvergenceStatus { .. } => ShutdownAnswerClass::CallerRequest,
            Self::AdoptMemberIdentityDeclaration { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ApplyMemberToolDeclaration { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ResolveIdentityConvergenceBlock { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ConcludeObjective { .. } => ShutdownAnswerClass::CallerRequest,
            Self::BindObjectiveOwner { .. } => ShutdownAnswerClass::CallerRequest,
            Self::MemberMachineProjection { .. } => ShutdownAnswerClass::CallerRequest,
            Self::MemberHistory { .. } => ShutdownAnswerClass::CallerRequest,
            Self::CreateForkedParticipant { .. } => ShutdownAnswerClass::CallerRequest,
            Self::RevokeForkedParticipant { .. } => ShutdownAnswerClass::CallerRequest,
            Self::AttachForkedParticipant { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ReleaseForkedParticipant { .. } => ShutdownAnswerClass::CallerRequest,
            Self::SpawnAttachedForkedParticipant { .. } => ShutdownAnswerClass::CallerRequest,
            Self::CompleteAttachedForkedParticipantSpawn { .. } => {
                ShutdownAnswerClass::CallerRequest
            }
            Self::CompleteHostForkedParticipantSpawn { .. } => ShutdownAnswerClass::CallerRequest,
            Self::HardCancelMember { .. } => ShutdownAnswerClass::CallerRequest,
            Self::StopMemberRun { .. } => ShutdownAnswerClass::CallerRequest,
            Self::SettleMemberRetainedRun { .. } => ShutdownAnswerClass::CallerRequest,
            Self::RequestMemberCompaction { .. } => ShutdownAnswerClass::CallerRequest,
            Self::MemberLiveOpen { .. } => ShutdownAnswerClass::CallerRequest,
            Self::MemberLiveClose { .. } => ShutdownAnswerClass::CallerRequest,
            Self::MemberLiveStatus { .. } => ShutdownAnswerClass::CallerRequest,
            Self::MemberLiveControl { .. } => ShutdownAnswerClass::CallerRequest,
            Self::EnsureMemberEventPump { .. } => ShutdownAnswerClass::CallerRequest,
            Self::EnsureMemberEventTap { .. } => ShutdownAnswerClass::CallerRequest,
            Self::Stop { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ResumeLifecycle { .. } => ShutdownAnswerClass::CallerRequest,
            Self::Complete { .. } => ShutdownAnswerClass::CallerRequest,
            Self::Destroy { .. } => ShutdownAnswerClass::CallerRequest,
            Self::Reset { .. } => ShutdownAnswerClass::CallerRequest,
            Self::RotateSupervisor { .. } => ShutdownAnswerClass::CallerRequest,
            Self::BindHost { .. } => ShutdownAnswerClass::CallerRequest,
            Self::IssueHostBindingDescriptor { .. } => ShutdownAnswerClass::CallerRequest,
            Self::RevokeHost { .. } => ShutdownAnswerClass::CallerRequest,
            Self::GrantScopes { .. } => ShutdownAnswerClass::CallerRequest,
            Self::RevokeScopes { .. } => ShutdownAnswerClass::CallerRequest,
            Self::Grants { .. } => ShutdownAnswerClass::CallerRequest,
            Self::SetOperatorInstruction { .. } => ShutdownAnswerClass::CallerRequest,
            Self::RevokeOperatorInstruction { .. } => ShutdownAnswerClass::CallerRequest,
            #[cfg(feature = "runtime-adapter")]
            Self::GrantMemberTool { .. } => ShutdownAnswerClass::CallerRequest,
            Self::PrepareMemberInstructionDelivery { .. } => ShutdownAnswerClass::CallerRequest,
            Self::SettleMemberInstructionDeliveries { .. } => ShutdownAnswerClass::CallerRequest,
            Self::PrepareForkMemberInstructionBirth { .. } => ShutdownAnswerClass::CallerRequest,
            Self::PollEvents { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ReplayAllEvents { .. } => ShutdownAnswerClass::CallerRequest,
            Self::RecordOperatorActionProvenance { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ForceCancel { .. } => ShutdownAnswerClass::CallerRequest,
            Self::Wire { .. } => ShutdownAnswerClass::CallerRequest,
            Self::WireMembersBatch { .. } => ShutdownAnswerClass::CallerRequest,
            Self::Unwire { .. } => ShutdownAnswerClass::CallerRequest,
            Self::DriveRouteInstalls { .. } => ShutdownAnswerClass::CallerRequest,
            Self::SetSpawnPolicy { .. } => ShutdownAnswerClass::CallerRequest,
            Self::Shutdown { .. } => ShutdownAnswerClass::CallerRequest,
            #[cfg(any(test, feature = "test-support"))]
            Self::CrashStopPreservingDurableWorkForTest { .. } => {
                ShutdownAnswerClass::CallerRequest
            }
            #[cfg(any(test, feature = "test-support"))]
            Self::RebindMemberSessionForTest { .. } => ShutdownAnswerClass::CallerRequest,
            Self::QueryPhase { .. } => ShutdownAnswerClass::CallerRequest,
            #[cfg(feature = "runtime-adapter")]
            Self::DrainRunsSnapshot { .. } => ShutdownAnswerClass::CallerRequest,
            Self::ObserveIdle { .. } => ShutdownAnswerClass::CallerRequest,
            Self::CloseIfIdle { .. } => ShutdownAnswerClass::CallerRequest,
            Self::CloseAdmission { .. } => ShutdownAnswerClass::CallerRequest,
        }
    }

    /// Whether this command creates a member or starts member work, which a
    /// Shutdown in progress refuses.
    pub(super) fn starts_member_work(&self) -> bool {
        matches!(
            self,
            Self::Spawn { .. }
                | Self::Respawn { .. }
                | Self::SpawnAttachedForkedParticipant { .. }
                | Self::SubmitWork { .. }
                | Self::RunFlow { .. }
        )
    }

    pub(super) fn kind(&self) -> &'static str {
        match self {
            Self::Spawn { .. } => "Spawn",
            Self::SpawnProvisioned { .. } => "SpawnProvisioned",
            Self::SpawnPreparationSettled { .. } => "SpawnPreparationSettled",
            Self::RevivePlacedMember { .. } => "RevivePlacedMember",
            Self::HostStatusPollCompleted { .. } => "HostStatusPollCompleted",
            Self::HostRuntimeIncarnationObserved { .. } => "HostRuntimeIncarnationObserved",
            Self::HostOrphanReleaseCompleted { .. } => "HostOrphanReleaseCompleted",
            Self::PlacedBehaviorCompleted { .. } => "PlacedBehaviorCompleted",
            Self::Retire { .. } => "Retire",
            Self::RetireAbsent { .. } => "RetireAbsent",
            Self::Respawn { .. } => "Respawn",
            Self::RetireAll { .. } => "RetireAll",
            Self::SubmitWork { .. } => "SubmitWork",
            Self::SpawnActivationStageSettled { .. } => "SpawnActivationStageSettled",
            Self::SpawnCleanupSettled { .. } => "SpawnCleanupSettled",
            Self::PendingSpawnAnchorSettled { .. } => "PendingSpawnAnchorSettled",
            #[cfg(test)]
            Self::SpawnPreparationProbe { .. } => "SpawnPreparationProbe",
            #[cfg(test)]
            Self::BeginStopQuiesceForTest { .. } => "BeginStopQuiesceForTest",
            #[cfg(test)]
            Self::FailNextResumeReadinessForTest { .. } => "FailNextResumeReadinessForTest",
            #[cfg(test)]
            Self::BindPeerOnlyMembersForTest { .. } => "BindPeerOnlyMembersForTest",
            #[cfg(test)]
            Self::SpawnActivationCustodyProbe { .. } => "SpawnActivationCustodyProbe",
            #[cfg(test)]
            Self::MemberStatusLaneProbe { .. } => "MemberStatusLaneProbe",
            Self::PolicySpawnSettled { .. } => "PolicySpawnSettled",
            Self::MemberTurnAdmissionSettled { .. } => "MemberTurnAdmissionSettled",
            Self::ReviveMemberLiveMaterialization { .. } => "ReviveMemberLiveMaterialization",
            Self::WakeMember { .. } => "WakeMember",
            Self::MemberWakeTimedOut { .. } => "MemberWakeTimedOut",
            Self::RetryOwedMemberWake { .. } => "RetryOwedMemberWake",
            Self::RetryMemberBuildPreparation { .. } => "RetryMemberBuildPreparation",
            Self::ResolveMemberBuildPreparation { .. } => "ResolveMemberBuildPreparation",
            Self::RepairOwedEdge { .. } => "RepairOwedEdge",
            Self::ReleaseHeldMember { .. } => "ReleaseHeldMember",
            Self::MemberReleaseSettled { .. } => "MemberReleaseSettled",
            Self::MarkMemberRefusedByEndedOwner { .. } => "MarkMemberRefusedByEndedOwner",
            Self::ReleaseMember { .. } => "ReleaseMember",
            Self::ClearOwnerArchiveCleanup { .. } => "ClearOwnerArchiveCleanup",
            Self::EnsureOwnerBridgeSession { .. } => "EnsureOwnerBridgeSession",
            Self::StartupMemberRecovered { .. } => "StartupMemberRecovered",
            Self::ReloadMemberRegistration { .. } => "ReloadMemberRegistration",
            Self::ResumeLifecycleReadinessResolved { .. } => "ResumeLifecycleReadinessResolved",
            Self::ResumeLifecyclePreparationResolved { .. } => "ResumeLifecyclePreparationResolved",
            Self::AutonomousMemberStopsResolved { .. } => "AutonomousMemberStopsResolved",
            Self::AutonomousStopInterruptSettled => "AutonomousStopInterruptSettled",
            Self::ShutdownTeardownResolved { .. } => "ShutdownTeardownResolved",
            Self::ResumeLifecycleMemberObserved { .. } => "ResumeLifecycleMemberObserved",
            Self::ResumeLifecycleMemberReady { .. } => "ResumeLifecycleMemberReady",
            Self::ResumeLifecycleMemberSettled { .. } => "ResumeLifecycleMemberSettled",
            Self::ResumeLifecycleMemberReadinessResolved { .. } => {
                "ResumeLifecycleMemberReadinessResolved"
            }
            Self::ResumeLifecycleMemberCleanupHeld { .. } => "ResumeLifecycleMemberCleanupHeld",
            Self::ResumeLifecycleMemberUnproven { .. } => "ResumeLifecycleMemberUnproven",
            Self::ResumeLifecycleBootMemberSettled { .. } => "ResumeLifecycleBootMemberSettled",
            Self::ResumeLifecycleBootMembersPrepared { .. } => "ResumeLifecycleBootMembersPrepared",
            Self::ResumeLifecycleRollbackStep { .. } => "ResumeLifecycleRollbackStep",
            Self::ResumeLifecycleRollbackFinalized { .. } => "ResumeLifecycleRollbackFinalized",
            Self::ResumePostCommitMemberCompleted { .. } => "ResumePostCommitMemberCompleted",
            #[cfg(feature = "runtime-adapter")]
            Self::ResumeTopologyAuthority { .. } => "ResumeTopologyAuthority",
            #[cfg(feature = "runtime-adapter")]
            Self::ResumeTopologyCompleted { .. } => "ResumeTopologyCompleted",
            #[cfg(feature = "runtime-adapter")]
            Self::ResumeTopologyEffectHeld { .. } => "ResumeTopologyEffectHeld",
            #[cfg(feature = "openai-live")]
            Self::StartLiveBridgeOperation { .. } => "StartLiveBridgeOperation",
            #[cfg(feature = "openai-live")]
            Self::ValidateLiveBridgeMemberEligibility { .. } => {
                "ValidateLiveBridgeMemberEligibility"
            }
            #[cfg(feature = "openai-live")]
            Self::ValidateLiveDurableSourceAvailability { .. } => {
                "ValidateLiveDurableSourceAvailability"
            }
            Self::SendPeerMessage { .. } => "SendPeerMessage",
            Self::DriveRouteInstalls { .. } => "DriveRouteInstalls",
            Self::DeclareMemberOutboundTaint { .. } => "DeclareMemberOutboundTaint",
            Self::CancelAllWork { .. } => "CancelAllWork",
            #[cfg(feature = "runtime-adapter")]
            Self::KickoffOutcomeResolved { .. } => "KickoffOutcomeResolved",
            Self::RunFlow { .. } => "RunFlow",
            Self::PreviewRunFlowAdmission { .. } => "PreviewRunFlowAdmission",
            Self::CancelFlow { .. } => "CancelFlow",
            Self::FlowStatus { .. } => "FlowStatus",
            Self::CommitFlowRunCommand { .. } => "CommitFlowRunCommand",
            Self::CommitFlowTerminalization { .. } => "CommitFlowTerminalization",
            Self::CommitFlowFrameStorePlan { .. } => "CommitFlowFrameStorePlan",
            Self::ProjectMachineInput { .. } => "ProjectMachineInput",
            Self::ApplyMachineInputEffects { .. } => "ApplyMachineInputEffects",
            Self::ObserveForkSourceDispatchLineage { .. } => "ObserveForkSourceDispatchLineage",
            Self::ResolveSeatDispatchAdmission { .. } => "ResolveSeatDispatchAdmission",
            Self::ValidateCommandAuthority { .. } => "ValidateCommandAuthority",
            Self::AdmitControlScope { .. } => "AdmitControlScope",
            Self::PruneStaleMemberOperatorRequests { .. } => "PruneStaleMemberOperatorRequests",
            Self::ReserveRemoteTurnObligation { .. } => "ReserveRemoteTurnObligation",
            Self::CommitRemoteTurnReceipt { .. } => "CommitRemoteTurnReceipt",
            Self::CloseRemoteTurnAfterTrackedCancel { .. } => "CloseRemoteTurnAfterTrackedCancel",
            Self::EnsureRemoteTurnRecord { .. } => "EnsureRemoteTurnRecord",
            Self::FinalizeRemoteTurnPrivacyCleanup { .. } => "FinalizeRemoteTurnPrivacyCleanup",
            Self::ConvergeRecoveredFlowRun { .. } => "ConvergeRecoveredFlowRun",
            Self::ResolveRemoteTurnOutcome { .. } => "ResolveRemoteTurnOutcome",
            Self::AcknowledgeRemoteTurnOutcome { .. } => "AcknowledgeRemoteTurnOutcome",
            Self::RequestPlacedCompletionCancellation { .. } => {
                "RequestPlacedCompletionCancellation"
            }
            Self::ResolvePlacedCompletionOutcome { .. } => "ResolvePlacedCompletionOutcome",
            Self::ClosePlacedCompletionOutcome { .. } => "ClosePlacedCompletionOutcome",
            Self::AcknowledgePlacedCompletionOutcome { .. } => "AcknowledgePlacedCompletionOutcome",
            Self::ResolvePlacedKickoffOutcome { .. } => "ResolvePlacedKickoffOutcome",
            Self::ResolvePlacedKickoffCancelled { .. } => "ResolvePlacedKickoffCancelled",
            Self::AcknowledgePlacedKickoffOutcome { .. } => "AcknowledgePlacedKickoffOutcome",
            Self::RejectPlacedKickoffBeforeAdmission { .. } => "RejectPlacedKickoffBeforeAdmission",
            Self::PreviewMachineInput { .. } => "PreviewMachineInput",
            Self::QueryMachineState { .. } => "QueryMachineState",
            #[cfg(test)]
            Self::AuthorizeMemberTrustCleanupForTest { .. } => "AuthorizeMemberTrustCleanupForTest",
            #[cfg(test)]
            Self::StagePendingSpawnForRetireTest { .. } => "StagePendingSpawnForRetireTest",
            Self::ApplyExternalPeerReciprocalTrust { .. } => "ApplyExternalPeerReciprocalTrust",
            Self::RecordExternalPeerWakeContact { .. } => "RecordExternalPeerWakeContact",
            Self::ProjectMachineSignal { .. } => "ProjectMachineSignal",
            Self::RecordMissingMemberBridgeSession { .. } => "RecordMissingMemberBridgeSession",
            Self::FlowFinished { .. } => "FlowFinished",
            Self::FlowCanceledCleanup { .. } => "FlowCanceledCleanup",
            #[cfg(test)]
            Self::FlowTrackerCounts { .. } => "FlowTrackerCounts",
            #[cfg(test)]
            Self::OrchestratorSnapshot { .. } => "OrchestratorSnapshot",
            #[cfg(test)]
            Self::LifecycleSnapshot { .. } => "LifecycleSnapshot",
            #[cfg(test)]
            Self::LifecycleNotificationBurst { .. } => "LifecycleNotificationBurst",
            #[cfg(test)]
            Self::ParkActorForObservationTest { .. } => "ParkActorForObservationTest",
            #[cfg(test)]
            Self::OwedMemberWakeRetryArmedForTest { .. } => "OwedMemberWakeRetryArmedForTest",
            #[cfg(test)]
            Self::EmitKickoffNoticeForTest { .. } => "EmitKickoffNoticeForTest",
            #[cfg(test)]
            Self::ResolveRetirementEndpointForTest { .. } => "ResolveRetirementEndpointForTest",
            #[cfg(test)]
            Self::InjectUnreadableNameAtLadderOpenForTest { .. } => {
                "InjectUnreadableNameAtLadderOpenForTest"
            }
            #[cfg(test)]
            Self::QueueRoutedEffectForTest { .. } => "QueueRoutedEffectForTest",
            #[cfg(test)]
            Self::WakeMemberFromEffectForTest { .. } => "WakeMemberFromEffectForTest",
            #[cfg(test)]
            Self::SpawnLiveMutationAwaitingActorForTest { .. } => {
                "SpawnLiveMutationAwaitingActorForTest"
            }
            #[cfg(any(test, feature = "test-support"))]
            Self::SpawnHeldLiveMutationForTest { .. } => "SpawnHeldLiveMutationForTest",
            #[cfg(test)]
            Self::HonourCompletionForTest { .. } => "HonourCompletionForTest",
            #[cfg(test)]
            Self::SpawnLiveMutationSendingCompletionForTest { .. } => {
                "SpawnLiveMutationSendingCompletionForTest"
            }
            #[cfg(test)]
            Self::DslT2Snapshot { .. } => "DslT2Snapshot",
            Self::StartupKickoffSnapshot { .. } => "StartupKickoffSnapshot",
            Self::ProjectMemberList { .. } => "ProjectMemberList",
            Self::ProjectMemberStatus { .. } => "ProjectMemberStatus",
            Self::ReleaseMemberRunStarts { .. } => "ReleaseMemberRunStarts",
            Self::PlanDormantSeats { .. } => "PlanDormantSeats",
            Self::PlanMemberRotation { .. } => "PlanMemberRotation",
            Self::StartMemberRotation { .. } => "StartMemberRotation",
            Self::CommitDormantSeats { .. } => "CommitDormantSeats",
            Self::AdoptLegacyIdentityEntry { .. } => "AdoptLegacyIdentityEntry",
            Self::IdentityChange(_) => "IdentityChange",
            Self::DeclareIdentityEntries { .. } => "DeclareIdentityEntries",
            Self::OpenDeclaredApply { .. } => "OpenDeclaredApply",
            Self::CloseDeclaredApply { .. } => "CloseDeclaredApply",
            Self::SealDeclaredRoster { .. } => "SealDeclaredRoster",
            Self::PreviewDeclaredEntries { .. } => "PreviewDeclaredEntries",
            Self::ProjectMemberStatusObserved { .. } => "ProjectMemberStatusObserved",
            Self::GetIdentityIntent { .. } => "GetIdentityIntent",
            Self::GetIdentityConvergenceStatus { .. } => "GetIdentityConvergenceStatus",
            Self::AdoptMemberIdentityDeclaration { .. } => "AdoptMemberIdentityDeclaration",
            Self::ApplyMemberToolDeclaration { .. } => "ApplyMemberToolDeclaration",
            Self::ResolveIdentityConvergenceBlock { .. } => "ResolveIdentityConvergenceBlock",
            Self::ConcludeObjective { .. } => "ConcludeObjective",
            Self::BindObjectiveOwner { .. } => "BindObjectiveOwner",
            Self::MemberMachineProjection { .. } => "MemberMachineProjection",
            Self::Stop { .. } => "Stop",
            Self::ResumeLifecycle { .. } => "ResumeLifecycle",
            Self::Complete { .. } => "Complete",
            Self::Destroy { .. } => "Destroy",
            Self::Reset { .. } => "Reset",
            Self::RotateSupervisor { .. } => "RotateSupervisor",
            Self::BindHost { .. } => "BindHost",
            Self::IssueHostBindingDescriptor { .. } => "IssueHostBindingDescriptor",
            Self::RevokeHost { .. } => "RevokeHost",
            Self::GrantScopes { .. } => "GrantScopes",
            Self::RevokeScopes { .. } => "RevokeScopes",
            Self::Grants { .. } => "Grants",
            Self::SetOperatorInstruction { .. } => "SetOperatorInstruction",
            Self::RevokeOperatorInstruction { .. } => "RevokeOperatorInstruction",
            #[cfg(feature = "runtime-adapter")]
            Self::GrantMemberTool { .. } => "GrantMemberTool",
            Self::PrepareMemberInstructionDelivery { .. } => "PrepareMemberInstructionDelivery",
            Self::SettleMemberInstructionDeliveries { .. } => "SettleMemberInstructionDeliveries",
            Self::PrepareForkMemberInstructionBirth { .. } => "PrepareForkMemberInstructionBirth",
            Self::PollEvents { .. } => "PollEvents",
            Self::ReplayAllEvents { .. } => "ReplayAllEvents",
            Self::RecordOperatorActionProvenance { .. } => "RecordOperatorActionProvenance",
            Self::ForceCancel { .. } => "ForceCancel",
            Self::HardCancelMember { .. } => "HardCancelMember",
            Self::StopMemberRun { .. } => "StopMemberRun",
            Self::SettleMemberRetainedRun { .. } => "SettleMemberRetainedRun",
            Self::RequestMemberCompaction { .. } => "RequestMemberCompaction",
            Self::MemberHistory { .. } => "MemberHistory",
            Self::CompleteHostForkedParticipantSpawn { .. } => "CompleteHostForkedParticipantSpawn",
            Self::CreateForkedParticipant { .. } => "CreateForkedParticipant",
            Self::RevokeForkedParticipant { .. } => "RevokeForkedParticipant",
            Self::AttachForkedParticipant { .. } => "AttachForkedParticipant",
            Self::ReleaseForkedParticipant { .. } => "ReleaseForkedParticipant",
            Self::SpawnAttachedForkedParticipant { .. } => "SpawnAttachedForkedParticipant",
            Self::CompleteAttachedForkedParticipantSpawn { .. } => {
                "CompleteAttachedForkedParticipantSpawn"
            }
            Self::MemberLiveOpen { .. } => "MemberLiveOpen",
            Self::MemberLiveClose { .. } => "MemberLiveClose",
            Self::MemberLiveStatus { .. } => "MemberLiveStatus",
            Self::MemberLiveControl { .. } => "MemberLiveControl",
            Self::EnsureMemberEventPump { .. } => "EnsureMemberEventPump",
            Self::EnsureMemberEventTap { .. } => "EnsureMemberEventTap",
            Self::Wire { .. } => "Wire",
            Self::WireMembersBatch { .. } => "WireMembersBatch",
            Self::Unwire { .. } => "Unwire",
            Self::SetSpawnPolicy { .. } => "SetSpawnPolicy",
            Self::Shutdown { .. } => "Shutdown",
            #[cfg(any(test, feature = "test-support"))]
            Self::CrashStopPreservingDurableWorkForTest { .. } => {
                "CrashStopPreservingDurableWorkForTest"
            }
            #[cfg(any(test, feature = "test-support"))]
            Self::RebindMemberSessionForTest { .. } => "RebindMemberSessionForTest",
            Self::QueryPhase { .. } => "QueryPhase",
            #[cfg(feature = "runtime-adapter")]
            Self::DrainRunsSnapshot { .. } => "DrainRunsSnapshot",
            Self::ObserveIdle { .. } => "ObserveIdle",
            Self::CloseIfIdle { .. } => "CloseIfIdle",
            Self::CloseAdmission { .. } => "CloseAdmission",
        }
    }
}
