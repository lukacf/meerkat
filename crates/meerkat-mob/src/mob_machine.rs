//! Diagnostic snapshot and command facade for the Mob runtime surface.
//!
//! The runtime actor owns Mob authority; this module keeps the top-level
//! command/result surface plus the durable diagnostic snapshot shapes that
//! remain useful for inspection and follow-up work.

use crate::ids::{AgentIdentity, AgentRuntimeId, FenceToken, FlowId, RunId, WorkRef, WorkSpec};
use crate::roster::{Roster, RosterEntry};
use crate::run::MobRun;
#[cfg(test)]
use crate::runtime::MobLifecycleSnapshot;
use crate::runtime::MobMemberListEntry;
#[cfg(test)]
use crate::runtime::MobOrchestratorSnapshot;
#[cfg(target_arch = "wasm32")]
use crate::tokio;
use indexmap::IndexSet;
use meerkat_machine_derive::CommandManifest;
use meerkat_machine_schema::catalog::dsl::mob_machine::MobMachineInputVariant;
use std::collections::BTreeMap;

// Keystone-A generalization: the MobMachineCatalogInput mirror (enum + ALL +
// input_variant + as_str) is now SCHEMA-DERIVED — emitted by `xtask
// protocol-codegen` from MobMachine's inputs.variants into the generated module
// below, replacing the former ~560-line hand-maintained enum. A mob input fold
// no longer touches this mirror.
pub use crate::generated::catalog_input::MobMachineCatalogInput;
use std::sync::Arc;

/// Public Mob mutations route through this single top-level machine command
/// surface instead of each `MobHandle` method hand-sending actor commands.
#[derive(CommandManifest)]
pub(crate) enum MobMachineCommand {
    PreviewRunFlowAdmission,
    RunFlow {
        run_id: Option<RunId>,
        flow_id: FlowId,
        activation_params: serde_json::Value,
        external_delivery_intent: Option<crate::store::MobExternalDeliveryIntent>,
        scoped_event_tx: Option<tokio::sync::mpsc::Sender<meerkat_core::ScopedAgentEvent>>,
        exact_operation: Option<crate::runtime::FlowOperationCustody>,
        /// The run's role targets; the actor admits them before anything is
        /// written. `None` runs every step role-wide.
        role_targets: Option<Arc<crate::run::FlowRoleTargets>>,
    },
    CancelFlow {
        run_id: RunId,
    },
    FlowStatus {
        run_id: RunId,
    },
    Spawn {
        spec: Box<crate::runtime::SpawnMemberSpec>,
        spawn_source: crate::runtime::SpawnSource,
        owner_context: Option<crate::runtime::CanonicalOpsOwnerContext>,
    },
    /// Declarative spawn-if-absent. Constructed by
    /// `MobHandle::ensure_member` (runtime/handle.rs:2291) and matched in
    /// `MobHandle::execute_machine_command` (runtime/handle.rs:864);
    /// surfaced on the RPC `mob.ensure_member` verb
    /// (crates/meerkat-rpc/src/handlers/mob.rs:1707).
    EnsureMember {
        spec: Box<crate::runtime::SpawnMemberSpec>,
    },
    /// Declarative drive-toward-desired roster. Constructed by
    /// `MobHandle::reconcile` (runtime/handle.rs:2317) and matched at
    /// runtime/handle.rs:868.
    Reconcile {
        desired: Vec<crate::runtime::SpawnMemberSpec>,
        options: crate::runtime::ReconcileOptions,
    },
    /// Filtered roster listing. Constructed by
    /// `MobHandle::list_members_matching` (runtime/handle.rs:2336) and
    /// matched at runtime/handle.rs:872.
    ListMembersMatching {
        filter: Box<crate::runtime::MemberFilter>,
    },
    Retire {
        agent_identity: AgentIdentity,
    },
    Respawn {
        agent_identity: AgentIdentity,
        initial_message: Option<meerkat_core::types::ContentInput>,
        successor_spec: Option<Box<crate::runtime::SpawnMemberSpec>>,
    },
    RetireAll,
    /// Submit a unit of work to a mob member. Fence-token freshness,
    /// work-origin legality (External vs Internal), external-addressability,
    /// live-runtime membership, and phase gates are owned by the `MobMachine`
    /// DSL — there is no shell-side branching on `spec.origin`. Boxed:
    /// `WorkSpec` already carries `ContentInput`, and
    /// adding render/handling metadata directly in the enum would widen the
    /// `MobMachineCommand` size for every other variant (every
    /// `MobHandle::execute_machine_command` call site captures this enum in
    /// a future).
    SubmitWork(Box<SubmitWorkCommand>),
    /// Per-unit cancellation. Always refused with
    /// `MobError::WorkCancellationUnsupported`: nothing is cancelled.
    CancelWork {
        work_ref: WorkRef,
    },
    /// Cancel all in-flight work for a mob member, validated by fence token.
    CancelAllWork {
        runtime_id: AgentRuntimeId,
        fence_token: FenceToken,
    },
    Stop {
        /// Leave every member's current run running
        /// ([`crate::StopOptions::leave_runs_running`]).
        leave_runs_running: bool,
    },
    Resume {
        deadline: meerkat_core::time_compat::Instant,
    },
    Complete,
    Reset,
    Destroy,
    RosterSnapshot,
    ListMembers,
    ListMembersIncludingRetiring,
    ListAllMembers,
    MemberStatus {
        agent_identity: AgentIdentity,
    },
    GetIdentityIntent {
        agent_identity: AgentIdentity,
    },
    GetIdentityConvergenceStatus {
        agent_identity: AgentIdentity,
    },
    AdoptMemberIdentityDeclaration {
        request: Box<crate::identity::AdoptMemberIdentityDeclaration>,
    },
    ApplyMemberToolDeclaration {
        request: Box<crate::identity::ApplyMemberToolDeclaration>,
    },
    ResolveIdentityConvergenceBlock {
        request: Box<crate::identity::ResolveIdentityConvergenceBlock>,
    },
    ConcludeObjective {
        agent_identity: AgentIdentity,
        objective_id: meerkat_core::interaction::ObjectiveId,
        outcome: String,
    },
    SubscribeAgentEvents {
        agent_identity: AgentIdentity,
        cursor: meerkat_core::comms::SessionEventCursor,
    },
    SubscribeAllAgentEvents,
    SubscribeMobEvents {
        config: crate::runtime::MobEventRouterConfig,
    },
    PollEvents {
        after_cursor: u64,
        limit: usize,
    },
    ReplayAllEvents,
    RecordOperatorActionProvenance {
        tool_name: String,
        authority_context: meerkat_core::service::MobToolAuthorityContext,
    },
    GetMember {
        agent_identity: AgentIdentity,
    },
    #[cfg(test)]
    FlowTrackerCounts,
    #[cfg(test)]
    OrchestratorSnapshot,
    #[cfg(test)]
    LifecycleSnapshot,
    #[cfg(test)]
    LifecycleNotificationBurst {
        count: usize,
        message: String,
    },
    #[cfg(test)]
    DslT2Snapshot,
    SetSpawnPolicy {
        policy: Option<Arc<dyn crate::runtime::SpawnPolicy>>,
    },
    Shutdown {
        /// Caller-owned bound for the Shutdown's waits (`ShutdownOptions`).
        deadline: Option<meerkat_core::time_compat::Instant>,
        /// What the Shutdown does with inputs still queued behind a member's
        /// running turn (`ShutdownOptions`).
        queued_inputs: crate::runtime::QueuedInputsOnShutdown,
    },
    ForceCancel {
        agent_identity: AgentIdentity,
    },
    /// Wire a local member to a peer target. D-track-b (#14) lands the
    /// producer-wiring handler that authorizes and applies this command;
    /// until then the handler returns `MobError::Internal`. Carried in
    /// the command surface so the public `MobHandle::wire` method stays
    /// on the one top-level machine-command seam.
    Wire {
        local: AgentIdentity,
        target: crate::runtime::PeerTarget,
    },
    /// Materialize many local-member wiring edges through one actor command.
    ///
    /// This is shell batching for dense topology reconciliation. Each edge
    /// still lowers into the MobMachine-owned `WireMembers` input; the command
    /// only coalesces validation, actor queuing, comms side effects, and
    /// projection/event fanout.
    WireMembersBatch {
        edges: Vec<(AgentIdentity, AgentIdentity)>,
    },
    /// Unwire a local member from a peer target. Mirror of `Wire`.
    Unwire {
        local: AgentIdentity,
        target: crate::runtime::PeerTarget,
    },
}

/// Runtime-shell acknowledgement policy for an admitted SubmitWork command.
///
/// This does not decide whether the mob machine accepts the transition. It only
/// selects how long the runtime actor waits while realizing the admitted effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SubmitWorkAckMode {
    /// Return once the turn has been accepted by the runtime/session ingress.
    IngressAccepted,
    /// Require exact runtime input admission, including for an autonomous
    /// member. Unlike inbox acceptance, this carries scoped terminal custody.
    ExactInputAccepted,
    /// Return after the member turn completes.
    TurnCompleted,
}

pub(crate) use crate::machines::mob_machine::WorkContentAttribution;

/// Payload for [`MobMachineCommand::SubmitWork`].
pub(crate) struct SubmitWorkCommand {
    pub runtime_id: AgentRuntimeId,
    pub fence_token: FenceToken,
    /// The member session this submit was scoped to, when the caller bound
    /// one (see [`crate::runtime::MemberDeliveryScope`]). Generated SubmitWork
    /// authority refuses the admission as `StaleSessionBinding` when the
    /// member's current session binding differs; it never retargets.
    pub expected_session_id: Option<meerkat_core::types::SessionId>,
    pub work_ref: WorkRef,
    pub spec: WorkSpec,
    pub handling_mode: meerkat_core::types::HandlingMode,
    pub external_delivery_identity: Option<crate::store::MobExternalDeliveryIdentity>,
    pub turn_metadata: Option<meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata>,
    pub event_tx:
        Option<tokio::sync::mpsc::Sender<meerkat_core::EventEnvelope<meerkat_core::AgentEvent>>>,
    pub completion_tx: Option<crate::runtime::ExactTurnCompletionSender>,
    pub bounded_result_spec: Option<crate::runtime::BoundedResultSpec>,
    pub llm_identity_applied_tx: Option<crate::runtime::MemberTurnLlmIdentityAppliedSender>,
    pub ack_mode: SubmitWorkAckMode,
    pub content_attribution: WorkContentAttribution,
}

#[allow(clippy::large_enum_variant)]
pub(crate) enum MobMachineCommandResult {
    Unit,
    /// Result for `Stop` (#1500): what the stop did to each member.
    Stopped(crate::runtime::stop_report::MobStopReport),
    WireMembersBatchReport(crate::runtime::MobWireMembersBatchReport),
    RunId(RunId),
    WorkReceipt {
        work_ref: WorkRef,
        /// The member session's canonical admission of the work's input,
        /// when the member's runtime admitted it before the delivery
        /// answered.
        admission: Option<crate::runtime::MemberInputAdmission>,
    },
    FlowStatus(Option<MobRun>),
    SpawnReceipt(crate::runtime::MemberSpawnReceipt),
    /// Result for `EnsureMember`. T4a seam.
    #[allow(dead_code)]
    EnsureMember(crate::runtime::EnsureMemberOutcome),
    /// Result for `Reconcile`. Boxed to keep the enum compact. T4a seam.
    #[allow(dead_code)]
    Reconcile(Box<crate::runtime::ReconcileReport>),
    Respawn(Result<crate::MemberRespawnReceipt, crate::MobRespawnError>),
    DestroyReport(crate::runtime::MobDestroyReport),
    RosterSnapshot(Roster),
    ListMembers(Vec<MobMemberListEntry>),
    ListMembersIncludingRetiring(Vec<MobMemberListEntry>),
    ListAllMembers(Vec<RosterEntry>),
    MemberStatus(crate::runtime::MobMemberSnapshot),
    IdentityIntent(
        Box<crate::identity::IdentityStoredObservation<crate::identity::IdentityIntentRecord>>,
    ),
    IdentityConvergenceStatus(
        crate::identity::IdentityStoredObservation<crate::identity::IdentityConvergenceStatus>,
    ),
    AdoptMemberIdentityDeclaration(crate::identity::AdoptMemberIdentityDeclarationResult),
    ApplyMemberToolDeclaration(crate::identity::ApplyMemberToolDeclarationResult),
    ResolveIdentityConvergenceBlock(crate::identity::ResolveIdentityConvergenceBlockResult),
    #[allow(dead_code)]
    Bool(bool),
    AgentEventSubscription(crate::runtime::AgentEventSubscription),
    AllAgentEventStreams(Vec<(AgentIdentity, meerkat_core::EventStream)>),
    MobEventRouter(crate::runtime::MobEventRouterHandle),
    MobEvents(Vec<crate::event::MobEvent>),
    GetMember(Option<RosterEntry>),
    #[cfg(test)]
    FlowTrackerCounts((usize, usize)),
    #[cfg(test)]
    OrchestratorSnapshot(MobOrchestratorSnapshot),
    #[cfg(test)]
    LifecycleSnapshot(MobLifecycleSnapshot),
    #[cfg(test)]
    LifecycleNotificationBurst,
    #[cfg(test)]
    DslT2Snapshot(crate::runtime::MobDslT2Snapshot),
}

#[doc(hidden)]
#[must_use]
pub fn canonical_mob_machine_command_manifest() -> IndexSet<&'static str> {
    canonical_mob_machine_command_input_variant_manifest()
        .into_iter()
        .map(|variant| variant.as_str())
        .collect()
}

#[doc(hidden)]
#[must_use]
pub fn canonical_mob_machine_command_input_variant_manifest() -> IndexSet<MobMachineInputVariant> {
    canonical_mob_machine_command_classifications()
        .into_iter()
        .flat_map(|record| record.classification.catalog_input_variants())
        .collect()
}

#[doc(hidden)]
#[must_use]
pub fn canonical_mob_machine_runtime_internal_manifest() -> IndexSet<&'static str> {
    canonical_mob_machine_runtime_internal_input_variant_manifest()
        .into_iter()
        .map(|variant| variant.as_str())
        .collect()
}

#[doc(hidden)]
#[must_use]
pub fn canonical_mob_machine_runtime_internal_input_variant_manifest()
-> IndexSet<MobMachineInputVariant> {
    canonical_mob_machine_runtime_internal_classifications()
        .iter()
        .map(|record| record.input.input_variant())
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MobMachineCommandClassification {
    CatalogInput(MobMachineCatalogInput),
    CatalogInputs(&'static [MobMachineCatalogInput]),
    ShellMechanic(MobMachineShellMechanicReason),
}

impl MobMachineCommandClassification {
    #[must_use]
    pub fn catalog_inputs(self) -> Vec<MobMachineCatalogInput> {
        match self {
            Self::CatalogInput(input) => vec![input],
            Self::CatalogInputs(inputs) => inputs.to_vec(),
            Self::ShellMechanic(_) => Vec::new(),
        }
    }

    #[must_use]
    pub fn catalog_input_variants(self) -> Vec<MobMachineInputVariant> {
        self.catalog_inputs()
            .into_iter()
            .map(MobMachineCatalogInput::input_variant)
            .collect()
    }
}

impl MobMachineCommandVariant {
    #[must_use]
    pub const fn catalog_input(self) -> Option<MobMachineCatalogInput> {
        match self {
            Self::GetIdentityIntent
            | Self::GetIdentityConvergenceStatus
            | Self::AdoptMemberIdentityDeclaration
            | Self::ApplyMemberToolDeclaration
            | Self::ResolveIdentityConvergenceBlock => None,
            #[cfg(test)]
            Self::FlowTrackerCounts
            | Self::OrchestratorSnapshot
            | Self::LifecycleSnapshot
            | Self::LifecycleNotificationBurst
            | Self::DslT2Snapshot
            | Self::PreviewRunFlowAdmission
            | Self::ListMembersMatching
            | Self::Wire
            | Self::WireMembersBatch
            | Self::Unwire => None,
            #[cfg(not(test))]
            Self::PreviewRunFlowAdmission
            | Self::ListMembersMatching
            | Self::Wire
            | Self::WireMembersBatch
            | Self::Unwire => None,
            Self::RunFlow => Some(MobMachineCatalogInput::RunFlow),
            Self::CancelFlow => Some(MobMachineCatalogInput::CancelFlow),
            Self::FlowStatus => Some(MobMachineCatalogInput::FlowStatus),
            Self::Spawn => Some(MobMachineCatalogInput::CommitSpawnMembership),
            Self::EnsureMember => Some(MobMachineCatalogInput::EnsureMember),
            Self::Reconcile => Some(MobMachineCatalogInput::Reconcile),
            Self::Retire => Some(MobMachineCatalogInput::Retire),
            Self::Respawn => Some(MobMachineCatalogInput::Respawn),
            Self::RetireAll => Some(MobMachineCatalogInput::RetireAll),
            Self::SubmitWork => Some(MobMachineCatalogInput::SubmitWork),
            Self::CancelWork => Some(MobMachineCatalogInput::CancelWork),
            Self::CancelAllWork => Some(MobMachineCatalogInput::CancelAllWork),
            Self::Stop => Some(MobMachineCatalogInput::Stop),
            Self::Resume => Some(MobMachineCatalogInput::Resume),
            Self::Complete => Some(MobMachineCatalogInput::Complete),
            Self::Reset => Some(MobMachineCatalogInput::Reset),
            Self::Destroy => Some(MobMachineCatalogInput::Destroy),
            Self::RosterSnapshot => Some(MobMachineCatalogInput::RosterSnapshot),
            Self::ListMembers => Some(MobMachineCatalogInput::ListMembers),
            Self::ListMembersIncludingRetiring => {
                Some(MobMachineCatalogInput::ListMembersIncludingRetiring)
            }
            Self::ListAllMembers => Some(MobMachineCatalogInput::ListAllMembers),
            Self::MemberStatus => Some(MobMachineCatalogInput::MemberStatus),
            Self::ConcludeObjective => Some(MobMachineCatalogInput::ConcludeObjective),
            Self::SubscribeAgentEvents => Some(MobMachineCatalogInput::SubscribeAgentEvents),
            Self::SubscribeAllAgentEvents => Some(MobMachineCatalogInput::SubscribeAllAgentEvents),
            Self::SubscribeMobEvents => Some(MobMachineCatalogInput::SubscribeMobEvents),
            Self::PollEvents => Some(MobMachineCatalogInput::PollEvents),
            Self::ReplayAllEvents => Some(MobMachineCatalogInput::ReplayAllEvents),
            Self::RecordOperatorActionProvenance => {
                Some(MobMachineCatalogInput::RecordOperatorActionProvenance)
            }
            Self::GetMember => Some(MobMachineCatalogInput::GetMember),
            Self::SetSpawnPolicy => Some(MobMachineCatalogInput::SetSpawnPolicy),
            Self::Shutdown => Some(MobMachineCatalogInput::Shutdown),
            Self::ForceCancel => Some(MobMachineCatalogInput::ForceCancel),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MobMachineShellMechanicReason {
    TestInspection,
    AdmissionPreflight,
    FilteredRosterProjection,
    ProducerWiringBridge,
    IdentityProjection,
    IdentityMutation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MobMachineRuntimeInternalReason {
    DefinitionEpochAuthority,
    EventObservationAuthority,
    FlowProjectionAuthority,
    RuntimeRejectionFeedback,
    SurfaceResultClassificationAuthority,
    SpawnProfileAuthority,
    OperatorScopeAdmissionAuthority,
    OwnerBridgeSessionAuthority,
    SpawnPolicyFeedbackAuthority,
    SessionIngressDetachFeedback,
    SessionIngressDetachRequest,
    StartupKickoffLifecycle,
    TeardownPendingSpawnDrain,
    /// Whole-Mob shutdown supplies raw lifecycle/residue observations for an
    /// exact autonomous-member incarnation; MobMachine alone decides whether
    /// shutdown must interrupt it or may skip a terminal retry anchor.
    ShutdownLifecycleAuthority,
    RetireIdempotencyAuthority,
    SupervisorAuthority,
    TrustHandoffAuthority,
    CoordinationBoardAuthority,
    AdaptiveFlowAuthority,
    /// Spawn-exec ladder sub-steps (`BeginSpawnExec`, `CommitSpawnActivation`,
    /// `AbortSpawnExec`) that the runtime drives internally inside
    /// `finalize_spawn_*`. The membership-establishing `CommitSpawnMembership`
    /// step is the surfaced spawn command target; these three are internal
    /// phase transitions with no independent surface command or runtime probe.
    SpawnExecLadderAuthority,
    /// Live execution observations are sampled by the actor while realizing
    /// `MemberStatus`; they are machine inputs, but not independent public
    /// commands. The machine remains the sole owner of health classification.
    MemberProgressObservationAuthority,
    /// Public retire carries only a stable identity. The actor drives this
    /// internal classifier so MobMachine can authorize cancellation for one
    /// exact committed runtime/generation/pending-session incarnation, or
    /// preserve a pending later incarnation when no committed member exists.
    RetirePendingSpawnDispositionAuthority,
    ObjectiveOwnerBindingAuthority,
    /// Exact placed-spawn carrier deletion authorization and resolution. The
    /// runtime drives this internal two-step protocol while recovering or
    /// retiring a remote member; no public command may bypass its persisted
    /// operation/phase witness.
    PlacedCarrierCleanupAuthority,
    /// Multi-host (§6.1): member-host bind lifecycle (begin/commit/rebound/
    /// refresh/revoke) driven by the runtime's bind handshake realization —
    /// no surface command exists until the phase-7 surfaces land.
    HostBindingAuthority,
    /// Multi-host (§6.2, D4): cross-host pending Install window
    /// (record/resolve/rollback) plus ephemeral synchronous pre-unwire Remove
    /// authorization, driven by wiring realization.
    RouteInstallObligationAuthority,
    /// Multi-host (§18 O2): remote turn-directive outcome custody
    /// (record/commit/resolve/ack/dispose), driven by flow persistence, the
    /// outcome pump, and host-release teardown.
    RemoteTurnObligationAuthority,
    /// Multi-host placed-completion outcome custody and lifecycle quiescence
    /// (record/cancel/resolve/close/ack/dispose/begin/end), driven by work
    /// dispatch, reconciliation, and lifecycle teardown. These are internal
    /// protocol transitions, not independent surface commands.
    PlacedCompletionObligationAuthority,
    /// Multi-host placed-kickoff outcome custody (start/resolve/reject/ack/
    /// dispose), driven by the placement path and the recovery reconciler.
    /// These are internal protocol transitions, not independent surface
    /// commands.
    PlacedKickoffObligationAuthority,
    /// Multi-host (§6.5/§8): principal control-scope grant lifecycle,
    /// driven by the runtime until the `mob/grant_scopes`/`mob/revoke_scopes`
    /// surfaces land in phase 5.
    OperatorGrantAuthority,
    /// Multi-host (§15 R6): member-operator upcall admission, driven by the
    /// comms upcall consumer from the verified envelope facts.
    MemberOperatorAdmissionAuthority,
    /// Attempt-fenced internal stages driven by the public Resume operation.
    ExplicitResumeAuthority,
    /// A scoped retire names one member incarnation through its delivery
    /// scope. The actor drives this classifier in the same command as the
    /// step it guards, so MobMachine alone decides whether the scope's
    /// incarnation is current, gone, or replaced.
    RetireAtScopeAuthority,
    /// Machine-owned member residency (Dormant, Waking, Live): the build
    /// seed, the per-member boot verdict and its seal, the wake verdict, the
    /// peer-notice disposition, the dormant seat, the host's preparation
    /// carry-out and the rotation seat. The actor and the wake paths drive
    /// them; none is an independent public command.
    MemberResidencyAuthority,
    /// Identity entries: the adoption of a legacy member as an entry, driven
    /// by the handle's adoption after it observed the member's spawn row,
    /// the agent lane's member admission, driven by the actor's command
    /// admission for every agent-lane command addressed to a member, and the
    /// declared apply's verdicts, seal and archived session release, driven
    /// by the handle's apply of a declared roster. None is an independent
    /// public command.
    IdentityEntryAuthority,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MobMachineCommandClassificationRecord {
    pub command: MobMachineCommandVariant,
    pub classification: MobMachineCommandClassification,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MobMachineRuntimeInternalClassificationRecord {
    pub input: MobMachineCatalogInput,
    pub reason: MobMachineRuntimeInternalReason,
}

const MOB_MACHINE_RUNTIME_INTERNAL_CLASSIFICATIONS:
    &[MobMachineRuntimeInternalClassificationRecord] = &[
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AdvanceDefinitionEpoch,
        reason: MobMachineRuntimeInternalReason::DefinitionEpochAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::BeginSpawnExec,
        reason: MobMachineRuntimeInternalReason::SpawnExecLadderAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::CommitSpawnActivation,
        reason: MobMachineRuntimeInternalReason::SpawnExecLadderAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ObserveMemberProgress,
        reason: MobMachineRuntimeInternalReason::MemberProgressObservationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::BindObjectiveOwner,
        reason: MobMachineRuntimeInternalReason::ObjectiveOwnerBindingAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AbortSpawnExec,
        reason: MobMachineRuntimeInternalReason::SpawnExecLadderAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AuthorizePlacedCarrierCleanup,
        reason: MobMachineRuntimeInternalReason::PlacedCarrierCleanupAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ResolvePlacedCarrierCleanup,
        reason: MobMachineRuntimeInternalReason::PlacedCarrierCleanupAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::SubscribeStructuralEvents,
        reason: MobMachineRuntimeInternalReason::EventObservationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AuthorizeMobEventRouterMemberSubscription,
        reason: MobMachineRuntimeInternalReason::EventObservationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AuthorizeMobEventRouterMemberRemoval,
        reason: MobMachineRuntimeInternalReason::EventObservationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::PollEventsStrict,
        reason: MobMachineRuntimeInternalReason::EventObservationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AuthorizeFlowFrameReducerCommand,
        reason: MobMachineRuntimeInternalReason::FlowProjectionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AuthorizeFlowRunReducerCommand,
        reason: MobMachineRuntimeInternalReason::FlowProjectionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AuthorizeLoopIterationReducerCommand,
        reason: MobMachineRuntimeInternalReason::FlowProjectionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::CreateFrameSeed,
        reason: MobMachineRuntimeInternalReason::FlowProjectionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::CreateLoopSeed,
        reason: MobMachineRuntimeInternalReason::FlowProjectionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::CreateRunSeed,
        reason: MobMachineRuntimeInternalReason::FlowProjectionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ClassifyFlowRunTerminality,
        reason: MobMachineRuntimeInternalReason::FlowProjectionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ClassifyFlowStepAdmission,
        reason: MobMachineRuntimeInternalReason::FlowProjectionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ClassifyFlowStepTerminality,
        reason: MobMachineRuntimeInternalReason::FlowProjectionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ClassifyFlowFrameTerminalStatus,
        reason: MobMachineRuntimeInternalReason::FlowProjectionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ClassifyScheduledFlowRecovery,
        reason: MobMachineRuntimeInternalReason::SurfaceResultClassificationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ClassifyFlowRunPublicResult,
        reason: MobMachineRuntimeInternalReason::SurfaceResultClassificationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordLoopBodyFrameCompleted,
        reason: MobMachineRuntimeInternalReason::FlowProjectionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordLoopUntilConditionFailed,
        reason: MobMachineRuntimeInternalReason::FlowProjectionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordLoopUntilConditionMet,
        reason: MobMachineRuntimeInternalReason::FlowProjectionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ResolveSubmitWorkRejection,
        reason: MobMachineRuntimeInternalReason::RuntimeRejectionFeedback,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ResolveRuntimeBindingRefusal,
        reason: MobMachineRuntimeInternalReason::RuntimeRejectionFeedback,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ResolveRuntimeIngressRefusal,
        reason: MobMachineRuntimeInternalReason::RuntimeRejectionFeedback,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ResolveRuntimeRetireRefusal,
        reason: MobMachineRuntimeInternalReason::RuntimeRejectionFeedback,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RetryRuntimeRetire,
        reason: MobMachineRuntimeInternalReason::RuntimeRejectionFeedback,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordRemoteMemberRuntimeRetired,
        reason: MobMachineRuntimeInternalReason::RetireIdempotencyAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordRemoteMemberSupervisorRevoked,
        reason: MobMachineRuntimeInternalReason::RetireIdempotencyAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ResolveCancelAllWorkRejection,
        reason: MobMachineRuntimeInternalReason::RuntimeRejectionFeedback,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ClassifySpawnManyFailure,
        reason: MobMachineRuntimeInternalReason::SurfaceResultClassificationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // Flow topology edge admission is decided by MobMachine from the
        // shell's pure rule-match witness; the flow engine drives this input
        // during step execution, so it is a runtime-internal flow-projection
        // authority input (like the loop until-condition feedback inputs),
        // not a surface command.
        input: MobMachineCatalogInput::ResolveFlowDelegationEdgeAdmission,
        reason: MobMachineRuntimeInternalReason::FlowProjectionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // Remote-member runtime observation terminality is decided by
        // MobMachine from the bridge consumer's pure wire-state observation
        // during respawn/destroy cleanup — a runtime-internal observation
        // classification authority, not a surface command.
        input: MobMachineCatalogInput::ClassifyRemoteMemberRuntimeObservation,
        reason: MobMachineRuntimeInternalReason::SurfaceResultClassificationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // Spawn-member operator admission is composed by MobMachine from the
        // tool surface's pure scope/privileged-arg observations; the tool
        // surface drives this as a spawn-profile authority input, not a
        // standalone surface command.
        input: MobMachineCatalogInput::ResolveSpawnMemberAdmission,
        reason: MobMachineRuntimeInternalReason::SpawnProfileAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // Per-mob operator admission for current-mob tools is decided by
        // MobMachine from the tool surface's pure manage-scope observation;
        // the tool surface drives this as an operator-scope admission input,
        // not a standalone surface command.
        input: MobMachineCatalogInput::ResolveCurrentMobAdmission,
        reason: MobMachineRuntimeInternalReason::OperatorScopeAdmissionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // Observe/retire admission for one member is decided by MobMachine
        // from the tool surface's manage-scope and spawner-ownership
        // observations; driven by the tool surface, not a standalone command.
        input: MobMachineCatalogInput::ResolveOwnedMemberAdmission,
        reason: MobMachineRuntimeInternalReason::OperatorScopeAdmissionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // Coarse spawn-tool admission for the spawn-member tool surfaces is
        // decided by MobMachine, which composes the disjunction from the tool
        // surface's TWO raw observations (can_manage_mob,
        // spawn_profile_scope_present); the tool surface drives this as an
        // operator-scope admission input, not a standalone surface command.
        input: MobMachineCatalogInput::ResolveSpawnToolAdmission,
        reason: MobMachineRuntimeInternalReason::OperatorScopeAdmissionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // Operator create-mob admission is decided by MobMachine from the tool
        // surface's pure create-mobs capability observation; the tool surface
        // drives this as an operator-scope admission input, not a standalone
        // surface command.
        input: MobMachineCatalogInput::ResolveCreateMobAdmission,
        reason: MobMachineRuntimeInternalReason::OperatorScopeAdmissionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // Operator profile-mutation admission is decided by MobMachine from the
        // tool surface's pure mutate-profiles capability observation; the tool
        // surface drives this as an operator-scope admission input, not a
        // standalone surface command.
        input: MobMachineCatalogInput::ResolveProfileMutationAdmission,
        reason: MobMachineRuntimeInternalReason::OperatorScopeAdmissionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // Within-mob member-operation eligibility (spawn finalization, peer
        // messaging, respawn finalization) is decided by MobMachine from its
        // own lifecycle phase plus the destroy_admitted marker — a
        // runtime-internal eligibility classification authority driven by the
        // actor, not a surface command.
        input: MobMachineCatalogInput::ClassifyMemberOperationEligibility,
        reason: MobMachineRuntimeInternalReason::SurfaceResultClassificationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // Stable-identity retire commands cannot classify a pending spawn from
        // roster projection. The actor drives this internal observation and
        // consumes the machine's exact incarnation-scoped structural verdict.
        input: MobMachineCatalogInput::ClassifyRetirePendingSpawnDisposition,
        reason: MobMachineRuntimeInternalReason::RetirePendingSpawnDispositionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // Bridge-rejection recovery class is decided by MobMachine from the
        // bridge consumer's pure wire rejection-cause observation during
        // supervisor (re)authorization — a runtime-internal observation
        // classification authority, not a surface command.
        input: MobMachineCatalogInput::ClassifyBridgeRejectionRecovery,
        reason: MobMachineRuntimeInternalReason::SurfaceResultClassificationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // Pending-supervisor-acceptance class is decided by MobMachine from the
        // actor's pure wire rejection-cause observation while re-verifying an
        // already-accepted remote peer during supervisor rotation — a
        // runtime-internal observation classification authority, not a surface
        // command.
        input: MobMachineCatalogInput::ClassifyPendingSupervisorAcceptance,
        reason: MobMachineRuntimeInternalReason::SurfaceResultClassificationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // Identity convergence is a pure classification of caller-supplied
        // fresh facts. The actor consumes one obligation and separately mints
        // the target-local CAS permit; this input persists no observation
        // mirror and is never an independent public command.
        input: MobMachineCatalogInput::ClassifyIdentityReconciliation,
        reason: MobMachineRuntimeInternalReason::SurfaceResultClassificationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AuthorizeSpawnProfile,
        reason: MobMachineRuntimeInternalReason::SpawnProfileAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::BindOwnerBridgeSession,
        reason: MobMachineRuntimeInternalReason::OwnerBridgeSessionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // The host's keep of a mob past the archive of its owner session:
        // the handle sends it for the host's explicit release, never as a
        // public command of its own.
        input: MobMachineCatalogInput::ClearOwnerArchiveCleanup,
        reason: MobMachineRuntimeInternalReason::OwnerBridgeSessionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // The record that a member's operation owner ended: the actor sends
        // it around the verbs that end an owner, never as a public command
        // of its own.
        input: MobMachineCatalogInput::MarkMemberOperationOwnerEnded,
        reason: MobMachineRuntimeInternalReason::OwnerBridgeSessionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // The removal of that record when the end it was made for was not
        // applied.
        input: MobMachineCatalogInput::UnmarkMemberOperationOwnerEnded,
        reason: MobMachineRuntimeInternalReason::OwnerBridgeSessionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // The host's release of a member from its operation owner: the
        // actor sends it for the host's release of the member.
        input: MobMachineCatalogInput::ReleaseMemberOperationOwner,
        reason: MobMachineRuntimeInternalReason::OwnerBridgeSessionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // The explicit resume's record of a member it found without a live
        // session, marked as one whose operation owner ended: the actor
        // sends it during an explicit resume, never as a public command of
        // its own.
        input: MobMachineCatalogInput::RecordExplicitResumeMemberOperationOwnerEndedDormant,
        reason: MobMachineRuntimeInternalReason::ExplicitResumeAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ClassifyMemberWait,
        reason: MobMachineRuntimeInternalReason::SpawnProfileAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ResolveSpawnPolicy,
        reason: MobMachineRuntimeInternalReason::SpawnPolicyFeedbackAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RetireAbsent,
        reason: MobMachineRuntimeInternalReason::RetireIdempotencyAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ResolveAutonomousShutdownMemberAction,
        reason: MobMachineRuntimeInternalReason::ShutdownLifecycleAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RequestPendingSessionIngressDetachForMobDestroy,
        reason: MobMachineRuntimeInternalReason::SessionIngressDetachRequest,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::SessionIngressDetachedForMobDestroy,
        reason: MobMachineRuntimeInternalReason::SessionIngressDetachFeedback,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::SessionIngressDetachFailedForMobDestroy,
        reason: MobMachineRuntimeInternalReason::SessionIngressDetachFeedback,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::KickoffMarkPending,
        reason: MobMachineRuntimeInternalReason::StartupKickoffLifecycle,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::KickoffMarkStarting,
        reason: MobMachineRuntimeInternalReason::StartupKickoffLifecycle,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::StartupMarkReady,
        reason: MobMachineRuntimeInternalReason::StartupKickoffLifecycle,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::KickoffResolveStarted,
        reason: MobMachineRuntimeInternalReason::StartupKickoffLifecycle,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::KickoffResolveCallbackPending,
        reason: MobMachineRuntimeInternalReason::StartupKickoffLifecycle,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::KickoffResolveFailed,
        reason: MobMachineRuntimeInternalReason::StartupKickoffLifecycle,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::KickoffCancelRequested,
        reason: MobMachineRuntimeInternalReason::StartupKickoffLifecycle,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::KickoffClear,
        reason: MobMachineRuntimeInternalReason::StartupKickoffLifecycle,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::KickoffQuiesced,
        reason: MobMachineRuntimeInternalReason::StartupKickoffLifecycle,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::CancelPendingSpawn,
        reason: MobMachineRuntimeInternalReason::TeardownPendingSpawnDrain,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RegisterMemberPeer,
        reason: MobMachineRuntimeInternalReason::TrustHandoffAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AuthorizeMemberPeerRebind,
        reason: MobMachineRuntimeInternalReason::TrustHandoffAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AuthorizeMemberPeerOverlay,
        reason: MobMachineRuntimeInternalReason::TrustHandoffAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AuthorizeMemberTrustWiring,
        reason: MobMachineRuntimeInternalReason::TrustHandoffAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AuthorizeMemberTrustUnwiring,
        reason: MobMachineRuntimeInternalReason::TrustHandoffAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AuthorizeMemberTrustCleanup,
        reason: MobMachineRuntimeInternalReason::TrustHandoffAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AuthorizeMemberTrustCleanupObserved,
        reason: MobMachineRuntimeInternalReason::TrustHandoffAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AuthorizeMemberEndpointMigrationTrustCleanup,
        reason: MobMachineRuntimeInternalReason::TrustHandoffAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AuthorizeRetiringMemberPeerOverlayCleanup,
        reason: MobMachineRuntimeInternalReason::TrustHandoffAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AuthorizeRetiringMemberTrustCleanupObserved,
        reason: MobMachineRuntimeInternalReason::TrustHandoffAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::CleanupRetiringMemberWiring,
        reason: MobMachineRuntimeInternalReason::TrustHandoffAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RestoreRetiringMemberWiring,
        reason: MobMachineRuntimeInternalReason::TrustHandoffAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AuthorizeExternalPeerReciprocalTrust,
        reason: MobMachineRuntimeInternalReason::TrustHandoffAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AuthorizeExternalPeerReciprocalTrustRemoval,
        reason: MobMachineRuntimeInternalReason::TrustHandoffAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::CleanupRetiringExternalPeer,
        reason: MobMachineRuntimeInternalReason::TrustHandoffAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RestoreRetiringExternalPeer,
        reason: MobMachineRuntimeInternalReason::TrustHandoffAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::CleanupRetiringExternalPeerObservedAbsent,
        reason: MobMachineRuntimeInternalReason::TrustHandoffAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RestoreRetiringExternalPeerObservedAbsent,
        reason: MobMachineRuntimeInternalReason::TrustHandoffAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AdmitSupervisorRotation,
        reason: MobMachineRuntimeInternalReason::SupervisorAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ProvisionSupervisorAuthority,
        reason: MobMachineRuntimeInternalReason::SupervisorAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordSupervisorPendingRotation,
        reason: MobMachineRuntimeInternalReason::SupervisorAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::CommitSupervisorRotation,
        reason: MobMachineRuntimeInternalReason::SupervisorAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ClearSupervisorAuthorityForDestroy,
        reason: MobMachineRuntimeInternalReason::SupervisorAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RestoreSupervisorAuthorityAfterDestroyRollback,
        reason: MobMachineRuntimeInternalReason::SupervisorAuthority,
    },
    // Dogma row R044: machine-owned trust-install-before-authorization-
    // terminality obligation window for supervisor-bridge recipients.
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordPendingRecipientTrust,
        reason: MobMachineRuntimeInternalReason::TrustHandoffAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ResolvePendingRecipientTrust,
        reason: MobMachineRuntimeInternalReason::TrustHandoffAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RollbackPendingRecipientTrust,
        reason: MobMachineRuntimeInternalReason::TrustHandoffAuthority,
    },
    // Multi-host mobs (§6/§15/§18): all phase-1 inputs are runtime-internal;
    // the operator surfaces (mob/bind_host, mob/grant_scopes, ...) land in
    // later phases and will reclassify the command-backed subset then.
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::BeginHostBind,
        reason: MobMachineRuntimeInternalReason::HostBindingAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::CommitHostBind,
        reason: MobMachineRuntimeInternalReason::HostBindingAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::HostRebound,
        reason: MobMachineRuntimeInternalReason::HostBindingAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // The actor publishes a successfully compare-promoted durable placed
        // carrier generation into MobMachine before any G2 work can route.
        // This is an internal host-binding authority step, not an independent
        // public surface command.
        input: MobMachineCatalogInput::PromoteCommittedPlacedSpawnCarrierBinding,
        reason: MobMachineRuntimeInternalReason::HostBindingAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RefreshHostCapabilities,
        reason: MobMachineRuntimeInternalReason::HostBindingAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RevokeHost,
        reason: MobMachineRuntimeInternalReason::HostBindingAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // The materialization failure recorder is a rung of the spawn-exec
        // ladder (keeps MaterializePending for retry), driven by the
        // materialization realization.
        input: MobMachineCatalogInput::RecordMemberMaterializationFailure,
        reason: MobMachineRuntimeInternalReason::SpawnExecLadderAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordRouteInstall,
        reason: MobMachineRuntimeInternalReason::RouteInstallObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AuthorizeRouteRemovalBeforeUnwire,
        reason: MobMachineRuntimeInternalReason::RouteInstallObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ResolveRouteInstall,
        reason: MobMachineRuntimeInternalReason::RouteInstallObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RollbackRouteInstall,
        reason: MobMachineRuntimeInternalReason::RouteInstallObligationAuthority,
    },
    // Placed-member external edges: the same Record / synchronous pre-unwire
    // Authorize / Resolve / Rollback obligation quartet, driven only by the
    // actor while realizing `ExternalRouteInstallRequested` over the host
    // bridge (wire/unwire of a placed member, the route drains, recovery).
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordExternalRouteInstall,
        reason: MobMachineRuntimeInternalReason::RouteInstallObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AuthorizeExternalRouteRemovalBeforeUnwire,
        reason: MobMachineRuntimeInternalReason::RouteInstallObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ResolveExternalRouteInstall,
        reason: MobMachineRuntimeInternalReason::RouteInstallObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RollbackExternalRouteInstall,
        reason: MobMachineRuntimeInternalReason::RouteInstallObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordRemoteTurnObligation,
        reason: MobMachineRuntimeInternalReason::RemoteTurnObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AbortRemoteTurnObligation,
        reason: MobMachineRuntimeInternalReason::RemoteTurnObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::CommitRemoteTurnOutcome,
        reason: MobMachineRuntimeInternalReason::RemoteTurnObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ResolveRemoteTurnObligation,
        reason: MobMachineRuntimeInternalReason::RemoteTurnObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AcknowledgeRemoteTurnOutcome,
        reason: MobMachineRuntimeInternalReason::RemoteTurnObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::DisposeRemoteTurnObligation,
        reason: MobMachineRuntimeInternalReason::RemoteTurnObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordPlacedCompletionObligation,
        reason: MobMachineRuntimeInternalReason::PlacedCompletionObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RequestPlacedCompletionCancellation,
        reason: MobMachineRuntimeInternalReason::PlacedCompletionObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ResolvePlacedCompletionOutcome,
        reason: MobMachineRuntimeInternalReason::PlacedCompletionObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ClosePlacedCompletionOutcome,
        reason: MobMachineRuntimeInternalReason::PlacedCompletionObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AcknowledgePlacedCompletionOutcome,
        reason: MobMachineRuntimeInternalReason::PlacedCompletionObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::DisposePlacedCompletionOutcome,
        reason: MobMachineRuntimeInternalReason::PlacedCompletionObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::BeginPlacedCompletionLifecycleQuiesce,
        reason: MobMachineRuntimeInternalReason::PlacedCompletionObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::EndPlacedCompletionLifecycleQuiesce,
        reason: MobMachineRuntimeInternalReason::PlacedCompletionObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::StartPlacedKickoff,
        reason: MobMachineRuntimeInternalReason::PlacedKickoffObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ResolvePlacedKickoffStarted,
        reason: MobMachineRuntimeInternalReason::PlacedKickoffObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ResolvePlacedKickoffCallbackPending,
        reason: MobMachineRuntimeInternalReason::PlacedKickoffObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ResolvePlacedKickoffFailed,
        reason: MobMachineRuntimeInternalReason::PlacedKickoffObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ResolvePlacedKickoffCancelled,
        reason: MobMachineRuntimeInternalReason::PlacedKickoffObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RejectPlacedKickoffBeforeAdmission,
        reason: MobMachineRuntimeInternalReason::PlacedKickoffObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AcknowledgePlacedKickoffOutcome,
        reason: MobMachineRuntimeInternalReason::PlacedKickoffObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::DisposePlacedKickoffObligation,
        reason: MobMachineRuntimeInternalReason::PlacedKickoffObligationAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::GrantOperatorScopes,
        reason: MobMachineRuntimeInternalReason::OperatorGrantAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RevokeOperatorScopes,
        reason: MobMachineRuntimeInternalReason::OperatorGrantAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ResolveMemberOperatorAdmission,
        reason: MobMachineRuntimeInternalReason::MemberOperatorAdmissionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // Flow-step dispatch classification is driven by the flow engine
        // during step execution, like the other flow-projection inputs.
        input: MobMachineCatalogInput::ClassifyFlowStepDispatch,
        reason: MobMachineRuntimeInternalReason::FlowProjectionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordCoordinationWorkIntent,
        reason: MobMachineRuntimeInternalReason::CoordinationBoardAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordCoordinationResourceClaim,
        reason: MobMachineRuntimeInternalReason::CoordinationBoardAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::UpdateCoordinationWorkIntentStatus,
        reason: MobMachineRuntimeInternalReason::CoordinationBoardAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::UpdateCoordinationResourceClaimStatus,
        reason: MobMachineRuntimeInternalReason::CoordinationBoardAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ObserveCoordinationResourceClaimOverlap,
        reason: MobMachineRuntimeInternalReason::CoordinationBoardAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // Duplicate-member admission probe is decided by MobMachine from its own
        // roster/binding/pending-spawn authority; the actor drives it as a
        // read-only spawn-profile authority input before staging a spawn.
        input: MobMachineCatalogInput::ProbeMemberAdmission,
        reason: MobMachineRuntimeInternalReason::SpawnProfileAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // Respawn replacement generation is computed by MobMachine from the
        // machine-owned per-identity generation counter; the actor drives this
        // read-only spawn-profile authority input during respawn handling.
        input: MobMachineCatalogInput::ComputeRespawnGeneration,
        reason: MobMachineRuntimeInternalReason::SpawnProfileAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // MobMachine classifies each settled attempt from its fault, retry
        // count, deadline and cancellation observations at dispatch.
        input: MobMachineCatalogInput::ClassifyStepOutputFault,
        reason: MobMachineRuntimeInternalReason::FlowProjectionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // Supervisor escalation request (with an eligible target) is owned by
        // MobMachine; the supervisor flow drives this as a supervisor-authority
        // input from its pure eligible-candidate projection.
        input: MobMachineCatalogInput::EscalateToSupervisor,
        reason: MobMachineRuntimeInternalReason::SupervisorAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // No-eligible-target supervisor escalation is owned by MobMachine, which
        // emits the typed failure; the supervisor flow drives this as a
        // supervisor-authority input when no eligible candidate exists.
        input: MobMachineCatalogInput::EscalateToSupervisorNoEligibleTarget,
        reason: MobMachineRuntimeInternalReason::SupervisorAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // Topology edge verdict is decided by MobMachine, which applies the
        // default-policy fallback to the shell's pure rule-match witness; the
        // flow engine drives this runtime-internal flow-projection authority
        // input during delegation-edge resolution.
        input: MobMachineCatalogInput::EvaluateTopologyEdge,
        reason: MobMachineRuntimeInternalReason::FlowProjectionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // External-member rebind capability is recorded by MobMachine at spawn
        // mint / recovery / peer-only-resume-rebind; the actor/builder drives
        // this read-only spawn-profile authority input so the external-member
        // projection reads machine state instead of deriving from a token.
        input: MobMachineCatalogInput::SetExternalMemberRebindCapability,
        reason: MobMachineRuntimeInternalReason::SpawnProfileAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // Hard turn-timeout detach-vs-cancel disposition is decided by MobMachine
        // from the machine-owned orphan budget; the turn executor drives this
        // runtime-internal flow-projection authority input on timeout.
        input: MobMachineCatalogInput::ClassifyTurnTimeoutDisposition,
        reason: MobMachineRuntimeInternalReason::FlowProjectionAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // Orphan budget is machine state seeded once at build time from the
        // definition limits; the builder drives this read-only spawn-profile
        // authority input to seed the budget before any timeout classification.
        input: MobMachineCatalogInput::SeedOrphanBudget,
        reason: MobMachineRuntimeInternalReason::SpawnProfileAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::InitializeAdaptiveRun,
        reason: MobMachineRuntimeInternalReason::AdaptiveFlowAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordPlanningDecision,
        reason: MobMachineRuntimeInternalReason::AdaptiveFlowAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordPlanRejected,
        reason: MobMachineRuntimeInternalReason::AdaptiveFlowAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ResolveLayerAdmission,
        reason: MobMachineRuntimeInternalReason::AdaptiveFlowAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordLayerProvisioned,
        reason: MobMachineRuntimeInternalReason::AdaptiveFlowAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordLayerRunStarted,
        reason: MobMachineRuntimeInternalReason::AdaptiveFlowAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::IngestLayerTerminal,
        reason: MobMachineRuntimeInternalReason::AdaptiveFlowAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordLayerSetupFault,
        reason: MobMachineRuntimeInternalReason::AdaptiveFlowAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordLayerInterrupted,
        reason: MobMachineRuntimeInternalReason::AdaptiveFlowAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordLayerResultValidated,
        reason: MobMachineRuntimeInternalReason::AdaptiveFlowAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordLayerResultInvalid,
        reason: MobMachineRuntimeInternalReason::AdaptiveFlowAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordLayerMobDestroyed,
        reason: MobMachineRuntimeInternalReason::AdaptiveFlowAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordLayerMobRetained,
        reason: MobMachineRuntimeInternalReason::AdaptiveFlowAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordCleanupResolved,
        reason: MobMachineRuntimeInternalReason::AdaptiveFlowAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordBodyEvidenceMissing,
        reason: MobMachineRuntimeInternalReason::AdaptiveFlowAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ResolveAdaptiveFinish,
        reason: MobMachineRuntimeInternalReason::AdaptiveFlowAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RequestAdaptiveCancel,
        reason: MobMachineRuntimeInternalReason::AdaptiveFlowAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordDeadlineObserved,
        reason: MobMachineRuntimeInternalReason::AdaptiveFlowAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::BeginExplicitResume,
        reason: MobMachineRuntimeInternalReason::ExplicitResumeAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::CancelExplicitResume,
        reason: MobMachineRuntimeInternalReason::ExplicitResumeAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::SettleExplicitResumePreparation,
        reason: MobMachineRuntimeInternalReason::ExplicitResumeAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AuthorizeExplicitResumeMember,
        reason: MobMachineRuntimeInternalReason::ExplicitResumeAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ClassifyExplicitResumeMemberLive,
        reason: MobMachineRuntimeInternalReason::ExplicitResumeAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ClassifyExplicitResumeMemberOutcome,
        reason: MobMachineRuntimeInternalReason::ExplicitResumeAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::SettleExplicitResumeMember,
        reason: MobMachineRuntimeInternalReason::ExplicitResumeAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::BeginExplicitResumeReadiness,
        reason: MobMachineRuntimeInternalReason::ExplicitResumeAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::SettleExplicitResumeReadiness,
        reason: MobMachineRuntimeInternalReason::ExplicitResumeAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::BeginExplicitResumeTopology,
        reason: MobMachineRuntimeInternalReason::ExplicitResumeAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::SettleExplicitResumeTopology,
        reason: MobMachineRuntimeInternalReason::ExplicitResumeAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::BeginExplicitResumeCleanup,
        reason: MobMachineRuntimeInternalReason::ExplicitResumeAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::SettleExplicitResumeCleanup,
        reason: MobMachineRuntimeInternalReason::ExplicitResumeAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::FinishExplicitResume,
        reason: MobMachineRuntimeInternalReason::ExplicitResumeAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RetireAtScope,
        reason: MobMachineRuntimeInternalReason::RetireAtScopeAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::SeedMemberResidency,
        reason: MobMachineRuntimeInternalReason::MemberResidencyAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::WakeMember,
        reason: MobMachineRuntimeInternalReason::MemberResidencyAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ResolvePeerWakeAdmission,
        reason: MobMachineRuntimeInternalReason::MemberResidencyAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::PlanBootMaterialization,
        reason: MobMachineRuntimeInternalReason::MemberResidencyAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::SealBootMaterializationPlan,
        reason: MobMachineRuntimeInternalReason::MemberResidencyAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ClassifyPeerNotice,
        reason: MobMachineRuntimeInternalReason::MemberResidencyAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::CommitDormantSeat,
        reason: MobMachineRuntimeInternalReason::MemberResidencyAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ResolveMemberHostPreparation,
        reason: MobMachineRuntimeInternalReason::MemberResidencyAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ResolveMemberBuildPreparation,
        reason: MobMachineRuntimeInternalReason::MemberResidencyAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::BeginMemberRotation,
        reason: MobMachineRuntimeInternalReason::MemberResidencyAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::CommitMemberRotation,
        reason: MobMachineRuntimeInternalReason::MemberResidencyAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ClassifyMemberRelease,
        reason: MobMachineRuntimeInternalReason::MemberResidencyAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ClassifyMemberBuildDelivery,
        reason: MobMachineRuntimeInternalReason::MemberResidencyAuthority,
    },
    // The close of a member's release: the actor applies its begin in the
    // step that starts the close and one of its two ends in the close's
    // commit. None is a surface command.
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::BeginMemberReleaseClose,
        reason: MobMachineRuntimeInternalReason::MemberResidencyAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ResolveMemberReleaseClosed,
        reason: MobMachineRuntimeInternalReason::MemberResidencyAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::EndMemberReleaseClose,
        reason: MobMachineRuntimeInternalReason::MemberResidencyAuthority,
    },
    // The quiesce a placed member's host runs for the member's retirement:
    // the actor applies its begin in the step that starts the stage and its
    // outcome in the step that ends it, and the retiring member's trust
    // cleanups require that outcome. Neither is a surface command.
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::BeginPlacedMemberRetirementQuiesce,
        reason: MobMachineRuntimeInternalReason::TrustHandoffAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ResolvePlacedMemberRetirementQuiesce,
        reason: MobMachineRuntimeInternalReason::TrustHandoffAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AdoptLegacyIdentityEntry,
        reason: MobMachineRuntimeInternalReason::IdentityEntryAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ResolveAgentLaneMemberAdmission,
        reason: MobMachineRuntimeInternalReason::IdentityEntryAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::DeclareIdentityEntry,
        reason: MobMachineRuntimeInternalReason::IdentityEntryAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::SealDeclaredRoster,
        reason: MobMachineRuntimeInternalReason::IdentityEntryAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ForgetArchivedSession,
        reason: MobMachineRuntimeInternalReason::IdentityEntryAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::OpenDeclaredApply,
        reason: MobMachineRuntimeInternalReason::IdentityEntryAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::CloseDeclaredApply,
        reason: MobMachineRuntimeInternalReason::IdentityEntryAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        // The reset's preflight admission is decided by MobMachine from the
        // reset's guards but its empty roster; the actor probes it before the
        // retirement batch that empties the roster. Not a surface command.
        input: MobMachineCatalogInput::AdmitReset,
        reason: MobMachineRuntimeInternalReason::SurfaceResultClassificationAuthority,
    },
    // Identity changes (0.9.9): a change's admission and the record of each
    // new store-owned entry in the change's commit step, the host's changes
    // hold, one identity's removal, archive and unarchive, and the host's
    // preparation (a held construction's start, a settle and an attempt's
    // end). The handle and the actor decide them; none is a surface command.
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AdmitIdentityChange,
        reason: MobMachineRuntimeInternalReason::IdentityEntryAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordCreatedIdentityEntry,
        reason: MobMachineRuntimeInternalReason::IdentityEntryAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::SetIdentityChangesHeld,
        reason: MobMachineRuntimeInternalReason::IdentityEntryAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RemoveIdentityEntry,
        reason: MobMachineRuntimeInternalReason::IdentityEntryAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ArchiveIdentityEntry,
        reason: MobMachineRuntimeInternalReason::IdentityEntryAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::UnarchiveIdentityEntry,
        reason: MobMachineRuntimeInternalReason::IdentityEntryAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::BeginPreparationConstruction,
        reason: MobMachineRuntimeInternalReason::IdentityEntryAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::SettleHostPreparation,
        reason: MobMachineRuntimeInternalReason::IdentityEntryAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::EndPreparationConstruction,
        reason: MobMachineRuntimeInternalReason::IdentityEntryAuthority,
    },
    // The one-entry unlist of a roster-owned identity (0.9.9), decided in
    // the actor's step for the handle's unlist. Not a surface command.
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::UnlistIdentityEntry,
        reason: MobMachineRuntimeInternalReason::IdentityEntryAuthority,
    },
    // A host's takeover of a declared entry (0.9.11), decided in the identity
    // reconciler's step before it retires or materializes the member. Not a
    // surface command.
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::TakeOverIdentityEntry,
        reason: MobMachineRuntimeInternalReason::IdentityEntryAuthority,
    },
    // Owned edges (0.9.11): an identity change's declaration and end of an
    // owned edge and a policy reload's end of one, decided in the actor's
    // steps, and a plain unwire's admission, decided before the unwire. None
    // is a surface command.
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::DeclareOwnedIdentityEdge,
        reason: MobMachineRuntimeInternalReason::IdentityEntryAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::EndOwnedIdentityEdge,
        reason: MobMachineRuntimeInternalReason::IdentityEntryAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AdmitMemberUnwire,
        reason: MobMachineRuntimeInternalReason::IdentityEntryAuthority,
    },
    // Adoption into store custody (0.9.11), decided in the actor's change
    // step for the handle's adoption. Not a surface command.
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AdoptIdentityIntoStore,
        reason: MobMachineRuntimeInternalReason::IdentityEntryAuthority,
    },
    // The downgrade cycle (0.9.11), decided in the actor's purge and import
    // steps for the handle's purge and import. Not surface commands.
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::PurgeIdentityRows,
        reason: MobMachineRuntimeInternalReason::IdentityEntryAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ImportIdentityRecord,
        reason: MobMachineRuntimeInternalReason::IdentityEntryAuthority,
    },
    // An owned edge's realization, a pure verdict a seat, a spawn and a
    // realization pass read before their wire, and the import's
    // restoration of an owned edge its restored record holds (0.9.11),
    // decided in the actor's steps. Not surface commands.
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::AdmitOwnedEdgeRealization,
        reason: MobMachineRuntimeInternalReason::IdentityEntryAuthority,
    },
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RestoreOwnedIdentityEdge,
        reason: MobMachineRuntimeInternalReason::IdentityEntryAuthority,
    },
    // A member build's tool dispatch admission (0.9.11), decided by
    // MobMachine from the raw observations of the build's lineage and of the
    // host customizer's answer; the step that seats or rebuilds the member
    // drives it as a build input of the member, not a surface command.
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::ResolveMemberDispatchAdmission,
        reason: MobMachineRuntimeInternalReason::SpawnProfileAuthority,
    },
    // The record of a member incarnation whose lineage runs under a tool
    // dispatch admission (0.9.11): the seat that requires it applies it with
    // its seat commit, and the replay of a spawn row that carries it applies
    // it again; neither is a surface command.
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordMemberDispatchAdmissionLineage,
        reason: MobMachineRuntimeInternalReason::SpawnProfileAuthority,
    },
    // The record of a fork-derived member's lineage root for operator
    // instructions (0.9.15): the fork's seat applies it with its seat
    // commit, and the replay of a spawn row that carries the root applies it
    // again; neither is a surface command.
    MobMachineRuntimeInternalClassificationRecord {
        input: MobMachineCatalogInput::RecordMemberInstructionLineage,
        reason: MobMachineRuntimeInternalReason::SpawnProfileAuthority,
    },
];

#[doc(hidden)]
#[must_use]
pub fn canonical_mob_machine_command_classifications() -> Vec<MobMachineCommandClassificationRecord>
{
    MobMachineCommand::command_variant_manifest()
        .iter()
        .copied()
        .map(|variant| MobMachineCommandClassificationRecord {
            command: variant,
            classification: mob_machine_command_classification(variant),
        })
        .collect()
}

#[doc(hidden)]
#[must_use]
pub const fn canonical_mob_machine_runtime_internal_classifications()
-> &'static [MobMachineRuntimeInternalClassificationRecord] {
    MOB_MACHINE_RUNTIME_INTERNAL_CLASSIFICATIONS
}

const fn mob_machine_command_classification(
    variant: MobMachineCommandVariant,
) -> MobMachineCommandClassification {
    match variant {
        #[cfg(test)]
        MobMachineCommandVariant::FlowTrackerCounts
        | MobMachineCommandVariant::OrchestratorSnapshot
        | MobMachineCommandVariant::LifecycleSnapshot
        | MobMachineCommandVariant::LifecycleNotificationBurst
        | MobMachineCommandVariant::DslT2Snapshot => {
            MobMachineCommandClassification::ShellMechanic(
                MobMachineShellMechanicReason::TestInspection,
            )
        }
        MobMachineCommandVariant::PreviewRunFlowAdmission => {
            MobMachineCommandClassification::ShellMechanic(
                MobMachineShellMechanicReason::AdmissionPreflight,
            )
        }
        MobMachineCommandVariant::ListMembersMatching => {
            MobMachineCommandClassification::ShellMechanic(
                MobMachineShellMechanicReason::FilteredRosterProjection,
            )
        }
        MobMachineCommandVariant::GetIdentityIntent
        | MobMachineCommandVariant::GetIdentityConvergenceStatus => {
            MobMachineCommandClassification::ShellMechanic(
                MobMachineShellMechanicReason::IdentityProjection,
            )
        }
        MobMachineCommandVariant::AdoptMemberIdentityDeclaration
        | MobMachineCommandVariant::ApplyMemberToolDeclaration
        | MobMachineCommandVariant::ResolveIdentityConvergenceBlock => {
            MobMachineCommandClassification::ShellMechanic(
                MobMachineShellMechanicReason::IdentityMutation,
            )
        }
        MobMachineCommandVariant::Wire => MobMachineCommandClassification::CatalogInputs(&[
            MobMachineCatalogInput::WireMembers,
            MobMachineCatalogInput::WireExternalPeer,
        ]),
        MobMachineCommandVariant::WireMembersBatch => {
            MobMachineCommandClassification::CatalogInput(
                MobMachineCatalogInput::WireMembersWithTrust,
            )
        }
        MobMachineCommandVariant::Unwire => MobMachineCommandClassification::CatalogInputs(&[
            MobMachineCatalogInput::UnwireMembers,
            MobMachineCatalogInput::UnwireExternalPeer,
        ]),
        MobMachineCommandVariant::RunFlow => {
            MobMachineCommandClassification::CatalogInput(MobMachineCatalogInput::RunFlow)
        }
        MobMachineCommandVariant::CancelFlow => {
            MobMachineCommandClassification::CatalogInput(MobMachineCatalogInput::CancelFlow)
        }
        MobMachineCommandVariant::FlowStatus => {
            MobMachineCommandClassification::CatalogInput(MobMachineCatalogInput::FlowStatus)
        }
        MobMachineCommandVariant::Spawn => {
            // The public spawn command drives the spawn-exec ladder; its
            // membership-establishing step (`CommitSpawnMembership`) is the
            // surfaced catalog target. The other ladder steps are runtime
            // internal (see `MOB_MACHINE_RUNTIME_INTERNAL_CLASSIFICATIONS`).
            MobMachineCommandClassification::CatalogInput(
                MobMachineCatalogInput::CommitSpawnMembership,
            )
        }
        MobMachineCommandVariant::EnsureMember => {
            MobMachineCommandClassification::CatalogInput(MobMachineCatalogInput::EnsureMember)
        }
        MobMachineCommandVariant::Reconcile => {
            MobMachineCommandClassification::CatalogInput(MobMachineCatalogInput::Reconcile)
        }
        MobMachineCommandVariant::Retire => {
            MobMachineCommandClassification::CatalogInput(MobMachineCatalogInput::Retire)
        }
        MobMachineCommandVariant::Respawn => {
            MobMachineCommandClassification::CatalogInput(MobMachineCatalogInput::Respawn)
        }
        MobMachineCommandVariant::RetireAll => {
            MobMachineCommandClassification::CatalogInput(MobMachineCatalogInput::RetireAll)
        }
        MobMachineCommandVariant::SubmitWork => {
            MobMachineCommandClassification::CatalogInput(MobMachineCatalogInput::SubmitWork)
        }
        MobMachineCommandVariant::CancelWork => {
            MobMachineCommandClassification::CatalogInput(MobMachineCatalogInput::CancelWork)
        }
        MobMachineCommandVariant::CancelAllWork => {
            MobMachineCommandClassification::CatalogInput(MobMachineCatalogInput::CancelAllWork)
        }
        MobMachineCommandVariant::Stop => {
            MobMachineCommandClassification::CatalogInput(MobMachineCatalogInput::Stop)
        }
        MobMachineCommandVariant::Resume => {
            MobMachineCommandClassification::CatalogInput(MobMachineCatalogInput::Resume)
        }
        MobMachineCommandVariant::Complete => {
            MobMachineCommandClassification::CatalogInput(MobMachineCatalogInput::Complete)
        }
        MobMachineCommandVariant::Reset => {
            MobMachineCommandClassification::CatalogInput(MobMachineCatalogInput::Reset)
        }
        MobMachineCommandVariant::Destroy => {
            MobMachineCommandClassification::CatalogInput(MobMachineCatalogInput::Destroy)
        }
        MobMachineCommandVariant::RosterSnapshot => {
            MobMachineCommandClassification::CatalogInput(MobMachineCatalogInput::RosterSnapshot)
        }
        MobMachineCommandVariant::ListMembers => {
            MobMachineCommandClassification::CatalogInput(MobMachineCatalogInput::ListMembers)
        }
        MobMachineCommandVariant::ListMembersIncludingRetiring => {
            MobMachineCommandClassification::CatalogInput(
                MobMachineCatalogInput::ListMembersIncludingRetiring,
            )
        }
        MobMachineCommandVariant::ListAllMembers => {
            MobMachineCommandClassification::CatalogInput(MobMachineCatalogInput::ListAllMembers)
        }
        MobMachineCommandVariant::MemberStatus => {
            MobMachineCommandClassification::CatalogInput(MobMachineCatalogInput::MemberStatus)
        }
        MobMachineCommandVariant::ConcludeObjective => {
            MobMachineCommandClassification::CatalogInput(MobMachineCatalogInput::ConcludeObjective)
        }
        MobMachineCommandVariant::SubscribeAgentEvents => {
            MobMachineCommandClassification::CatalogInput(
                MobMachineCatalogInput::SubscribeAgentEvents,
            )
        }
        MobMachineCommandVariant::SubscribeAllAgentEvents => {
            MobMachineCommandClassification::CatalogInput(
                MobMachineCatalogInput::SubscribeAllAgentEvents,
            )
        }
        MobMachineCommandVariant::SubscribeMobEvents => {
            MobMachineCommandClassification::CatalogInput(
                MobMachineCatalogInput::SubscribeMobEvents,
            )
        }
        MobMachineCommandVariant::PollEvents => {
            MobMachineCommandClassification::CatalogInput(MobMachineCatalogInput::PollEvents)
        }
        MobMachineCommandVariant::ReplayAllEvents => {
            MobMachineCommandClassification::CatalogInput(MobMachineCatalogInput::ReplayAllEvents)
        }
        MobMachineCommandVariant::RecordOperatorActionProvenance => {
            MobMachineCommandClassification::CatalogInput(
                MobMachineCatalogInput::RecordOperatorActionProvenance,
            )
        }
        MobMachineCommandVariant::GetMember => {
            MobMachineCommandClassification::CatalogInput(MobMachineCatalogInput::GetMember)
        }
        MobMachineCommandVariant::SetSpawnPolicy => {
            MobMachineCommandClassification::CatalogInput(MobMachineCatalogInput::SetSpawnPolicy)
        }
        MobMachineCommandVariant::Shutdown => {
            MobMachineCommandClassification::CatalogInput(MobMachineCatalogInput::Shutdown)
        }
        MobMachineCommandVariant::ForceCancel => {
            MobMachineCommandClassification::CatalogInput(MobMachineCatalogInput::ForceCancel)
        }
    }
}
