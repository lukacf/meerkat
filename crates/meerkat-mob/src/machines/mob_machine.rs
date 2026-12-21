#![allow(clippy::too_many_arguments)]

//! MobMachine — DSL-generated canonical state.
//!
//! The generated `MobMachineState` is the machine-owned portion of mob state.
//! It covers lifecycle phase, roster membership, run tracking, spawn tracking,
//! and coordinator binding. Shell infrastructure (channels, stores, services,
//! handles, etc.) is NOT modeled here.

pub use crate::identity::{
    IdentityAuthorityCondition, IdentityExternalCeremonyCondition, IdentityExternalTrustCondition,
    IdentityInitialDeliveryCondition, IdentityLeaseCondition, IdentityReceiptCondition,
    IdentityReconcileDecision, IdentityReplacementCondition, IdentityResourceCondition,
    IdentitySessionCondition,
};
use meerkat_machine_schema::catalog::dsl::OptionValueExt;
pub use meerkat_machine_schema::catalog::dsl::mob_machine::{
    AdaptiveDecisionKind, AdaptiveLayerAdmissionKind, AdaptiveLayerDispositionKind,
    AdaptiveLayerPhase, AdaptiveLayerSetupFaultKind, AdaptiveRunPhase, AdaptiveStopReason,
    ExternalMemberRebindCapability, FlowFrameReducerCommandKind, FlowRunPublicResultClassKind,
    FlowRunReducerCommandKind, LoopIterationReducerCommandKind, MemberAdmissionVerdictKind,
    MemberHealthClass, MemberProgressEventKind, MobLifecycleJournalKind,
    PlacedCompletionLifecycleIntentKind, PolicyDecision, ResumeMemberOutcomeDisposition,
    RetireAtScopeVerdictKind, SpawnExecPhase, StepFaultDispositionKind, StepOutputFaultKind,
    SupervisorEscalationFailureCause, TurnTimeoutDisposition, WorkContentAttribution,
};
// Member residency (Dormant / Waking / Live): the schema's own types, one
// definition for both instantiations of the machine.
pub use meerkat_machine_schema::catalog::dsl::mob_machine::{
    BootMaterializationKind, CompositionAuthorityKind, MemberBootObligationCause,
    MemberMaterializationLossCause, MemberMaterializationPhase,
    MemberMaterializationReleaseOutcome, MemberRecoveryObligationKind, MemberReleaseVerdict,
    MemberRestorePolicyKind, MemberWakeAbandonCause, MemberWakeAbandonKind, MemberWakeCause,
    MemberWakeFeedbackVerdict, MemberWakeRefusalKind, MemberWakeRetryableKind,
    MemberWakeVerdictKind, PeerInputClass, PeerNoticeDisposition, PeerTransportKind,
    PlacedRetirementQuiesce, RuntimeEpochId,
};
// A seated member's unrestored custody restore and the cause it met: the
// schema's own types, one definition for both instantiations of the machine.
pub use meerkat_machine_schema::catalog::dsl::mob_machine::{
    MemberCustodyCauseKind, MemberCustodyRestoreKind,
};
// Identity entries, and the presence of a created entry's row the boot's
// scan recovers: the schema's own types, one definition for both
// instantiations of the machine.
pub use meerkat_machine_schema::catalog::dsl::mob_machine::{
    AgentLaneMemberAdmissionKind, IdentityEntryOrigin, LegacyIdentityEntryAdoptionKind,
    RecoveredPresence,
};
// Identity changes (0.9.9): a change's receipt and consent as its commit
// step observed them, its admission verdict, and the verdict of a new
// store-owned entry's record. The schema's own types, one definition for
// both instantiations of the machine.
pub use meerkat_machine_schema::catalog::dsl::mob_machine::{
    CreatedIdentityRecordVerdict, IdentityChangeAdmissionKind, IdentityChangeConsentKind,
    IdentityChangeReceiptKind, IdentityEntryChangeKind, IdentityEntryChangeVerdict,
};
// Host preparation (0.9.9): the verdicts of a held construction's start, of
// a settle and of an attempt's end, and how an attempt ended. The schema's
// own types, one definition for both instantiations of the machine.
pub use meerkat_machine_schema::catalog::dsl::mob_machine::{
    ConstructionEndKind, ConstructionEndVerdict, PreparationConstructionVerdict,
    PreparationSettleVerdict,
};
// Rotation targets and the refusal reason of a fresh-life respawn: the
// schema's own types, one definition for both instantiations of the machine.
pub use meerkat_machine_schema::catalog::dsl::mob_machine::{RespawnRefusalReason, RotationTarget};
// The declared apply: unseated causes, host preparation causes, declared
// placements, verdicts, the seal's verdict, why an archived session record
// is let go, the kind of a host's first-boot request, the verdict of an
// apply's opening, of a one-entry unlist and of a host's adoption over an
// entry. The schema's own types, one definition for both instantiations of
// the machine.
pub use meerkat_machine_schema::catalog::dsl::mob_machine::{
    ArchivedSessionForgetReason, DeclaredApplyOpenVerdict, DeclaredRosterSealVerdict,
    EntryPlacementKind, FirstBootRequestKind, HostAdoptionEntryVerdict, HostPreparationCause,
    IdentityEntryVerdict, UnlistEntryVerdict, UnseatedEntryCause,
};
// Owned edges (0.9.11): why an owned edge ends, and the verdicts of a
// declaration, of an end, of a plain unwire's admission, of a realization and
// of an import's restoration. The schema's own types, one definition for both
// instantiations of the machine.
pub use meerkat_machine_schema::catalog::dsl::mob_machine::{
    MemberUnwireAdmission, OwnedEdgeDeclareVerdict, OwnedEdgeEndCause, OwnedEdgeEndVerdict,
    OwnedEdgeRealization, OwnedEdgeRestoreVerdict,
};
// Adoption into store custody (0.9.11): its source, its verdict and why an
// identity is not adoptable. The schema's own types, one definition for both
// instantiations of the machine.
pub use meerkat_machine_schema::catalog::dsl::mob_machine::{
    IdentityAdoptionSource, IdentityAdoptionVerdict, IdentityNotAdoptableReason,
};
// The downgrade cycle (0.9.11): the purge's verdict, an imported record's
// kind and its name's row, and the record's verdict. The schema's own types,
// one definition for both instantiations of the machine.
pub use meerkat_machine_schema::catalog::dsl::mob_machine::{
    IdentityImportVerdict, IdentityRowsPurgeVerdict, ImportedRecordKind, ImportedRowState,
};
// Operator instructions: a record's slot effect and target kind, why a
// member's delivery is blocked or deferred, why a write is refused, and the
// target predicate the machine's helper states (for a member that is not
// fork-derived, and with the member's fork lineage root). The schema's own
// types, one definition for both instantiations of the machine.
pub use meerkat_machine_schema::catalog::dsl::mob_machine::{
    InstructionEffect, InstructionTargetKind, MemberInstructionBlock, MemberInstructionDeferReason,
    OperatorInstructionRefusal, operator_instruction_target_applies,
    operator_instruction_target_applies_to_lineage,
};
// A member build's tool dispatch admission: what the shell observed of the
// build's lineage, what the host's customizer derived, and the verdict. The
// schema's own types, one definition for both instantiations of the machine.
pub use meerkat_machine_schema::catalog::dsl::mob_machine::{
    MemberDispatchAdmissionHostAnswer, MemberDispatchAdmissionLineage,
    MemberDispatchAdmissionVerdict,
};

pub type MobToolCallerProvenance = meerkat_core::service::MobToolCallerProvenance;
pub type OpaquePrincipalToken = meerkat_core::service::OpaquePrincipalToken;

// ---------------------------------------------------------------------------
// Bridging newtypes
// ---------------------------------------------------------------------------
//
// These types bridge between the DSL's flat representation and the real mob
// domain types in `crate::ids`. The DSL needs Ord+Hash+Clone for Set/Map;
// these newtypes satisfy that while providing From/Into mappings.

#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct ResumeAttemptId(pub String);

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct ResumeMemberBinding {
    pub agent_runtime_id: AgentRuntimeId,
    pub fence_token: FenceToken,
    pub session_id: SessionId,
    pub definition_epoch: u64,
}

impl Default for ResumeMemberBinding {
    fn default() -> Self {
        Self {
            agent_runtime_id: AgentRuntimeId(String::new()),
            fence_token: FenceToken(0),
            session_id: SessionId(String::new()),
            definition_epoch: 0,
        }
    }
}

/// Bridging type for agent identity. Maps to `crate::ids::AgentIdentity`.
/// `Default` is required by the `OptionValueExt::get("value")` unwrap path
/// used in the operator-instruction arms that record a member target, as the
/// schema's own bridging `AgentIdentity` derives it.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct AgentIdentity(pub String);

impl<T: Into<String>> From<T> for AgentIdentity {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

/// Canonical peer identity for respawn topology-restore feedback. Local
/// member edges use `AgentIdentity`; external peer edges use `PeerId`, not the
/// display-only peer name.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct RespawnTopologyPeerId(pub String);

impl<T: Into<String>> From<T> for RespawnTopologyPeerId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

/// Bridging type for agent runtime ID. Maps to `crate::ids::AgentRuntimeId`.
///
/// The real `AgentRuntimeId` is a struct `{ identity: AgentIdentity, generation: Generation }`.
/// The DSL uses a single string key `"identity:generation"` for Set/Map operations.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct AgentRuntimeId(pub String);

impl<T: Into<String>> From<T> for AgentRuntimeId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

/// Bridging type for adaptive run identity.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct AdaptiveRunId(pub String);

impl<T: Into<String>> From<T> for AdaptiveRunId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

/// Bridging type for adaptive layer identity.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct AdaptiveLayerId(pub String);

impl<T: Into<String>> From<T> for AdaptiveLayerId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

/// Bridging type for mob id. Maps to `crate::ids::MobId`.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct MobId(pub String);

impl<T: Into<String>> From<T> for MobId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

impl MobId {
    pub fn from_domain(id: &crate::ids::MobId) -> Self {
        Self(id.to_string())
    }
}
impl AgentRuntimeId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Bridging type for fence token. Maps to `crate::ids::FenceToken`.
/// `Default` is required by the `OptionValueExt::get("value")` unwrap path
/// used in the multi-host remote retire/release arms.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct FenceToken(pub u64);

impl From<u64> for FenceToken {
    fn from(v: u64) -> Self {
        Self(v)
    }
}

/// Bridging type for generation counter. Maps to `crate::ids::Generation`.
/// `Default` is required by the `OptionValueExt::get("value")` unwrap path
/// used in the multi-host remote retire/release arms.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct Generation(pub u64);

impl From<u64> for Generation {
    fn from(v: u64) -> Self {
        Self(v)
    }
}

/// Stable controller-minted id for one durable placed-spawn attempt.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct PlacedSpawnId(pub String);

/// Carrier phase expected by an exact cleanup compare-delete.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub enum PlacedSpawnCarrierExpectedPhase {
    #[default]
    Pending,
    Committed,
}

/// Exact machine-owned cleanup authority for a durable carrier row.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct PlacedCarrierCleanupObligation {
    pub agent_identity: AgentIdentity,
    pub spawn_id: PlacedSpawnId,
    pub generation: Generation,
    pub fence_token: FenceToken,
    pub provision_operation_id: String,
    pub operation_owner_session_id: SessionId,
    pub expected_phase: PlacedSpawnCarrierExpectedPhase,
}

impl Default for PlacedCarrierCleanupObligation {
    fn default() -> Self {
        Self {
            agent_identity: AgentIdentity(String::new()),
            spawn_id: PlacedSpawnId::default(),
            generation: Generation::default(),
            fence_token: FenceToken::default(),
            provision_operation_id: String::new(),
            operation_owner_session_id: SessionId::default(),
            expected_phase: PlacedSpawnCarrierExpectedPhase::default(),
        }
    }
}

/// Bridging type for work reference. Maps to `crate::ids::WorkRef`.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct WorkId(pub String);

impl<T: Into<String>> From<T> for WorkId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

/// Bridging type for flow run identity. Maps to `crate::ids::RunId`.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct RunId(pub String);

impl<T: Into<String>> From<T> for RunId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

/// Bridging type for frame identity. Maps to `crate::ids::FrameId`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct FrameId(pub String);

impl<T: Into<String>> From<T> for FrameId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}
impl FrameId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Bridging type for loop instance identity. Maps to `crate::ids::LoopInstanceId`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct LoopInstanceId(pub String);

impl<T: Into<String>> From<T> for LoopInstanceId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}
impl LoopInstanceId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Bridging type for loop definition identity. Maps to `crate::ids::LoopId`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct LoopId(pub String);

impl<T: Into<String>> From<T> for LoopId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

/// Bridging type for flow-node identity. Maps to `crate::ids::FlowNodeId`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct FlowNodeId(pub String);

impl<T: Into<String>> From<T> for FlowNodeId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

/// Bridging type for branch identity. Maps to `crate::ids::BranchId`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct BranchId(pub String);

impl<T: Into<String>> From<T> for BranchId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

/// Bridging type for step identity. Maps to `crate::ids::StepId`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct StepId(pub String);

impl<T: Into<String>> From<T> for StepId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}
impl StepId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Bridging type for bridge session id. Maps to
/// `meerkat_core::session::SessionId` — the bridge session a mob member is
/// attached to for the current runtime generation. The DSL only needs the
/// stringified form for Ord/Hash/Clone/Default; the realtime WS observer
/// materializes it back into the typed core id.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct SessionId(pub String);

impl<T: Into<String>> From<T> for SessionId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

impl SessionId {
    /// Project a real `meerkat_core::types::SessionId` into the DSL bridging type.
    pub fn from_domain(id: &meerkat_core::types::SessionId) -> Self {
        Self(id.to_string())
    }
}

// ---------------------------------------------------------------------------
// Projection helpers: domain types → bridging types
// ---------------------------------------------------------------------------

impl AgentRuntimeId {
    /// Project a real `AgentRuntimeId` into the DSL bridging type.
    pub fn from_domain(rid: &crate::ids::AgentRuntimeId) -> Self {
        Self(rid.to_string()) // "identity:generation"
    }
}

impl AgentIdentity {
    /// Project a real `AgentIdentity` into the DSL bridging type.
    pub fn from_domain(id: &crate::ids::AgentIdentity) -> Self {
        Self(id.to_string())
    }
}

impl FenceToken {
    /// Project a real `FenceToken` into the DSL bridging type.
    pub fn from_domain(ft: crate::ids::FenceToken) -> Self {
        Self(ft.get())
    }
}

impl Generation {
    /// Project a real `Generation` into the DSL bridging type.
    pub fn from_domain(generation: crate::ids::Generation) -> Self {
        Self(generation.get())
    }
}

impl WorkId {
    /// Project a real `WorkRef` into the DSL bridging type.
    pub fn from_work_ref(wr: &crate::ids::WorkRef) -> Self {
        Self(wr.to_string())
    }
}

/// Kickoff lifecycle phase for a member's initial autonomous turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum KickoffPhase {
    Pending,
    Starting,
    CallbackPending,
    Started,
    Failed,
    Cancelled,
}

/// Dependency satisfaction mode for a step or frame node.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub enum DependencyMode {
    #[default]
    All,
    Any,
}

/// Collection policy for a step's fan-out execution.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub enum CollectionPolicyKind {
    #[default]
    All,
    Any,
    Quorum,
}

/// Canonical flow-run lifecycle state once run-local semantics are absorbed.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub enum FlowRunStatus {
    #[default]
    Absent,
    Pending,
    Running,
    Completed,
    Failed,
    Canceled,
}

/// Canonical frame lifecycle state once frame-local semantics are absorbed.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub enum FrameStatus {
    #[default]
    Running,
    Completed,
    Failed,
    Canceled,
}

/// Canonical loop lifecycle state once loop-local semantics are absorbed.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub enum LoopStatus {
    #[default]
    Running,
    Completed,
    Exhausted,
    Failed,
    Canceled,
}

/// Canonical step execution status once run-local semantics are absorbed.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub enum StepRunStatus {
    #[default]
    Dispatched,
    Completed,
    Failed,
    Skipped,
    Canceled,
}

/// Root-vs-body frame scope for a frame snapshot.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub enum FrameScope {
    #[default]
    Root,
    Body,
}

/// Flow node kind inside a frame DAG.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub enum FlowNodeKind {
    #[default]
    Step,
    Loop,
}

/// Authored tolerance for a single flow node's failure.
///
/// `Escalate` is the default and reproduces unconditional escalation: the
/// node's failure classifies its frame Failed. `Continue` marks the node
/// advisory - its failure stays recorded in the frame's typed node status but
/// does not decide the frame's terminal classification.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub enum FlowNodeFailurePolicy {
    #[default]
    Escalate,
    Continue,
}

/// Per-node execution status within a frame.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub enum NodeRunStatus {
    Pending,
    #[default]
    Ready,
    Running,
    Completed,
    Failed,
    Skipped,
    Canceled,
}

/// Loop-body/evaluate lifecycle stage for an active repeat-until node.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub enum LoopIterationStage {
    #[default]
    AwaitingBodyFrame,
    BodyFrameActive,
    AwaitingUntilEvaluation,
}

/// Per-runtime lifecycle marker tracking whether a member is actively serving
/// work or draining toward retirement. Generated SubmitWork guards consume this
/// marker so work-routing admission stays inside MobMachine authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MobMemberState {
    #[default]
    Active,
    Retiring,
}

/// Machine-owned shutdown action for one exact autonomous member
/// incarnation. The fail-closed default keeps interruption enabled; skipping
/// is reserved for a machine-proven terminal retirement retry anchor after
/// either Mob-owned archive or host-owned runtime release. Keeping is
/// reserved for a live, non-retiring member whose Shutdown unregisters its
/// durable session with a requeue: its kickoff stays open and the runtime
/// stop suspends its running turn for the next start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum AutonomousShutdownMemberActionKind {
    #[default]
    Interrupt,
    SkipTerminalRetirementAnchor,
    KeepForResume,
}

/// Typed public wait-admission result for member waits. MobMachine emits this
/// class before wait surfaces decide whether an absent runtime-material
/// snapshot is a hard failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MemberWaitClassificationKind {
    #[default]
    RuntimeMaterialPresent,
    MissingRuntimeMaterial,
}

/// Pure flow-topology rule-match verdict. The shell extracts this from the
/// declarative `TopologyRules` via `evaluate_topology` and feeds it to
/// MobMachine as an observation; MobMachine — not the shell — derives the
/// admission verdict from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MobFlowDelegationEdgeRuleVerdictKind {
    #[default]
    Allow,
    Deny,
}

/// Configured topology enforcement mode for a flow delegation edge. Mirrors
/// the shell `PolicyMode`; fed alongside the rule verdict so MobMachine can
/// decide whether a denial blocks (Strict) or merely warns (Advisory).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MobFlowDelegationEdgeModeKind {
    #[default]
    Advisory,
    Strict,
}

/// Machine-owned admission verdict for a flow delegation edge. The shell
/// mirrors this: `DeniedStrict` blocks the delegation step
/// (`MobError::TopologyViolation`), `DeniedAdvisory` emits an advisory notice
/// and proceeds, `Admitted` proceeds silently.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MobFlowDelegationEdgeAdmissionKind {
    #[default]
    Admitted,
    DeniedStrict,
    DeniedAdvisory,
}

/// Pure observation of a remote member's runtime state, extracted by the bridge
/// consumer from the wire `BridgeMemberRuntimeState` projection and fed to
/// MobMachine for terminality classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MobRemoteMemberRuntimeObservedState {
    #[default]
    Initializing,
    Idle,
    Attached,
    Running,
    Retired,
    Stopped,
    Destroyed,
}

/// Machine-owned terminality verdict for an observed remote-member runtime
/// state. The bridge shell mirrors this: `Terminal` lets cleanup stop,
/// `NonTerminal` forces a destroy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MobRemoteMemberRuntimeTerminality {
    #[default]
    NonTerminal,
    Terminal,
}

/// Machine-owned composite spawn-member operator admission verdict. The tool
/// shell mirrors this: `Denied` -> `access_denied`, `Allowed` -> proceed.
///
/// Multi-host (§6.1/§15.4/§18.9, A4): ONE merged cause vocabulary for the
/// spawn-exec ladder's placement/portability denial arms. Rich payload
/// shapes (`NonPortableResource { kind }` etc.) flatten to unit variants —
/// the DSL emit grammar has no struct-variant construction; the wire layer
/// reassembles the payload form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MobSpawnMemberAdmissionKind {
    #[default]
    Denied,
    Allowed,
    NonPortableRustBundles,
    NonPortablePerSpawnExternalTools,
    NonPortableMobDefaultExternalTools,
    NonPortableDefaultLlmClientOverride,
    NonPortableHostSurfaceMcpAllowlist,
    NonPortableInheritedToolFilter,
    NonPortableWorkgraphTools,
    SecretBearingShellEnv,
    SecretBearingMcpStdioEnv,
    SecretBearingMcpHttpHeaders,
    MissingHostCapabilityAutonomousMembers,
    MissingHostCapabilityDurableSessions,
    MissingHostCapabilityTrackedInputCancel,
    MissingHostCapabilityProtocolV4,
    MissingHostCapabilityMemoryStore,
    MissingHostCapabilityMcp,
    HostNotBound,
    OwnerBridgeSessionAbsent,
    LaunchModePlacementMismatch,
    ResolvedSpecDigestAbsent,
}

/// Machine-owned per-mob operator admission verdict for current-mob-scoped
/// tools. The tool shell mirrors this: `Denied` -> `access_denied`, `Allowed`
/// -> proceed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MobCurrentMobAdmissionKind {
    #[default]
    Denied,
    Allowed,
}

/// Machine-owned coarse spawn-tool admission verdict for the spawn-member tool
/// surfaces. The tool shell mirrors this: `Denied` -> `access_denied`,
/// `Allowed` -> proceed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MobSpawnToolAdmissionKind {
    #[default]
    Denied,
    Allowed,
}

/// Machine-owned operator create-mob admission verdict for the mob-creation
/// tool. The tool shell mirrors this: `Denied` -> `access_denied`, `Allowed`
/// -> proceed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MobCreateMobAdmissionKind {
    #[default]
    Denied,
    Allowed,
}

/// Machine-owned operator profile-mutation admission verdict for realm-profile
/// mutation tools. The tool shell mirrors this: `Denied` -> `access_denied`,
/// `Allowed` -> proceed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MobProfileMutationAdmissionKind {
    #[default]
    Denied,
    Allowed,
}

/// Machine-owned eligibility verdict for a within-mob member operation (spawn
/// finalization, peer messaging, respawn finalization). The actor mirrors this:
/// `DeniedNotRunning` -> `InvalidTransition` to `Running`, `Admitted` -> proceed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MobMemberOperationEligibilityKind {
    #[default]
    DeniedNotRunning,
    Admitted,
}

/// Pure wire-projection bridge rejection cause, mirroring every variant of the
/// wire `BridgeRejectionCause`. The mob bridge consumer maps the typed wire
/// cause onto this and feeds it to MobMachine for recovery classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MobBridgeRejectionCause {
    #[default]
    NotBound,
    StaleSupervisor,
    SenderMismatch,
    AlreadyBound,
    InvalidBootstrapToken,
    UnsupportedProtocolVersion,
    InvalidSupervisorSpec,
    InvalidPeerSpec,
    AddressMismatch,
    Unsupported,
    Internal,
}

/// Machine-owned bridge-rejection recovery verdict. The mob shell mirrors this:
/// `RebindRecover` re-runs `BindMember`, `FatalBubbleUp` bubbles the rejection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MobBridgeRejectionRecovery {
    #[default]
    FatalBubbleUp,
    RebindRecover,
}

/// Machine-owned pending-supervisor-acceptance verdict for a re-verified
/// already-accepted remote peer during supervisor rotation. The actor mirrors
/// this: `NotConfirmedReattempt` drops the accepted peer and re-attempts the
/// rotation against it; `StalePendingAuthority` errors with the stale-pending
/// message; `Fatal` bubbles the rejection up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MobPendingSupervisorAcceptanceKind {
    #[default]
    Fatal,
    NotConfirmedReattempt,
    StalePendingAuthority,
}

/// Machine-owned frame-seed idempotency disposition. `CreateFrameSeed` emits
/// `Seeded` for a fresh seed and `AlreadySeeded` (a no-op) when re-seeding an
/// already-tracked frame. The flow shell mirrors both as success — replacing
/// the former guard-name string match (`frame_seed_is_new`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MobFrameSeedDisposition {
    #[default]
    Seeded,
    AlreadySeeded,
}

/// Typed public rejection class for [`MobMachineInput::SubmitWork`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum SubmitWorkRejectReasonKind {
    #[default]
    MobNotRunning,
    MemberNotFound,
    StaleFenceToken,
    NotExternallyAddressable,
    /// A scope-bound submit named a member session that is no longer the
    /// member's current session binding.
    StaleSessionBinding,
    /// External work addressed to an identity entry, or to a name reserved
    /// unreadable: only the entry's host delivers to it, through its own
    /// door, as internal work.
    IdentityMember,
}

/// Typed public rejection class for [`MobMachineInput::CancelAllWork`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum CancelAllWorkRejectReasonKind {
    #[default]
    MobNotRunning,
    MemberNotFound,
    StaleFenceToken,
}

/// Typed public rejection class for generated agent event subscription
/// authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum EventSubscriptionRejectReasonKind {
    #[default]
    MemberNotFound,
    NoSessionBinding,
}

/// Typed work-origin classification for
/// [`MobMachineInput::SubmitWork`] / [`MobMachineEffect::RequestRuntimeIngress`].
/// Closed mirror of [`crate::ids::WorkOrigin`] — the DSL uses this enum as
/// guard-visible truth instead of the former `origin == "External"` /
/// `origin == "Internal"` string compares. The `Ingest` variant is only
/// valid on the receiving side of the admission seam
/// (`MeerkatMachine::Ingest` fired by the runtime control plane); mob
/// transitions never produce it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum WorkOrigin {
    #[default]
    External,
    Internal,
    Ingest,
}

/// Typed runtime-mode override carried by generated spawn-policy resolution
/// handoff. The runtime callback is observation only; MobMachine records this
/// closed value before unknown-member work may auto-spawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum SpawnPolicyRuntimeMode {
    #[default]
    AutonomousHost,
    TurnDriven,
}

/// Typed public result class for the respawn topology-restore follow-up.
/// The shell observes concrete peer restoration attempts, but MobMachine owns
/// whether the public respawn envelope is complete or topology-restoration
/// partial failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum RespawnTopologyRestoreResultKind {
    #[default]
    Completed,
    TopologyRestoreFailed,
}

/// Typed shell observation of a member's live materialization at the dispatch
/// boundary: the member's current bridge session has no live runtime, and the
/// durable session snapshot is either still present (revivable) or gone
/// (terminal). The shell observes; MobMachine owns the verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MemberLiveMaterializationObservationKind {
    #[default]
    DurableSnapshotPresent,
    DurableSnapshotMissing,
}

/// Machine-owned verdict for a member live-materialization observation:
/// authorize exactly one shell revival attempt, or record the terminal Broken
/// classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MemberRevivalVerdictKind {
    #[default]
    ReviveAuthorized,
    BrokenRecorded,
}

/// Typed shell observation for a per-row `mob/spawn_many` failure.
/// MobMachine maps this observation to the public failure cause before any
/// surface can serialize the row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MobSpawnManyFailureObservationKind {
    #[default]
    ProfileNotFound,
    MemberNotFound,
    MemberAlreadyExists,
    NotExternallyAddressable,
    InvalidTransition,
    WiringError,
    SupervisorRotationIncomplete,
    BridgeCommandRejected,
    MemberRestoreFailed,
    KickoffWaitTimedOut,
    ReadyWaitTimedOut,
    DefinitionError,
    FlowNotFound,
    FlowFailed,
    RunNotFound,
    RunCanceled,
    FlowTurnTimedOut,
    FrameDepthLimitExceeded,
    FrameAtomicPersistenceUnavailable,
    SpecRevisionConflict,
    SchemaValidation,
    InsufficientTargets,
    TopologyViolation,
    BridgeDeliveryRejected,
    SupervisorEscalation,
    UnsupportedForMode,
    MissingMemberCapability,
    ResetBarrier,
    StorageError,
    SessionError,
    CommsError,
    CallbackPending,
    StaleFenceToken,
    StaleEventCursor,
    WorkNotFound,
    Internal,
}

/// Typed public result class for per-row `mob/spawn_many` failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MobSpawnManyFailureCauseKind {
    #[default]
    ProfileNotFound,
    MemberNotFound,
    MemberAlreadyExists,
    NotExternallyAddressable,
    InvalidTransition,
    WiringError,
    BridgeCommandRejected,
    MemberRestoreFailed,
    KickoffWaitTimedOut,
    ReadyWaitTimedOut,
    DefinitionError,
    FlowNotFound,
    FlowFailed,
    RunNotFound,
    RunCanceled,
    FlowTurnTimedOut,
    FrameDepthLimitExceeded,
    FrameAtomicPersistenceUnavailable,
    SpecRevisionConflict,
    SchemaValidation,
    InsufficientTargets,
    TopologyViolation,
    BridgeDeliveryRejected,
    SupervisorEscalation,
    UnsupportedForMode,
    MissingMemberCapability,
    ResetBarrier,
    StorageError,
    SessionError,
    CommsError,
    CallbackPending,
    StaleFenceToken,
    StaleEventCursor,
    WorkNotFound,
    Internal,
}

impl From<crate::ids::WorkOrigin> for WorkOrigin {
    fn from(origin: crate::ids::WorkOrigin) -> Self {
        match origin {
            crate::ids::WorkOrigin::External => Self::External,
            crate::ids::WorkOrigin::Internal => Self::Internal,
        }
    }
}

/// Fallible reverse mapping: the `Ingest` variant has no counterpart in the
/// shell-side [`crate::ids::WorkOrigin`] (which only classifies mob-submitted
/// work lanes); callers on the mob-domain side assert it away and surface a
/// domain error if the DSL ever produces it back across the seam.
impl TryFrom<WorkOrigin> for crate::ids::WorkOrigin {
    type Error = &'static str;

    fn try_from(origin: WorkOrigin) -> Result<Self, Self::Error> {
        match origin {
            WorkOrigin::External => Ok(Self::External),
            WorkOrigin::Internal => Ok(Self::Internal),
            WorkOrigin::Ingest => Err("WorkOrigin::Ingest has no meerkat-mob domain counterpart"),
        }
    }
}

impl From<crate::MobRuntimeMode> for SpawnPolicyRuntimeMode {
    fn from(mode: crate::MobRuntimeMode) -> Self {
        match mode {
            crate::MobRuntimeMode::AutonomousHost => Self::AutonomousHost,
            crate::MobRuntimeMode::TurnDriven => Self::TurnDriven,
        }
    }
}

impl From<SpawnPolicyRuntimeMode> for crate::MobRuntimeMode {
    fn from(mode: SpawnPolicyRuntimeMode) -> Self {
        match mode {
            SpawnPolicyRuntimeMode::AutonomousHost => Self::AutonomousHost,
            SpawnPolicyRuntimeMode::TurnDriven => Self::TurnDriven,
        }
    }
}

/// Typed member lifecycle notice kind. Replaces the former literal-string
/// `kind` field on [`MobMachineEffect::EmitMemberLifecycleNotice`] — closed
/// set of observed member-lifecycle transitions the orchestrator emits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MemberLifecycleKind {
    #[default]
    Spawned,
    Retiring,
    Retired,
    Reset,
    Respawned,
    Completed,
    Destroyed,
}

impl MemberLifecycleKind {
    /// Stable discriminant for logging / wire surfaces.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Spawned => "spawned",
            Self::Retiring => "retiring",
            Self::Retired => "retired",
            Self::Reset => "reset",
            Self::Respawned => "respawned",
            Self::Completed => "completed",
            Self::Destroyed => "destroyed",
        }
    }
}

impl std::fmt::Display for MemberLifecycleKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Typed wiring lifecycle notice kind for
/// [`MobMachineEffect::EmitWiringLifecycleNotice`]. Pair-valued (edge-keyed)
/// counterpart to [`MemberLifecycleKind`] (member-keyed). Emitted alongside
/// [`MobMachineEffect::WiringGraphChanged`] by `WireMembers`/`UnwireMembers`
/// transitions so external observers can reconstruct which identity pair
/// was wired or unwired.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum WiringLifecycleKind {
    #[default]
    Wired,
    Unwired,
}

impl WiringLifecycleKind {
    /// Stable discriminant for logging / wire surfaces.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Wired => "wired",
            Self::Unwired => "unwired",
        }
    }
}

impl std::fmt::Display for WiringLifecycleKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Typed kickoff-notice intent. Replaces the former literal-string `intent`
/// field on [`MobMachineEffect::EmitKickoffLifecycleNotice`] — closed mirror
/// of [`KickoffPhase`] with an additional `Started` intent variant for the
/// `KickoffResolveStarted` input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum KickoffIntent {
    #[default]
    Pending,
    Starting,
    Started,
    CallbackPending,
    Failed,
    Cancelled,
}

impl KickoffIntent {
    /// Stable discriminant for logging / wire surfaces.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "Pending",
            Self::Starting => "Starting",
            Self::Started => "Started",
            Self::CallbackPending => "CallbackPending",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
        }
    }
}

impl std::fmt::Display for KickoffIntent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Undirected wiring edge between two identities. Callers MUST normalize
/// to `(smaller, larger)` before constructing so that edge equality is
/// independent of insertion order.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WiringEdge {
    pub a: AgentIdentity,
    pub b: AgentIdentity,
}

impl WiringEdge {
    /// Constructs an edge, normalizing so `a <= b`.
    pub fn new(lhs: AgentIdentity, rhs: AgentIdentity) -> Self {
        if lhs <= rhs {
            Self { a: lhs, b: rhs }
        } else {
            Self { a: rhs, b: lhs }
        }
    }
}

/// Descriptor-bearing member trust endpoint. MobMachine owns this fact when a
/// member runtime registers its comms identity, so member trust wiring can
/// authorize the exact peer descriptor that will be installed.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(from = "MemberPeerEndpointWire")]
pub struct MemberPeerEndpoint {
    pub name: PeerName,
    pub peer_id: PeerId,
    pub address: PeerAddress,
    pub signing_key: PeerSigningKey,
    /// Derived from `address`: set only by the constructors below and by
    /// deserialization, never stored, so the persisted shape is unchanged.
    #[serde(skip_serializing)]
    pub transport: PeerTransportKind,
}

/// The stored shape of a member endpoint (no transport field).
#[derive(serde::Deserialize)]
struct MemberPeerEndpointWire {
    name: PeerName,
    peer_id: PeerId,
    address: PeerAddress,
    signing_key: PeerSigningKey,
}

impl From<MemberPeerEndpointWire> for MemberPeerEndpoint {
    fn from(wire: MemberPeerEndpointWire) -> Self {
        Self::new(wire.name, wire.peer_id, wire.address, wire.signing_key)
    }
}

impl MemberPeerEndpoint {
    /// An endpoint whose transport is derived from its address. Build
    /// endpoints with this or `From<&TrustedPeerDescriptor>`, never with a
    /// struct literal, so the transport cannot drift from the address.
    pub fn new(
        name: PeerName,
        peer_id: PeerId,
        address: PeerAddress,
        signing_key: PeerSigningKey,
    ) -> Self {
        let transport = PeerTransportKind::from_address_str(address.0.as_str());
        Self {
            name,
            peer_id,
            address,
            signing_key,
            transport,
        }
    }
}

impl From<&meerkat_core::comms::TrustedPeerDescriptor> for MemberPeerEndpoint {
    fn from(spec: &meerkat_core::comms::TrustedPeerDescriptor) -> Self {
        Self {
            name: PeerName(spec.name.as_str().to_owned()),
            peer_id: PeerId(spec.peer_id.to_string()),
            address: PeerAddress(spec.address.to_string()),
            signing_key: PeerSigningKey(spec.pubkey),
            transport: PeerTransportKind::from_transport(spec.address.transport()),
        }
    }
}

/// Descriptor-bearing external peer trust endpoint. Unlike `WiringEdge`, this
/// preserves the routing id, transport address, and signing key that make an
/// external trust edge authoritative.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct ExternalPeerEndpoint {
    pub name: PeerName,
    pub peer_id: PeerId,
    pub address: PeerAddress,
    pub signing_key: PeerSigningKey,
}

impl From<&meerkat_core::comms::TrustedPeerDescriptor> for ExternalPeerEndpoint {
    fn from(spec: &meerkat_core::comms::TrustedPeerDescriptor) -> Self {
        Self {
            name: PeerName(spec.name.as_str().to_owned()),
            peer_id: PeerId(spec.peer_id.to_string()),
            address: PeerAddress(spec.address.to_string()),
            signing_key: PeerSigningKey(spec.pubkey),
        }
    }
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct ExternalPeerEdge {
    pub local: AgentIdentity,
    pub endpoint: ExternalPeerEndpoint,
}

impl ExternalPeerEdge {
    pub fn new(local: AgentIdentity, endpoint: ExternalPeerEndpoint) -> Self {
        Self { local, endpoint }
    }
}

impl Default for ExternalPeerEdge {
    fn default() -> Self {
        Self {
            local: AgentIdentity(String::new()),
            endpoint: ExternalPeerEndpoint::default(),
        }
    }
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct PeerName(pub String);
impl<T: Into<String>> From<T> for PeerName {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct ExternalPeerKey {
    pub local: AgentIdentity,
    pub name: PeerName,
}

impl ExternalPeerKey {
    pub fn new(local: AgentIdentity, name: PeerName) -> Self {
        Self { local, name }
    }
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct PeerId(pub String);
impl<T: Into<String>> From<T> for PeerId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct PeerAddress(pub String);
impl<T: Into<String>> From<T> for PeerAddress {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct SupervisorProtocolVersion(pub String);
impl From<String> for SupervisorProtocolVersion {
    fn from(s: String) -> Self {
        Self(s)
    }
}
impl From<&str> for SupervisorProtocolVersion {
    fn from(s: &str) -> Self {
        Self(s.to_owned())
    }
}

impl From<meerkat_contracts::wire::supervisor_bridge::BridgeProtocolVersion>
    for SupervisorProtocolVersion
{
    fn from(version: meerkat_contracts::wire::supervisor_bridge::BridgeProtocolVersion) -> Self {
        Self(version.to_string())
    }
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct PeerSigningKey(pub [u8; 32]);
impl From<[u8; 32]> for PeerSigningKey {
    fn from(key: [u8; 32]) -> Self {
        Self(key)
    }
}

// ---------------------------------------------------------------------------
// Multi-host mobs (§6.1/§6.2/§6.5/§15/§18) bridging types. Local twins of the
// catalog-side types (like PeerId/WiringEdge above) so domain/wire From impls
// can live here without orphan-rule violations.
// ---------------------------------------------------------------------------

/// Identity-first member-host id: the host's comms `PeerId` string. No second
/// id space; wire-boundary validation (pubkey derivation) is owned by the
/// contracts/shell seam, not this bridging newtype.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct HostId(pub String);
impl<T: Into<String>> From<T> for HostId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}
impl HostId {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Non-prunable proof that one exact host binding generation was revoked.
/// Local twin of the catalog type so the generated MobMachine uses this
/// module's bridging [`HostId`] rather than the schema crate's nominal type.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct HostBindingGenerationTombstone {
    pub host_id: HostId,
    pub binding_generation: u64,
}

/// Host bind window phase: absence of a `host_bind_phase` entry = unbound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum HostBindPhase {
    #[default]
    Requested,
    Bound,
}

/// Scheme-qualified `ws|wss` absolute base URL for a host's live channel
/// acceptor (§16 DL5). Shape validation is a wire-boundary concern.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct LiveWsEndpointUrl(pub String);
impl<T: Into<String>> From<T> for LiveWsEndpointUrl {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

/// Opaque principal identity for control-scope grants (§8).
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct PrincipalId(pub String);
impl<T: Into<String>> From<T> for PrincipalId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

/// Remote turn-directive input id (§18 O2 obligation key component).
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct InputId(pub String);
impl<T: Into<String>> From<T> for InputId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

/// Principal→mob control-scope vocabulary (A9, ten variants; `Live` gates the
/// §16 live family; `AdminHost` is bind/revoke hosts ONLY; grant
/// administration is `AdminGrants`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum ControlScope {
    #[default]
    List,
    ReadHistory,
    SubscribeEvents,
    SendCommand,
    Cancel,
    Retire,
    WireTopology,
    Live,
    AdminHost,
    AdminGrants,
}

/// Typed member-session disposal carried by the retirement-archived signals
/// (§19.L4). Flat DSL vocabulary; the wire folds `AlreadyArchived` into
/// `Archived` (both mean the durable terminal holds).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MemberSessionDisposal {
    #[default]
    Archived,
    RuntimeReleasedOnlyHostOwned,
    RuntimeReleasedOnlyNoDurableSessions,
    /// A same-session rotation's retirement released the runtime and kept
    /// the session: its next incarnation is seated on it.
    KeptForSuccessor,
}

/// Machine-owned flow-step dispatch verdict (§18.9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum FlowStepDispatchKind {
    #[default]
    Local,
    RemoteTurnDirective,
    RejectedOverlayAutonomous,
    RejectedHostIncapable,
}

/// Typed member-operator upcall rejection cause (§15 R6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MemberOperatorRejectKind {
    #[default]
    UnknownIdentity,
    SenderKeyMismatch,
    StaleGeneration,
    StaleFence,
    StaleSession,
    StaleHost,
    StaleHostBindingGeneration,
    HostRevoked,
    NoPlacement,
}

/// Route-operation discriminant (§6.2). Install may enter the pending ledger;
/// Remove is ephemeral synchronous pre-unwire authority only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum RouteObligationKind {
    #[default]
    Install,
    Remove,
}

/// Host-scoped route-operation descriptor (§6.2, D4). Only Install values may
/// be outstanding; Remove values are carried only across the synchronous
/// pre-unwire input/effect handoff.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RouteInstallObligation {
    pub edge: WiringEdge,
    pub host: HostId,
    pub kind: RouteObligationKind,
}

impl Default for RouteInstallObligation {
    fn default() -> Self {
        Self {
            edge: WiringEdge::new(AgentIdentity(String::new()), AgentIdentity(String::new())),
            host: HostId::default(),
            kind: RouteObligationKind::default(),
        }
    }
}

/// Host-scoped route operation for an external-peer edge whose local member
/// is placed on `host`. Only Install values may be outstanding; Remove values
/// are carried only across the synchronous pre-unwire handoff.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ExternalRouteObligation {
    pub edge: ExternalPeerEdge,
    pub host: HostId,
    pub kind: RouteObligationKind,
}

/// Outstanding remote turn-directive outcome obligation (§18 O2).
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct RemoteTurnObligation {
    pub agent_identity: AgentIdentity,
    pub host_id: HostId,
    pub host_binding_generation: u64,
    pub member_session_id: SessionId,
    pub generation: Generation,
    pub fence_token: FenceToken,
    pub dispatch_sequence: u64,
    pub input_id: InputId,
    pub run_id: RunId,
    pub step_id: StepId,
}

impl Default for RemoteTurnObligation {
    fn default() -> Self {
        Self {
            agent_identity: AgentIdentity(String::new()),
            host_id: HostId::default(),
            host_binding_generation: 0,
            member_session_id: SessionId::default(),
            generation: Generation::default(),
            fence_token: FenceToken::default(),
            dispatch_sequence: 0,
            input_id: InputId::default(),
            run_id: RunId(String::new()),
            step_id: StepId(String::new()),
        }
    }
}

/// Exact controller cleanup custody for one ordinary placed
/// `SubmitWork(ack_mode = TurnCompleted)` interaction.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct PlacedCompletionObligation {
    pub agent_identity: AgentIdentity,
    pub host_id: HostId,
    pub host_binding_generation: u64,
    pub member_session_id: SessionId,
    pub generation: Generation,
    pub fence_token: FenceToken,
    pub dispatch_sequence: u64,
    pub input_id: InputId,
}

impl Default for PlacedCompletionObligation {
    fn default() -> Self {
        Self {
            agent_identity: AgentIdentity(String::new()),
            host_id: HostId::default(),
            host_binding_generation: 0,
            member_session_id: SessionId::default(),
            generation: Generation::default(),
            fence_token: FenceToken::default(),
            dispatch_sequence: 0,
            input_id: InputId::default(),
        }
    }
}

/// Exact controlling-side custody key for one placed autonomous kickoff.
///
/// Prompt/content metadata stays in the private durable intent carrier. The
/// machine owns the exact host/member residency, objective, and canonical
/// UUID correlation used for runtime input, idempotency, and interaction
/// terminal acknowledgement.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct PlacedKickoffObligation {
    pub agent_identity: AgentIdentity,
    pub host_id: HostId,
    pub host_binding_generation: u64,
    pub member_session_id: SessionId,
    pub generation: Generation,
    pub fence_token: FenceToken,
    pub input_id: InputId,
    pub objective_id: String,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub enum PlacedKickoffOutcomeKind {
    Started,
    CallbackPending,
    Failed,
    Cancelled,
    RejectedNoEffect,
    #[default]
    Disposed,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub enum PlacedKickoffClosureKind {
    #[default]
    Acknowledged,
    Disposed,
    RejectedNoEffect,
}

impl Default for PlacedKickoffObligation {
    fn default() -> Self {
        Self {
            agent_identity: AgentIdentity(String::new()),
            host_id: HostId::default(),
            host_binding_generation: 0,
            member_session_id: SessionId::default(),
            generation: Generation::default(),
            fence_token: FenceToken::default(),
            input_id: InputId::default(),
            objective_id: String::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// Mob coordination board bridging newtypes / enums (folded). Mirror the
// product-neutral coordination domain types in `crate::coordination`. The DSL
// needs Ord+Hash+Clone+Default for Set/Map machinery; these satisfy that and
// provide conversions to/from the domain projection types.
// ---------------------------------------------------------------------------

/// Bridging type for a work intent id. Maps to `crate::coordination::WorkIntentId`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct WorkIntentId(pub String);

impl<T: Into<String>> From<T> for WorkIntentId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

impl From<&crate::coordination::WorkIntentId> for WorkIntentId {
    fn from(id: &crate::coordination::WorkIntentId) -> Self {
        Self(id.as_str().to_owned())
    }
}

impl WorkIntentId {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Bridging type for a resource claim id. Maps to `crate::coordination::ResourceClaimId`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct ResourceClaimId(pub String);

impl<T: Into<String>> From<T> for ResourceClaimId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

impl From<&crate::coordination::ResourceClaimId> for ResourceClaimId {
    fn from(id: &crate::coordination::ResourceClaimId) -> Self {
        Self(id.as_str().to_owned())
    }
}

impl ResourceClaimId {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Bridging type for a coordination resource ref. Maps to
/// `crate::coordination::CoordinationResourceRef`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct CoordinationResourceRef(pub String);

impl<T: Into<String>> From<T> for CoordinationResourceRef {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

impl From<&crate::coordination::CoordinationResourceRef> for CoordinationResourceRef {
    fn from(value: &crate::coordination::CoordinationResourceRef) -> Self {
        Self(value.as_str().to_owned())
    }
}

impl CoordinationResourceRef {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Work-intent lifecycle status. Mirrors `crate::coordination::WorkIntentStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MobCoordinationWorkIntentStatus {
    #[default]
    Planned,
    Active,
    Blocked,
    Completed,
    Cancelled,
}

impl From<crate::coordination::WorkIntentStatus> for MobCoordinationWorkIntentStatus {
    fn from(status: crate::coordination::WorkIntentStatus) -> Self {
        match status {
            crate::coordination::WorkIntentStatus::Planned => Self::Planned,
            crate::coordination::WorkIntentStatus::Active => Self::Active,
            crate::coordination::WorkIntentStatus::Blocked => Self::Blocked,
            crate::coordination::WorkIntentStatus::Completed => Self::Completed,
            crate::coordination::WorkIntentStatus::Cancelled => Self::Cancelled,
        }
    }
}

impl From<MobCoordinationWorkIntentStatus> for crate::coordination::WorkIntentStatus {
    fn from(status: MobCoordinationWorkIntentStatus) -> Self {
        match status {
            MobCoordinationWorkIntentStatus::Planned => Self::Planned,
            MobCoordinationWorkIntentStatus::Active => Self::Active,
            MobCoordinationWorkIntentStatus::Blocked => Self::Blocked,
            MobCoordinationWorkIntentStatus::Completed => Self::Completed,
            MobCoordinationWorkIntentStatus::Cancelled => Self::Cancelled,
        }
    }
}

/// Resource-claim lifecycle status. Mirrors `crate::coordination::ResourceClaimStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MobCoordinationResourceClaimStatus {
    #[default]
    Active,
    Released,
    Expired,
    Cancelled,
}

impl From<crate::coordination::ResourceClaimStatus> for MobCoordinationResourceClaimStatus {
    fn from(status: crate::coordination::ResourceClaimStatus) -> Self {
        match status {
            crate::coordination::ResourceClaimStatus::Active => Self::Active,
            crate::coordination::ResourceClaimStatus::Released => Self::Released,
            crate::coordination::ResourceClaimStatus::Expired => Self::Expired,
            crate::coordination::ResourceClaimStatus::Cancelled => Self::Cancelled,
        }
    }
}

impl From<MobCoordinationResourceClaimStatus> for crate::coordination::ResourceClaimStatus {
    fn from(status: MobCoordinationResourceClaimStatus) -> Self {
        match status {
            MobCoordinationResourceClaimStatus::Active => Self::Active,
            MobCoordinationResourceClaimStatus::Released => Self::Released,
            MobCoordinationResourceClaimStatus::Expired => Self::Expired,
            MobCoordinationResourceClaimStatus::Cancelled => Self::Cancelled,
        }
    }
}

/// Resource-claim advisory strength. Mirrors `crate::coordination::ResourceClaimKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MobCoordinationResourceClaimKind {
    #[default]
    Advisory,
    SoftReservation,
    Exclusive,
}

impl From<crate::coordination::ResourceClaimKind> for MobCoordinationResourceClaimKind {
    fn from(kind: crate::coordination::ResourceClaimKind) -> Self {
        match kind {
            crate::coordination::ResourceClaimKind::Advisory => Self::Advisory,
            crate::coordination::ResourceClaimKind::SoftReservation => Self::SoftReservation,
            crate::coordination::ResourceClaimKind::Exclusive => Self::Exclusive,
        }
    }
}

impl From<MobCoordinationResourceClaimKind> for crate::coordination::ResourceClaimKind {
    fn from(kind: MobCoordinationResourceClaimKind) -> Self {
        match kind {
            MobCoordinationResourceClaimKind::Advisory => Self::Advisory,
            MobCoordinationResourceClaimKind::SoftReservation => Self::SoftReservation,
            MobCoordinationResourceClaimKind::Exclusive => Self::Exclusive,
        }
    }
}

/// Coordination event discriminant. Mirrors the variant tags of
/// `crate::coordination::MobCoordinationEventKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MobCoordinationEventKind {
    #[default]
    WorkIntentRecorded,
    WorkIntentStatusChanged,
    ResourceClaimRecorded,
    ResourceClaimStatusChanged,
    ResourceClaimOverlapObserved,
}

// ---------------------------------------------------------------------------
// Machine definition
// ---------------------------------------------------------------------------

meerkat_machine_schema::mob_catalog_machine_dsl!("meerkat-mob", "machines::mob_machine");

/// Flatten the domain facts into the generated classifier input. This is a
/// mechanical carrier conversion only: observation versions and write
/// authority remain in the actor's target-local actuation permit.
pub(crate) fn identity_reconciliation_input(
    facts: crate::identity::IdentityReconcileFacts,
) -> MobMachineInput {
    MobMachineInput::ClassifyIdentityReconciliation {
        intent: facts.intent,
        lease: facts.lease,
        replacement: facts.replacement,
        external_binding_required: facts.external_binding_required,
        initial_delivery_required: facts.initial_delivery_required,
        session_creation_receipt: facts.session_creation_receipt,
        retirement_receipt: facts.retirement_receipt,
        session: facts.session,
        runtime: facts.runtime,
        member: facts.member,
        external_binding_receipt: facts.external_binding_receipt,
        external_trust: facts.external_trust,
        external_ceremony: facts.external_ceremony,
        initial_delivery_receipt: facts.initial_delivery_receipt,
        initial_delivery: facts.initial_delivery,
        wiring: facts.wiring,
    }
}

/// Evaluate the one generated semantic body without constructing the large
/// MobMachine state. Runtime integration still consumes the generated input
/// and emitted effect; this direct route keeps exhaustive pure-function tests
/// cheap while sharing the exact same DSL helper.
pub(crate) fn generated_identity_reconcile_decision(
    facts: crate::identity::IdentityReconcileFacts,
) -> IdentityReconcileDecision {
    MobMachineAuthority::identity_reconcile_decision(
        &facts.intent,
        &facts.lease,
        &facts.replacement,
        &facts.external_binding_required,
        &facts.initial_delivery_required,
        &facts.session_creation_receipt,
        &facts.retirement_receipt,
        &facts.session,
        &facts.runtime,
        &facts.member,
        &facts.external_binding_receipt,
        &facts.external_trust,
        &facts.external_ceremony,
        &facts.initial_delivery_receipt,
        &facts.initial_delivery,
        &facts.wiring,
    )
}

// ---------------------------------------------------------------------------
// MobMachine-owned projection helpers
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct MobMemberRuntimeMaterial {
    pub generation: Generation,
    pub fence_token: FenceToken,
}

impl MobMemberRuntimeMaterial {
    pub fn to_domain_for_identity(
        &self,
        identity: &crate::ids::AgentIdentity,
    ) -> (crate::ids::AgentRuntimeId, crate::ids::FenceToken) {
        (
            crate::ids::AgentRuntimeId::new(
                identity.clone(),
                crate::ids::Generation::new(self.generation.0),
            ),
            crate::ids::FenceToken::new(self.fence_token.0),
        )
    }
}

impl MobMachineState {
    /// Project the machine-owned spawn profile name for an identity.
    pub fn member_profile_name_for_identity(&self, agent_identity: &AgentIdentity) -> Option<&str> {
        self.member_profile_names
            .get(agent_identity)
            .map(String::as_str)
    }

    /// Project the machine-owned runtime mode for an identity.
    pub fn member_runtime_mode_for_identity(
        &self,
        agent_identity: &AgentIdentity,
    ) -> Option<crate::MobRuntimeMode> {
        self.member_runtime_modes
            .get(agent_identity)
            .copied()
            .map(crate::MobRuntimeMode::from)
    }

    pub fn member_runtime_material_for_identity(
        &self,
        agent_identity: &AgentIdentity,
    ) -> Option<MobMemberRuntimeMaterial> {
        Some(MobMemberRuntimeMaterial {
            generation: *self.identity_runtime_generations.get(agent_identity)?,
            fence_token: *self.identity_runtime_fence_tokens.get(agent_identity)?,
        })
    }

    /// Whether a placed member's committed carrier still names the exact
    /// currently bound host generation. Logical membership may outlive this
    /// predicate while a host is revoked or the member awaits revival.
    pub fn placed_carrier_binding_active_for_identity(
        &self,
        agent_identity: &AgentIdentity,
    ) -> bool {
        let Some(host) = self.member_placement.get(agent_identity) else {
            return false;
        };
        self.host_bind_phase.get(host) == Some(&HostBindPhase::Bound)
            && self
                .current_placed_spawn_host_binding_generations
                .get(agent_identity)
                .is_some_and(|generation| {
                    *generation > 0 && self.host_binding_generations.get(host) == Some(generation)
                })
    }

    /// Machine-owned readiness projection for one placed member.
    ///
    /// Peer-only runtimes intentionally have no controlling-local
    /// `member_startup_ready` fact. Their readiness is the exact committed
    /// placement/incarnation plus settled materialization and live-runtime
    /// facts that also authorize ordinary remote work.
    pub fn placed_member_ready_for_identity(&self, agent_identity: &AgentIdentity) -> bool {
        self.member_placement.contains_key(agent_identity)
            && self.placed_carrier_binding_active_for_identity(agent_identity)
            && self.current_placed_spawn_ids.contains_key(agent_identity)
            && self
                .current_placed_spawn_provision_operation_ids
                .contains_key(agent_identity)
            && self
                .current_placed_spawn_operation_owner_session_ids
                .contains_key(agent_identity)
            && self.member_session_bindings.contains_key(agent_identity)
            && self.member_peer_endpoints.contains_key(agent_identity)
            && self
                .identity_runtime_generations
                .contains_key(agent_identity)
            && self
                .identity_runtime_fence_tokens
                .contains_key(agent_identity)
            && !self.spawn_exec_phase.contains_key(agent_identity)
            && !self.member_wake_attempts.contains_key(agent_identity)
            && !self
                .member_materialization_failures
                .contains_key(agent_identity)
            && self.member_lifecycle_for_identity(agent_identity).status
                == MobMemberLifecycleStatus::Active
    }

    /// Return whether the exact current peer-only runtime has durably
    /// acknowledged retirement but still awaits supervisor revocation and
    /// terminal member archival.
    pub fn remote_runtime_retired_exact(
        &self,
        agent_identity: &AgentIdentity,
        agent_runtime_id: &AgentRuntimeId,
        fence_token: FenceToken,
        generation: Generation,
    ) -> bool {
        self.identity_to_runtime.get(agent_identity) == Some(agent_runtime_id)
            && self.identity_runtime_fence_tokens.get(agent_identity) == Some(&fence_token)
            && self.identity_runtime_generations.get(agent_identity) == Some(&generation)
            && self.remote_runtime_retired_ids.contains(agent_runtime_id)
    }

    /// Return whether the exact current peer-only runtime has durably
    /// acknowledged supervisor revocation. This checkpoint is valid only
    /// beneath the matching remote-runtime-retired anchor.
    pub fn remote_supervisor_revoked_exact(
        &self,
        agent_identity: &AgentIdentity,
        agent_runtime_id: &AgentRuntimeId,
        fence_token: FenceToken,
        generation: Generation,
    ) -> bool {
        self.remote_runtime_retired_exact(agent_identity, agent_runtime_id, fence_token, generation)
            && self
                .remote_supervisor_revoked_ids
                .contains(agent_runtime_id)
    }
}

/// Machine-owned lifecycle status for a mob member.
///
/// Runtime projections may map this into public handle DTOs, but the decision
/// itself is derived from `MobMachineState` so projection code does not invent
/// terminal/member truth from roster or session observations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MobMemberLifecycleStatus {
    Unknown,
    Active,
    Retiring,
    Broken,
    Completed,
}

/// Machine-owned terminal classification for a mob member.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MobMemberTerminalClass {
    Running,
    TerminalFailure,
    TerminalUnknown,
    TerminalCompleted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MobMemberLifecycleMaterial {
    pub status: MobMemberLifecycleStatus,
    pub terminal_class: MobMemberTerminalClass,
    pub error: Option<String>,
}

/// Machine-owned kickoff lifecycle projection for a mob member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MobMemberKickoffMaterial {
    pub phase: KickoffPhase,
    pub error: Option<String>,
}

impl MobMemberLifecycleStatus {
    pub const fn terminal_class(self) -> MobMemberTerminalClass {
        match self {
            Self::Active | Self::Retiring => MobMemberTerminalClass::Running,
            Self::Broken => MobMemberTerminalClass::TerminalFailure,
            Self::Completed => MobMemberTerminalClass::TerminalCompleted,
            Self::Unknown => MobMemberTerminalClass::TerminalUnknown,
        }
    }
}

impl MobMemberTerminalClass {
    pub const fn is_terminal(self) -> bool {
        match self {
            Self::Running => false,
            Self::TerminalFailure | Self::TerminalUnknown | Self::TerminalCompleted => true,
        }
    }
}

impl MobMemberLifecycleMaterial {
    pub const fn is_terminal(&self) -> bool {
        self.terminal_class.is_terminal()
    }
}

impl MobMachineState {
    /// Project every active identity for a profile from machine-owned
    /// identity-to-profile and lifecycle facts.
    ///
    /// Callers that notify a definition-owned role must fan out to the complete
    /// result. The vector's deterministic map order is mechanical only and
    /// never selects one member as a hidden semantic winner.
    pub fn active_member_identities_for_profile(
        &self,
        profile_name: &crate::ids::ProfileName,
    ) -> Vec<crate::ids::AgentIdentity> {
        self.member_profile_names
            .iter()
            .filter(|(identity, member_profile_name)| {
                member_profile_name.as_str() == profile_name.as_str()
                    && self.member_lifecycle_for_identity(identity).status
                        == MobMemberLifecycleStatus::Active
            })
            .map(|(identity, _)| crate::ids::AgentIdentity::from(identity.0.as_str()))
            .collect()
    }

    /// The host hook call that refused this member's restored registration,
    /// when its recorded restore failure is that typed refusal.
    pub(crate) fn member_registration_refusal_for_identity(
        &self,
        agent_identity: &AgentIdentity,
    ) -> Option<crate::MemberRegistrationHookCall> {
        self.member_restore_failure_codes
            .get(agent_identity)
            .and_then(|code| crate::MemberRegistrationHookCall::from_code(code))
    }

    /// Project lifecycle truth for an identity from the machine's membership
    /// maps.
    pub fn member_lifecycle_for_identity(
        &self,
        agent_identity: &AgentIdentity,
    ) -> MobMemberLifecycleMaterial {
        let restore_failure = self.member_restore_failures.get(agent_identity).cloned();
        let status = if restore_failure.is_some() {
            MobMemberLifecycleStatus::Broken
        } else if let Some(runtime_id) = self.identity_to_runtime.get(agent_identity) {
            if self.member_state_markers.get(runtime_id) == Some(&MobMemberState::Retiring)
                || self
                    .pending_session_ingress_detach_runtime_ids
                    .contains(runtime_id)
            {
                MobMemberLifecycleStatus::Retiring
            } else if self.live_runtime_ids.contains(runtime_id) {
                MobMemberLifecycleStatus::Active
            } else {
                MobMemberLifecycleStatus::Completed
            }
        } else if self
            .identity_runtime_generations
            .contains_key(agent_identity)
        {
            // The current runtime binding is deliberately removed only after
            // exact retirement finalization. Incarnation high-water history
            // remains so explicit status/wait projections can report the
            // completed generation and a later spawn can mint its successor.
            MobMemberLifecycleStatus::Completed
        } else {
            MobMemberLifecycleStatus::Unknown
        };

        MobMemberLifecycleMaterial {
            status,
            terminal_class: status.terminal_class(),
            error: restore_failure,
        }
    }

    /// The work this state records as held or owed and that the idle
    /// close's counts do not read, for an idle observation
    /// ([`crate::MobIdleObservation::machine_held`]). A read of existing
    /// fields only: each count is one fact of this state, taken as it
    /// stands, and nothing is written.
    pub fn held_work_for_idle_observation(&self) -> crate::MobMachineHeld {
        crate::MobMachineHeld {
            members_retiring: self
                .member_state_markers
                .values()
                .filter(|marker| **marker == MobMemberState::Retiring)
                .count(),
            retire_sessions_pending: self.runtime_retire_pending_sessions.len(),
            flow_runs_open: self
                .run_status
                .values()
                .filter(|status| matches!(status, FlowRunStatus::Pending | FlowRunStatus::Running))
                .count(),
            boot_work_owed: self.member_boot_obligation_owed.len(),
            host_preparations_held: self.member_host_preparation_causes.len(),
            instructions_owed: self.member_instruction_owed.len(),
            placed_obligations: self
                .pending_placed_completion_outcomes
                .len()
                .saturating_add(self.pending_remote_turn_outcomes.len()),
            placed_completions_settling: self
                .cancel_requested_placed_completion_outcomes
                .len()
                .saturating_add(self.resolved_placed_completion_outcomes.len()),
            placed_kickoffs_open: self
                .pending_placed_kickoff_outcomes
                .len()
                .saturating_add(self.resolved_placed_kickoff_outcomes.len()),
            remote_turns_settling: self
                .committed_remote_turn_outcomes
                .len()
                .saturating_add(self.resolved_remote_turn_outcomes.len()),
            wiring_obligations: self
                .pending_route_installs
                .len()
                .saturating_add(self.pending_external_route_installs.len())
                .saturating_add(self.pending_recipient_trust.len())
                .saturating_add(self.owed_edge_repairs.len()),
            external_edge_repairs_owed: self.owed_external_edge_repairs.len(),
            declared_apply_open: self.declared_apply_open,
            constructions_held: self
                .identity_entry_constructions_held
                .len()
                .saturating_add(self.identity_entry_constructions_activating.len()),
            adaptive_run_open: self.adaptive_active_run.is_some(),
            host_binds_requested: self
                .host_bind_phase
                .values()
                .filter(|phase| **phase == HostBindPhase::Requested)
                .count(),
            kickoff_callbacks_pending: self.member_kickoff_callback_pending.len(),
            session_ingress_detaches_pending: self.pending_session_ingress_detach_runtime_ids.len(),
        }
    }

    /// Whether a lifecycle operation of `agent_identity`'s member is in
    /// flight: its spawn, a wake, its retirement, its identity entry's
    /// removal or archive, or the identity's held construction (held or
    /// activating). These are the facts on which the declared apply's verdict
    /// rule leaves a declaration of the identity to the next apply
    /// (`identity_entry_verdict`'s `lifecycle_in_flight`, the verdict
    /// `LifecycleInFlight`), read as the rule reads them.
    pub fn member_lifecycle_in_flight_for_identity(&self, agent_identity: &AgentIdentity) -> bool {
        self.spawn_exec_phase.contains_key(agent_identity)
            || self.member_wake_attempts.contains_key(agent_identity)
            || self
                .identity_to_runtime
                .get(agent_identity)
                .is_some_and(|runtime_id| {
                    self.member_state_markers.get(runtime_id) == Some(&MobMemberState::Retiring)
                })
            || self.identity_entry_removing.contains(agent_identity)
            || self.identity_entry_archiving.contains(agent_identity)
            || self
                .identity_entry_constructions_held
                .contains_key(agent_identity)
            || self
                .identity_entry_constructions_activating
                .contains_key(agent_identity)
    }

    /// Project kickoff truth for a member from the generated phase sets.
    pub fn kickoff_material_for_member_id(
        &self,
        member_id: &str,
    ) -> Option<MobMemberKickoffMaterial> {
        // Kickoff phase sets/maps are `AgentIdentity`-keyed; build the typed key
        // once for all lookups.
        let identity = AgentIdentity::from(member_id);
        let mut phase = None;
        for (contains, candidate) in [
            (
                self.member_kickoff_pending.contains(&identity),
                KickoffPhase::Pending,
            ),
            (
                self.member_kickoff_starting.contains(&identity),
                KickoffPhase::Starting,
            ),
            (
                self.member_kickoff_callback_pending.contains(&identity),
                KickoffPhase::CallbackPending,
            ),
            (
                self.member_kickoff_started.contains(&identity),
                KickoffPhase::Started,
            ),
            (
                self.member_kickoff_failed.contains(&identity),
                KickoffPhase::Failed,
            ),
            (
                self.member_kickoff_cancelled.contains(&identity),
                KickoffPhase::Cancelled,
            ),
        ] {
            if contains {
                if phase.replace(candidate).is_some() {
                    return None;
                }
            }
        }
        let phase = phase?;
        let error = match phase {
            KickoffPhase::Failed => Some(self.member_kickoff_error.get(&identity)?.clone()),
            KickoffPhase::Pending
            | KickoffPhase::Starting
            | KickoffPhase::CallbackPending
            | KickoffPhase::Started
            | KickoffPhase::Cancelled => None,
        };
        Some(MobMemberKickoffMaterial { phase, error })
    }
}

#[cfg(test)]
mod tests {
    /// The one predicate the startup restore skips on: only a registration
    /// hook call's code reads as a registration refusal; no code, and a
    /// runtime binding refusal's code, do not.
    #[test]
    fn only_a_registration_hook_code_reads_as_a_registration_refusal() {
        let identity = super::AgentIdentity("member".into());
        let mut state = super::MobMachineState::default();
        assert_eq!(
            state.member_registration_refusal_for_identity(&identity),
            None
        );
        state
            .member_restore_failure_codes
            .insert(identity.clone(), "runtime_refused".into());
        assert_eq!(
            state.member_registration_refusal_for_identity(&identity),
            None
        );
        for call in [
            crate::MemberRegistrationHookCall::SelectDestination,
            crate::MemberRegistrationHookCall::SelectAgentMandate,
            crate::MemberRegistrationHookCall::PrepareMemberSurface,
            crate::MemberRegistrationHookCall::VerifyMemberSurface,
        ] {
            state
                .member_restore_failure_codes
                .insert(identity.clone(), call.as_code().into());
            assert_eq!(
                state.member_registration_refusal_for_identity(&identity),
                Some(call)
            );
        }
    }

    use super::*;

    fn begin_completion_lifecycle_quiesce(
        authority: &mut MobMachineAuthority,
        intent: PlacedCompletionLifecycleIntentKind,
    ) {
        MobMachineMutator::apply(
            authority,
            MobMachineInput::BeginPlacedCompletionLifecycleQuiesce { intent },
        )
        .expect("completion lifecycle must enter exact quiesce intent before terminalization");
    }

    fn quota_obligation(identity_suffix: usize, sequence: u64) -> RemoteTurnObligation {
        RemoteTurnObligation {
            agent_identity: AgentIdentity(format!("member-{identity_suffix}")),
            host_id: HostId("host-b".to_string()),
            host_binding_generation: 1,
            member_session_id: SessionId(format!("session-{identity_suffix}")),
            generation: Generation(0),
            fence_token: FenceToken(1),
            dispatch_sequence: sequence,
            input_id: InputId(format!("input-{identity_suffix}-{sequence}")),
            run_id: RunId(format!("run-{identity_suffix}-{sequence}")),
            step_id: StepId(format!("step-{identity_suffix}-{sequence}")),
        }
    }

    #[test]
    fn remote_turn_custody_quota_accepts_256_and_rejects_257_per_member_host() {
        let pending = (1..=256)
            .map(|sequence| quota_obligation(0, sequence))
            .collect::<std::collections::BTreeSet<_>>();
        let empty = std::collections::BTreeSet::new();
        assert_eq!(pending.len(), 256);
        assert!(
            !MobMachineAuthority::mob_machine_remote_turn_custody_admits(
                &pending,
                &empty,
                &empty,
                &quota_obligation(0, 257),
            ),
            "the 257th obligation for one member+host must be rejected"
        );
        let first_256 = pending.iter().take(255).cloned().collect();
        assert!(
            MobMachineAuthority::mob_machine_remote_turn_custody_admits(
                &first_256,
                &empty,
                &empty,
                &quota_obligation(0, 256),
            ),
            "the 256th obligation for one member+host remains admissible"
        );
    }

    #[test]
    fn remote_turn_custody_global_quota_rejects_row_4097_across_members() {
        let pending = (0..4096)
            .map(|member| quota_obligation(member, member as u64 + 1))
            .collect::<std::collections::BTreeSet<_>>();
        let empty = std::collections::BTreeSet::new();
        assert_eq!(pending.len(), 4096);
        assert!(
            !MobMachineAuthority::mob_machine_remote_turn_custody_admits(
                &pending,
                &empty,
                &empty,
                &quota_obligation(4096, 4097),
            ),
            "the global 4097th custody row must be rejected"
        );
    }

    fn seed_run(authority: &mut MobMachineAuthority, run_id: &RunId) {
        MobMachineMutator::apply(
            authority,
            MobMachineInput::CreateRunSeed {
                run_id: run_id.clone(),
                step_ids: Default::default(),
                ordered_steps: Vec::new(),
                step_status: Default::default(),
                output_recorded: Default::default(),
                step_condition_results: Default::default(),
                step_has_conditions: Default::default(),
                step_dependencies: Default::default(),
                step_dependency_modes: Default::default(),
                step_branches: Default::default(),
                step_collection_policies: Default::default(),
                step_quorum_thresholds: Default::default(),
                step_target_counts: Default::default(),
                step_target_success_counts: Default::default(),
                step_target_terminal_failure_counts: Default::default(),
                escalation_threshold: 0,
                max_step_retries: 0,
                max_active_nodes: 0,
                max_active_frames: 0,
                max_frame_depth: 0,
            },
        )
        .expect("CreateRunSeed should be accepted before child seed");
    }

    fn seed_membership_committed_member(
        authority: &mut MobMachineAuthority,
        identity: &AgentIdentity,
        runtime_id: &AgentRuntimeId,
    ) -> SessionId {
        seed_membership_committed_member_wired(authority, identity, runtime_id, false)
    }

    /// `seed_membership_committed_member` whose membership commit carries
    /// `definition_wiring_exempt`.
    fn seed_membership_committed_member_wired(
        authority: &mut MobMachineAuthority,
        identity: &AgentIdentity,
        runtime_id: &AgentRuntimeId,
        definition_wiring_exempt: bool,
    ) -> SessionId {
        seed_membership_committed_member_with(
            authority,
            identity,
            runtime_id,
            definition_wiring_exempt,
            false,
        )
    }

    /// `seed_membership_committed_member_wired` whose spawn ladder opens
    /// with `entry_custody`: the membership commit then records the member
    /// an identity entry.
    fn seed_membership_committed_member_with(
        authority: &mut MobMachineAuthority,
        identity: &AgentIdentity,
        runtime_id: &AgentRuntimeId,
        definition_wiring_exempt: bool,
        entry_custody: bool,
    ) -> SessionId {
        let bridge_session_id = SessionId::from(format!("session-{}", identity.0.as_str()));
        let profile_material_digest = format!("test-profile-digest-{}", identity.0.as_str());
        MobMachineMutator::apply(
            authority,
            MobMachineInput::AuthorizeSpawnProfile {
                agent_identity: identity.clone(),
                profile_name: "test".to_string(),
                model: "test-model".to_string(),
                profile_material_digest: profile_material_digest.clone(),
                tool_config_digest: "test-tool-config-digest".to_string(),
                skills_digest: "test-skills-digest".to_string(),
                provider_params_digest: None,
                output_schema_digest: None,
                external_addressable: true,
                resolved_spec_digest: None,
            },
        )
        .expect("AuthorizeSpawnProfile should seed live member authority");
        MobMachineMutator::apply(
            authority,
            MobMachineInput::BeginSpawnExec {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id.clone(),
                fence_token: FenceToken(7),
                generation: Generation(0),
                profile_material_digest: profile_material_digest.clone(),
                external_addressable: true,
                runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                bridge_session_id: Some(bridge_session_id.clone()),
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
                entry_custody,
                created_custody: false,
                member_work_orders_required: false,
            },
        )
        .expect("BeginSpawnExec should open the spawn-exec phase");
        MobMachineMutator::apply(
            authority,
            MobMachineInput::CommitSpawnMembership {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id.clone(),
                fence_token: FenceToken(7),
                generation: Generation(0),
                profile_material_digest,
                external_addressable: true,
                runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                bridge_session_id: Some(bridge_session_id.clone()),
                replacing: None,
                member_peer_endpoint: None,
                spec_digest_echo: None,
                ack_engine_version: None,
                placed_spawn_id: None,
                provision_operation_id: None,
                definition_wiring_exempt,
            },
        )
        .expect("CommitSpawnMembership should seed a live member through machine authority");
        bridge_session_id
    }

    fn seed_live_member(
        authority: &mut MobMachineAuthority,
        identity: &AgentIdentity,
        runtime_id: &AgentRuntimeId,
    ) -> SessionId {
        seed_live_member_wired(authority, identity, runtime_id, false)
    }

    /// `seed_live_member` whose membership commit carries
    /// `definition_wiring_exempt`.
    fn seed_live_member_wired(
        authority: &mut MobMachineAuthority,
        identity: &AgentIdentity,
        runtime_id: &AgentRuntimeId,
        definition_wiring_exempt: bool,
    ) -> SessionId {
        let bridge_session_id = seed_membership_committed_member_wired(
            authority,
            identity,
            runtime_id,
            definition_wiring_exempt,
        );
        MobMachineMutator::apply(
            authority,
            MobMachineInput::CommitSpawnActivation {
                agent_identity: identity.clone(),
            },
        )
        .expect("CommitSpawnActivation should settle the seeded live member");
        bridge_session_id
    }

    /// The shape replay leaves a seeded member in: Dormant, with no epoch and
    /// no startup binding ladder (replay never materializes; only the boot
    /// plan or a wake does).
    fn as_replayed_dormant(
        mut state: MobMachineState,
        identity: &AgentIdentity,
        runtime_id: &AgentRuntimeId,
    ) -> MobMachineState {
        state
            .member_materialization
            .insert(identity.clone(), MemberMaterializationPhase::Dormant);
        state.member_materialization_epoch.remove(identity);
        state.member_startup_binding_requested.remove(runtime_id);
        state.member_startup_runtime_ready.remove(runtime_id);
        state.member_startup_ready.remove(runtime_id);
        state
    }

    fn abandon_open_wake(authority: &mut MobMachineAuthority, identity: &AgentIdentity) {
        let attempt = *authority
            .state()
            .member_wake_attempts
            .get(identity)
            .expect("the explicit resume holds an open wake attempt");
        authority
            .apply_signal(MobMachineSignal::AbandonMemberWake {
                agent_identity: identity.clone(),
                attempt,
                kind: MemberWakeAbandonKind::Unsettled,
                reason: "explicit resume rolled back".to_string(),
            })
            .expect("the rollback abandons its open attempt");
    }

    fn explicit_resume_fixture() -> (
        MobMachineAuthority,
        ResumeAttemptId,
        AgentIdentity,
        ResumeMemberBinding,
    ) {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("resume-member");
        let runtime_id = AgentRuntimeId::from("resume-member:0");
        let session_id = seed_live_member(&mut authority, &identity, &runtime_id);
        let binding = ResumeMemberBinding {
            fence_token: *authority
                .state()
                .identity_runtime_fence_tokens
                .get(&identity)
                .expect("fence"),
            agent_runtime_id: runtime_id,
            session_id,
            definition_epoch: authority.state().definition_epoch,
        };
        begin_completion_lifecycle_quiesce(
            &mut authority,
            PlacedCompletionLifecycleIntentKind::Stop,
        );
        MobMachineMutator::apply(&mut authority, MobMachineInput::Stop).expect("stop");
        let attempt = ResumeAttemptId("resume-attempt".to_string());
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::BeginExplicitResume {
                attempt: attempt.clone(),
            },
        )
        .expect("begin resume");
        (authority, attempt, identity, binding)
    }

    fn commit_explicit_resume(authority: &mut MobMachineAuthority, attempt: &ResumeAttemptId) {
        MobMachineMutator::apply(
            authority,
            MobMachineInput::SettleExplicitResumePreparation {
                attempt: attempt.clone(),
            },
        )
        .expect("preparation settled");
        MobMachineMutator::apply(authority, MobMachineInput::Resume).expect("durable resume");
    }

    /// #1500: a spawn that completes into a Stopped mob closes its pending
    /// slot, holds the members (the new one included) and leaves the mob
    /// Stopped. Only ResumeStopped leaves Stopped, and it releases the member
    /// run starts exactly once.
    #[test]
    fn spawn_completing_into_a_stopped_mob_leaves_it_stopped_until_resume() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("held-member");
        let runtime_id = AgentRuntimeId::from("held-member:0");
        seed_live_member(&mut authority, &identity, &runtime_id);
        let spawning = AgentIdentity::from("spawning-member");
        authority
            .apply_signal(MobMachineSignal::StageSpawn {
                agent_identity: spawning.clone(),
                session_id: SessionId::from("spawning-session"),
            })
            .expect("stage a spawn while Running");
        let quiesce = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::BeginPlacedCompletionLifecycleQuiesce {
                intent: PlacedCompletionLifecycleIntentKind::Stop,
            },
        )
        .expect("begin the stop quiesce");
        assert!(
            quiesce
                .effects()
                .iter()
                .any(|effect| matches!(effect, MobMachineEffect::HoldMemberRunStarts)),
            "the stop holds the members"
        );
        MobMachineMutator::apply(&mut authority, MobMachineInput::Stop).expect("stop");

        let completed = authority
            .apply_signal(MobMachineSignal::CompleteSpawn {
                agent_identity: spawning,
            })
            .expect("the spawn completes into the stopped mob");
        assert_eq!(authority.state().lifecycle_phase, MobPhase::Stopped);
        assert_eq!(authority.state().pending_spawn_count, 0);
        assert!(
            completed
                .effects()
                .iter()
                .any(|effect| matches!(effect, MobMachineEffect::HoldMemberRunStarts)),
            "the completion holds the members, the new one included"
        );
        assert!(
            !completed
                .effects()
                .iter()
                .any(|effect| matches!(effect, MobMachineEffect::ReleaseMemberRunStarts)),
            "a spawn completion releases nothing"
        );

        let attempt = ResumeAttemptId("resume-after-spawn".to_string());
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::BeginExplicitResume {
                attempt: attempt.clone(),
            },
        )
        .expect("begin resume");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::SettleExplicitResumePreparation { attempt },
        )
        .expect("preparation settled");
        let resumed =
            MobMachineMutator::apply(&mut authority, MobMachineInput::Resume).expect("resume");
        assert_eq!(authority.state().lifecycle_phase, MobPhase::Running);
        assert_eq!(
            resumed
                .effects()
                .iter()
                .filter(|effect| matches!(effect, MobMachineEffect::ReleaseMemberRunStarts))
                .count(),
            1,
            "resume releases the held members exactly once"
        );
    }

    #[test]
    fn explicit_resume_cancellation_retains_preparation_until_settlement() {
        let (mut authority, attempt, _, _) = explicit_resume_fixture();
        assert!(MobMachineMutator::apply(&mut authority, MobMachineInput::Resume).is_err());
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::CancelExplicitResume {
                attempt: attempt.clone(),
            },
        )
        .expect("request cancellation");
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::FinishExplicitResume {
                    attempt: attempt.clone(),
                },
            )
            .is_err()
        );
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::BeginExplicitResume {
                    attempt: ResumeAttemptId("successor".to_string()),
                },
            )
            .is_err()
        );
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::SettleExplicitResumePreparation {
                attempt: attempt.clone(),
            },
        )
        .expect("owner confirms preparation settled");
        assert!(MobMachineMutator::apply(&mut authority, MobMachineInput::Resume).is_err());
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::FinishExplicitResume {
                attempt: attempt.clone(),
            },
        )
        .expect("cancel only after settlement");
        assert_eq!(authority.state().lifecycle_phase, MobPhase::Stopped);
        let successor = ResumeAttemptId("successor".to_string());
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::BeginExplicitResume { attempt: successor },
        )
        .expect("successor may start");
        let before = authority.state().clone();
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::SettleExplicitResumePreparation { attempt },
            )
            .is_err()
        );
        assert_eq!(authority.state(), &before);
    }

    #[test]
    fn explicit_resume_member_cancel_requires_exact_cleanup_settlement() {
        let (mut authority, attempt, identity, binding) = explicit_resume_fixture();
        commit_explicit_resume(&mut authority, &attempt);
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::AuthorizeExplicitResumeMember {
                attempt: attempt.clone(),
                agent_identity: identity.clone(),
                binding: binding.clone(),
            },
        )
        .expect("authorize exact member");
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::BeginExplicitResumeReadiness {
                    attempt: attempt.clone(),
                },
            )
            .is_err()
        );
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::CancelExplicitResume {
                attempt: attempt.clone(),
            },
        )
        .expect("cancel");
        let classified = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ClassifyExplicitResumeMemberOutcome {
                attempt: attempt.clone(),
                agent_identity: identity.clone(),
                binding: binding.clone(),
            },
        )
        .expect("classify late outcome");
        assert!(classified.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::ExplicitResumeMemberOutcomeClassified {
                disposition: ResumeMemberOutcomeDisposition::RollbackRequired,
                ..
            }
        )));
        assert_eq!(
            authority.state().explicit_resume_member_work.get(&identity),
            Some(&binding)
        );
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::FinishExplicitResume {
                    attempt: attempt.clone(),
                },
            )
            .is_err()
        );
        let mut stale = binding.clone();
        stale.fence_token = FenceToken(binding.fence_token.0 + 1);
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::SettleExplicitResumeMember {
                    attempt: attempt.clone(),
                    agent_identity: identity.clone(),
                    binding: stale,
                },
            )
            .is_err()
        );
        // The resume settles from its wake attempt's outcome: while the
        // attempt is open the member has an owner, and the settle waits.
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::SettleExplicitResumeMember {
                    attempt: attempt.clone(),
                    agent_identity: identity.clone(),
                    binding: binding.clone(),
                },
            )
            .is_err(),
            "an open wake attempt keeps the member's resume work unsettled"
        );
        abandon_open_wake(&mut authority, &identity);
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::SettleExplicitResumeMember {
                attempt: attempt.clone(),
                agent_identity: identity,
                binding,
            },
        )
        .expect("exact cleanup receipt");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::FinishExplicitResume { attempt },
        )
        .expect("settled cancellation");
        assert!(authority.state().explicit_resume_attempt.is_none());
    }

    #[test]
    fn explicit_resume_success_requires_readiness_and_topology_settlement() {
        let (mut authority, attempt, _, _) = explicit_resume_fixture();
        commit_explicit_resume(&mut authority, &attempt);
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::FinishExplicitResume {
                    attempt: attempt.clone(),
                },
            )
            .is_err(),
            "Running is not a completed Resume"
        );
        for input in [
            MobMachineInput::BeginExplicitResumeReadiness {
                attempt: attempt.clone(),
            },
            MobMachineInput::SettleExplicitResumeReadiness {
                attempt: attempt.clone(),
            },
            MobMachineInput::BeginExplicitResumeTopology {
                attempt: attempt.clone(),
            },
        ] {
            MobMachineMutator::apply(&mut authority, input).expect("advance resume");
        }
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::FinishExplicitResume {
                    attempt: attempt.clone(),
                },
            )
            .is_err(),
            "topology effects still own work"
        );
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::SettleExplicitResumeTopology {
                attempt: attempt.clone(),
            },
        )
        .expect("topology owner settled");
        let finished = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::FinishExplicitResume { attempt },
        )
        .expect("finish settled resume");
        assert!(finished.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::ExplicitResumeFinished {
                cancelled: false,
                ..
            }
        )));
    }

    #[test]
    fn explicit_resume_rollback_retains_authority_until_cleanup_acknowledges() {
        let (mut authority, attempt, _, _) = explicit_resume_fixture();
        for input in [
            MobMachineInput::SettleExplicitResumePreparation {
                attempt: attempt.clone(),
            },
            MobMachineInput::CancelExplicitResume {
                attempt: attempt.clone(),
            },
            MobMachineInput::BeginExplicitResumeCleanup {
                attempt: attempt.clone(),
            },
        ] {
            MobMachineMutator::apply(&mut authority, input).expect("begin owned rollback");
        }
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::FinishExplicitResume {
                    attempt: attempt.clone(),
                },
            )
            .is_err()
        );
        assert!(
            MobMachineMutator::apply(&mut authority, MobMachineInput::Shutdown).is_err(),
            "shutdown must not erase retained cleanup"
        );
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::SettleExplicitResumeCleanup {
                attempt: attempt.clone(),
            },
        )
        .expect("owner acknowledges cleanup");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::FinishExplicitResume { attempt },
        )
        .expect("settled rollback may finish");
        assert!(authority.state().explicit_resume_attempt.is_none());
    }

    #[test]
    fn explicit_resume_stale_binding_can_only_settle_its_own_custody() {
        let (mut authority, attempt, identity, binding) = explicit_resume_fixture();
        commit_explicit_resume(&mut authority, &attempt);
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::AuthorizeExplicitResumeMember {
                attempt: attempt.clone(),
                agent_identity: identity.clone(),
                binding: binding.clone(),
            },
        )
        .expect("authorize predecessor work");
        let successor_session = SessionId::from("successor-session");
        authority
            .apply_signal(MobMachineSignal::RecoverMemberSessionBinding {
                agent_identity: identity.clone(),
                agent_runtime_id: binding.agent_runtime_id.clone(),
                bridge_session_id: successor_session.clone(),
                replacing: Some(binding.session_id.clone()),
            })
            .expect("replace the current session binding");
        let mut successor = binding.clone();
        successor.session_id = successor_session.clone();
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::AuthorizeExplicitResumeMember {
                    attempt: attempt.clone(),
                    agent_identity: identity.clone(),
                    binding: successor,
                },
            )
            .is_err(),
            "one identity cannot issue overlapping resume construction permits"
        );
        let classified = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ClassifyExplicitResumeMemberOutcome {
                attempt: attempt.clone(),
                agent_identity: identity.clone(),
                binding: binding.clone(),
            },
        )
        .expect("classify old result");
        assert!(classified.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::ExplicitResumeMemberOutcomeClassified {
                disposition: ResumeMemberOutcomeDisposition::RollbackRequired,
                ..
            }
        )));
        // The same incarnation's session changed under the resume's open
        // attempt: the rollback closes that attempt before the settle.
        abandon_open_wake(&mut authority, &identity);
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::SettleExplicitResumeMember {
                attempt,
                agent_identity: identity.clone(),
                binding,
            },
        )
        .expect("acknowledge old resource cleanup");
        assert_eq!(
            authority.state().member_session_bindings.get(&identity),
            Some(&successor_session)
        );
        assert!(
            !authority
                .state()
                .member_restore_failures
                .contains_key(&identity)
        );
    }

    #[test]
    fn explicit_resume_definition_change_invalidates_earlier_materialization() {
        let (mut authority, attempt, identity, binding) = explicit_resume_fixture();
        commit_explicit_resume(&mut authority, &attempt);
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::AuthorizeExplicitResumeMember {
                attempt: attempt.clone(),
                agent_identity: identity.clone(),
                binding: binding.clone(),
            },
        )
        .expect("authorize original definition");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::AdvanceDefinitionEpoch {
                expected_epoch: binding.definition_epoch,
                next_epoch: binding.definition_epoch + 1,
            },
        )
        .expect("publish a later definition");
        let classified = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ClassifyExplicitResumeMemberOutcome {
                attempt,
                agent_identity: identity,
                binding,
            },
        )
        .expect("classify stale definition result");
        assert!(classified.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::ExplicitResumeMemberOutcomeClassified {
                disposition: ResumeMemberOutcomeDisposition::RollbackRequired,
                ..
            }
        )));
    }

    #[test]
    fn no_binding_retire_cannot_erase_pending_session_retirement() {
        for stopped in [false, true] {
            let mut authority = MobMachineAuthority::new();
            let identity = AgentIdentity::from(if stopped {
                "stopped-releasing-member"
            } else {
                "running-releasing-member"
            });
            let runtime_id = AgentRuntimeId::from(format!("{}:0", identity.0));
            let session_id = seed_live_member(&mut authority, &identity, &runtime_id);
            let mob_id = MobId::from("pending-retirement-correlation");
            if stopped {
                begin_completion_lifecycle_quiesce(
                    &mut authority,
                    PlacedCompletionLifecycleIntentKind::Stop,
                );
                MobMachineMutator::apply(&mut authority, MobMachineInput::Stop)
                    .expect("stop seeded authority");
            }

            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::Retire {
                    mob_id: mob_id.clone(),
                    agent_runtime_id: runtime_id.clone(),
                    agent_identity: identity.clone(),
                    generation: Generation(0),
                    releasing: Some(session_id.clone()),
                    session_id: Some(session_id.clone()),
                },
            )
            .expect("open releasing retirement");
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::SessionIngressDetachedForMobDestroy {
                    mob_id: mob_id.clone(),
                    agent_runtime_id: runtime_id.clone(),
                },
            )
            .expect("close retirement ingress detach");

            assert_eq!(
                authority
                    .state()
                    .runtime_retire_pending_sessions
                    .get(&runtime_id),
                Some(&session_id)
            );
            assert!(
                MobMachineMutator::apply(
                    &mut authority,
                    MobMachineInput::Retire {
                        mob_id,
                        agent_runtime_id: runtime_id.clone(),
                        agent_identity: identity,
                        generation: Generation(0),
                        releasing: None,
                        session_id: None,
                    },
                )
                .is_err(),
                "a no-binding retry must not reclassify a session retirement"
            );
            assert_eq!(
                authority
                    .state()
                    .runtime_retire_pending_sessions
                    .get(&runtime_id),
                Some(&session_id),
                "rejected retry must retain exact session correlation"
            );
        }
    }

    #[test]
    fn spawn_many_failure_cause_is_generated_from_observation() {
        let mut authority = MobMachineAuthority::new();
        let transition = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ClassifySpawnManyFailure {
                observation: MobSpawnManyFailureObservationKind::SupervisorRotationIncomplete,
            },
        )
        .expect("spawn_many failure observation should be classified");
        assert!(transition.effects().iter().any(|effect| {
            matches!(
                effect,
                MobMachineEffect::SpawnManyFailureClassified {
                    observation: MobSpawnManyFailureObservationKind::SupervisorRotationIncomplete,
                    cause: MobSpawnManyFailureCauseKind::WiringError,
                }
            )
        }));

        let transition = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ClassifySpawnManyFailure {
                observation: MobSpawnManyFailureObservationKind::ProfileNotFound,
            },
        )
        .expect("spawn_many profile observation should be classified");
        assert!(transition.effects().iter().any(|effect| {
            matches!(
                effect,
                MobMachineEffect::SpawnManyFailureClassified {
                    observation: MobSpawnManyFailureObservationKind::ProfileNotFound,
                    cause: MobSpawnManyFailureCauseKind::ProfileNotFound,
                }
            )
        }));
    }

    #[test]
    fn flow_topology_edge_admission_verdict_is_decided_by_machine() {
        // Allow rule -> Admitted, regardless of mode.
        let mut authority = MobMachineAuthority::new();
        let transition = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ResolveFlowDelegationEdgeAdmission {
                from_role: "lead".to_owned(),
                to_role: "worker".to_owned(),
                rule_verdict: MobFlowDelegationEdgeRuleVerdictKind::Allow,
                mode: MobFlowDelegationEdgeModeKind::Strict,
            },
        )
        .expect("allow rule should resolve an admission verdict");
        assert!(transition.effects().iter().any(|effect| {
            matches!(
                effect,
                MobMachineEffect::FlowDelegationEdgeAdmissionResolved {
                    admission: MobFlowDelegationEdgeAdmissionKind::Admitted,
                    ..
                }
            )
        }));

        // Deny rule + Strict mode -> DeniedStrict (the shell mirrors this as a
        // TopologyViolation block). The block decision is the machine's, not
        // the shell's.
        let transition = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ResolveFlowDelegationEdgeAdmission {
                from_role: "lead".to_owned(),
                to_role: "worker".to_owned(),
                rule_verdict: MobFlowDelegationEdgeRuleVerdictKind::Deny,
                mode: MobFlowDelegationEdgeModeKind::Strict,
            },
        )
        .expect("deny rule in strict mode should resolve an admission verdict");
        assert!(transition.effects().iter().any(|effect| {
            matches!(
                effect,
                MobMachineEffect::FlowDelegationEdgeAdmissionResolved {
                    admission: MobFlowDelegationEdgeAdmissionKind::DeniedStrict,
                    ..
                }
            )
        }));

        // Deny rule + Advisory mode -> DeniedAdvisory (warn-and-proceed).
        let transition = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ResolveFlowDelegationEdgeAdmission {
                from_role: "lead".to_owned(),
                to_role: "worker".to_owned(),
                rule_verdict: MobFlowDelegationEdgeRuleVerdictKind::Deny,
                mode: MobFlowDelegationEdgeModeKind::Advisory,
            },
        )
        .expect("deny rule in advisory mode should resolve an admission verdict");
        let admission = transition.effects().iter().find_map(|effect| match effect {
            MobMachineEffect::FlowDelegationEdgeAdmissionResolved {
                from_role,
                to_role,
                admission,
            } => Some((from_role.clone(), to_role.clone(), *admission)),
            _ => None,
        });
        assert_eq!(
            admission,
            Some((
                "lead".to_owned(),
                "worker".to_owned(),
                MobFlowDelegationEdgeAdmissionKind::DeniedAdvisory
            ))
        );
    }

    #[test]
    fn remote_member_runtime_terminality_is_decided_by_machine() {
        use MobRemoteMemberRuntimeObservedState as Observed;
        use MobRemoteMemberRuntimeTerminality as Terminality;
        let terminal_cases = [Observed::Retired, Observed::Stopped, Observed::Destroyed];
        let non_terminal_cases = [
            Observed::Initializing,
            Observed::Idle,
            Observed::Attached,
            Observed::Running,
        ];
        for (cases, expected) in [
            (terminal_cases.as_slice(), Terminality::Terminal),
            (non_terminal_cases.as_slice(), Terminality::NonTerminal),
        ] {
            for observed in cases {
                let mut authority = MobMachineAuthority::new();
                let transition = MobMachineMutator::apply(
                    &mut authority,
                    MobMachineInput::ClassifyRemoteMemberRuntimeObservation {
                        observed_state: *observed,
                    },
                )
                .expect("runtime observation should resolve a terminality verdict");
                let verdict = transition.effects().iter().find_map(|effect| match effect {
                    MobMachineEffect::RemoteMemberRuntimeTerminalityClassified {
                        observed_state,
                        terminality,
                    } => Some((*observed_state, *terminality)),
                    _ => None,
                });
                assert_eq!(verdict, Some((*observed, expected)), "for {observed:?}");
            }
        }
    }

    /// FOLD B: the machine — not the shell — owns the privileged-argument SET
    /// membership policy (OR-ing each per-argument presence fact) and the
    /// `manage_scope_present || profile_scope_contains` disjunction. The shell
    /// feeds RAW per-argument presence bools and a raw per-profile set-membership
    /// fact; the machine composes the verdict.
    #[test]
    fn spawn_member_admission_is_decided_by_machine() {
        use MobSpawnMemberAdmissionKind as Admission;

        // Helper: build the input with all-false privileged args except the
        // selected ones, set by a mutator closure.
        fn input(
            manage: bool,
            profile_contains: bool,
            set_privileged: impl FnOnce(&mut MobMachineInput),
        ) -> MobMachineInput {
            let mut input = MobMachineInput::ResolveSpawnMemberAdmission {
                manage_scope_present: manage,
                profile_scope_contains: profile_contains,
                privileged_resume_bridge_session_present: false,
                privileged_resume_session_present: false,
                privileged_backend_present: false,
                privileged_runtime_mode_present: false,
                privileged_launch_mode_present: false,
                privileged_tool_access_policy_present: false,
                privileged_tooling_present: false,
                privileged_auth_binding_present: false,
                privileged_binding_present: false,
                privileged_placement_present: false,
            };
            set_privileged(&mut input);
            input
        }

        fn resolve(input: MobMachineInput) -> Option<MobSpawnMemberAdmissionKind> {
            let mut authority = MobMachineAuthority::new();
            let transition = MobMachineMutator::apply(&mut authority, input)
                .expect("spawn-member admission should resolve a verdict");
            transition.effects().iter().find_map(|effect| match effect {
                MobMachineEffect::SpawnMemberAdmissionResolved { admission } => Some(*admission),
                _ => None,
            })
        }

        // manage scope present -> Allowed regardless of profile/privileged.
        assert_eq!(
            resolve(input(true, false, |_| {})),
            Some(Admission::Allowed),
            "manage scope allows"
        );
        assert_eq!(
            resolve(input(true, true, |i| {
                if let MobMachineInput::ResolveSpawnMemberAdmission {
                    privileged_backend_present,
                    ..
                } = i
                {
                    *privileged_backend_present = true;
                }
            })),
            Some(Admission::Allowed),
            "manage scope allows even with privileged args"
        );

        // No manage scope + ANY privileged arg present -> Denied. Exercise EACH
        // privileged field independently to prove the machine ORs the full SET.
        let privileged_setters: [(&str, fn(&mut MobMachineInput)); 10] = [
            ("resume_bridge_session", |i| {
                if let MobMachineInput::ResolveSpawnMemberAdmission {
                    privileged_resume_bridge_session_present,
                    ..
                } = i
                {
                    *privileged_resume_bridge_session_present = true;
                }
            }),
            ("resume_session", |i| {
                if let MobMachineInput::ResolveSpawnMemberAdmission {
                    privileged_resume_session_present,
                    ..
                } = i
                {
                    *privileged_resume_session_present = true;
                }
            }),
            ("backend", |i| {
                if let MobMachineInput::ResolveSpawnMemberAdmission {
                    privileged_backend_present,
                    ..
                } = i
                {
                    *privileged_backend_present = true;
                }
            }),
            ("runtime_mode", |i| {
                if let MobMachineInput::ResolveSpawnMemberAdmission {
                    privileged_runtime_mode_present,
                    ..
                } = i
                {
                    *privileged_runtime_mode_present = true;
                }
            }),
            ("launch_mode", |i| {
                if let MobMachineInput::ResolveSpawnMemberAdmission {
                    privileged_launch_mode_present,
                    ..
                } = i
                {
                    *privileged_launch_mode_present = true;
                }
            }),
            ("tool_access_policy", |i| {
                if let MobMachineInput::ResolveSpawnMemberAdmission {
                    privileged_tool_access_policy_present,
                    ..
                } = i
                {
                    *privileged_tool_access_policy_present = true;
                }
            }),
            ("tooling", |i| {
                if let MobMachineInput::ResolveSpawnMemberAdmission {
                    privileged_tooling_present,
                    ..
                } = i
                {
                    *privileged_tooling_present = true;
                }
            }),
            ("auth_binding", |i| {
                if let MobMachineInput::ResolveSpawnMemberAdmission {
                    privileged_auth_binding_present,
                    ..
                } = i
                {
                    *privileged_auth_binding_present = true;
                }
            }),
            // An identity spec's runtime binding and placement (0.9.9).
            ("binding", |i| {
                if let MobMachineInput::ResolveSpawnMemberAdmission {
                    privileged_binding_present,
                    ..
                } = i
                {
                    *privileged_binding_present = true;
                }
            }),
            ("placement", |i| {
                if let MobMachineInput::ResolveSpawnMemberAdmission {
                    privileged_placement_present,
                    ..
                } = i
                {
                    *privileged_placement_present = true;
                }
            }),
        ];
        for (label, setter) in privileged_setters {
            // Even with profile scope, a privileged arg without manage scope denies.
            assert_eq!(
                resolve(input(false, true, setter)),
                Some(Admission::Denied),
                "privileged arg {label} without manage scope must deny"
            );
        }

        // No manage scope, no privileged args, profile scope contains -> Allowed.
        assert_eq!(
            resolve(input(false, true, |_| {})),
            Some(Admission::Allowed),
            "profile scope allows when no privileged args and no manage scope"
        );

        // No manage scope, no privileged args, no profile scope -> Denied.
        assert_eq!(
            resolve(input(false, false, |_| {})),
            Some(Admission::Denied),
            "no scope denies"
        );
    }

    #[test]
    fn current_mob_admission_is_decided_by_machine() {
        use MobCurrentMobAdmissionKind as Admission;
        // can_manage_mob -> expected verdict.
        let cases = [(true, Admission::Allowed), (false, Admission::Denied)];
        for (can_manage_mob, expected) in cases {
            let mut authority = MobMachineAuthority::new();
            let transition = MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::ResolveCurrentMobAdmission { can_manage_mob },
            )
            .expect("current-mob admission should resolve a verdict");
            let admission = transition.effects().iter().find_map(|effect| match effect {
                MobMachineEffect::CurrentMobAdmissionResolved { admission } => Some(*admission),
                _ => None,
            });
            assert_eq!(
                admission,
                Some(expected),
                "for can_manage_mob={can_manage_mob}"
            );
        }
    }

    #[test]
    fn spawn_tool_admission_is_decided_by_machine() {
        use MobSpawnToolAdmissionKind as Admission;
        // The shell feeds the TWO raw facts; the machine composes the
        // disjunction (`can_manage_mob || spawn_profile_scope_present`). Only
        // false/false denies — this is the empty-specs spawn_many deny case.
        let cases = [
            (true, true, Admission::Allowed),
            (true, false, Admission::Allowed),
            (false, true, Admission::Allowed),
            (false, false, Admission::Denied),
        ];
        for (can_manage_mob, spawn_profile_scope_present, expected) in cases {
            let mut authority = MobMachineAuthority::new();
            let transition = MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::ResolveSpawnToolAdmission {
                    can_manage_mob,
                    spawn_profile_scope_present,
                },
            )
            .expect("spawn-tool admission should resolve a verdict");
            let admission = transition.effects().iter().find_map(|effect| match effect {
                MobMachineEffect::SpawnToolAdmissionResolved { admission } => Some(*admission),
                _ => None,
            });
            assert_eq!(
                admission,
                Some(expected),
                "for can_manage_mob={can_manage_mob} spawn_profile_scope_present={spawn_profile_scope_present}"
            );
        }
    }

    #[test]
    fn create_mob_admission_is_decided_by_machine() {
        use MobCreateMobAdmissionKind as Admission;
        // can_create_mobs -> expected verdict.
        let cases = [(true, Admission::Allowed), (false, Admission::Denied)];
        for (can_create_mobs, expected) in cases {
            let mut authority = MobMachineAuthority::new();
            let transition = MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::ResolveCreateMobAdmission { can_create_mobs },
            )
            .expect("create-mob admission should resolve a verdict");
            let admission = transition.effects().iter().find_map(|effect| match effect {
                MobMachineEffect::CreateMobAdmissionResolved { admission } => Some(*admission),
                _ => None,
            });
            assert_eq!(
                admission,
                Some(expected),
                "for can_create_mobs={can_create_mobs}"
            );
        }
    }

    #[test]
    fn profile_mutation_admission_is_decided_by_machine() {
        use MobProfileMutationAdmissionKind as Admission;
        // can_mutate_profiles -> expected verdict.
        let cases = [(true, Admission::Allowed), (false, Admission::Denied)];
        for (can_mutate_profiles, expected) in cases {
            let mut authority = MobMachineAuthority::new();
            let transition = MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::ResolveProfileMutationAdmission {
                    can_mutate_profiles,
                },
            )
            .expect("profile-mutation admission should resolve a verdict");
            let admission = transition.effects().iter().find_map(|effect| match effect {
                MobMachineEffect::ProfileMutationAdmissionResolved { admission } => {
                    Some(*admission)
                }
                _ => None,
            });
            assert_eq!(
                admission,
                Some(expected),
                "for can_mutate_profiles={can_mutate_profiles}"
            );
        }
    }

    /// Ratchets the recoverable/fatal partition of bridge rejection causes,
    /// now sourced from MobMachine instead of the deleted
    /// `BridgeRejectionCause::class()` shell reducer. Every one of the eleven
    /// wire causes must resolve to exactly one recovery verdict, and the
    /// partition must match the historical class() mapping exactly.
    #[test]
    fn bridge_rejection_recovery_is_decided_by_machine() {
        use MobBridgeRejectionCause as Cause;
        use MobBridgeRejectionRecovery as Recovery;
        let recoverable = [
            Cause::NotBound,
            Cause::StaleSupervisor,
            Cause::SenderMismatch,
        ];
        let fatal = [
            Cause::AlreadyBound,
            Cause::InvalidBootstrapToken,
            Cause::UnsupportedProtocolVersion,
            Cause::InvalidSupervisorSpec,
            Cause::InvalidPeerSpec,
            Cause::AddressMismatch,
            Cause::Unsupported,
            Cause::Internal,
        ];
        // Defensive completeness: the recoverable + fatal sets must cover all
        // eleven causes with no overlap, so a forgotten future variant fails to
        // enumerate here.
        assert_eq!(
            recoverable.len() + fatal.len(),
            11,
            "every MobBridgeRejectionCause variant must be partitioned"
        );
        for (causes, expected) in [
            (recoverable.as_slice(), Recovery::RebindRecover),
            (fatal.as_slice(), Recovery::FatalBubbleUp),
        ] {
            for cause in causes {
                let mut authority = MobMachineAuthority::new();
                let transition = MobMachineMutator::apply(
                    &mut authority,
                    MobMachineInput::ClassifyBridgeRejectionRecovery {
                        rejection_cause: *cause,
                    },
                )
                .expect("bridge rejection cause should resolve a recovery verdict");
                let verdict = transition.effects().iter().find_map(|effect| match effect {
                    MobMachineEffect::BridgeRejectionRecoveryClassified {
                        rejection_cause,
                        recovery,
                    } => Some((*rejection_cause, *recovery)),
                    _ => None,
                });
                assert_eq!(verdict, Some((*cause, expected)), "for {cause:?}");
            }
        }
    }

    /// Ratchets the pending-supervisor-acceptance partition, sourced from
    /// MobMachine instead of the former handwritten
    /// `pending_supervisor_acceptance_confirmed` shell reducer over the raw
    /// wire cause. Every one of the eleven wire causes must resolve to exactly
    /// one acceptance verdict, and the partition must match the historical
    /// shell mapping exactly: NotBound / SenderMismatch ->
    /// NotConfirmedReattempt; StaleSupervisor -> StalePendingAuthority; every
    /// other cause -> Fatal.
    #[test]
    fn pending_supervisor_acceptance_is_decided_by_machine() {
        use MobBridgeRejectionCause as Cause;
        use MobPendingSupervisorAcceptanceKind as Verdict;
        let not_confirmed = [Cause::NotBound, Cause::SenderMismatch];
        let stale = [Cause::StaleSupervisor];
        let fatal = [
            Cause::AlreadyBound,
            Cause::InvalidBootstrapToken,
            Cause::UnsupportedProtocolVersion,
            Cause::InvalidSupervisorSpec,
            Cause::InvalidPeerSpec,
            Cause::AddressMismatch,
            Cause::Unsupported,
            Cause::Internal,
        ];
        // Defensive completeness: the three partitions must cover all eleven
        // causes with no overlap, so a forgotten future variant fails to
        // enumerate here.
        assert_eq!(
            not_confirmed.len() + stale.len() + fatal.len(),
            11,
            "every MobBridgeRejectionCause variant must be partitioned"
        );
        for (causes, expected) in [
            (not_confirmed.as_slice(), Verdict::NotConfirmedReattempt),
            (stale.as_slice(), Verdict::StalePendingAuthority),
            (fatal.as_slice(), Verdict::Fatal),
        ] {
            for cause in causes {
                let mut authority = MobMachineAuthority::new();
                let transition = MobMachineMutator::apply(
                    &mut authority,
                    MobMachineInput::ClassifyPendingSupervisorAcceptance {
                        rejection_cause: *cause,
                    },
                )
                .expect("pending supervisor acceptance cause should resolve a verdict");
                let verdict = transition.effects().iter().find_map(|effect| match effect {
                    MobMachineEffect::PendingSupervisorAcceptanceClassified {
                        rejection_cause,
                        verdict,
                    } => Some((*rejection_cause, *verdict)),
                    _ => None,
                });
                assert_eq!(verdict, Some((*cause, expected)), "for {cause:?}");
            }
        }
    }

    fn root_frame_seed_input(
        run_id: &RunId,
        frame_id: &FrameId,
        node_id: &FlowNodeId,
    ) -> MobMachineInput {
        MobMachineInput::CreateFrameSeed {
            run_id: run_id.clone(),
            frame_id: frame_id.clone(),
            frame_scope: FrameScope::Root,
            loop_instance_id: None,
            iteration: 0,
            tracked_nodes: [node_id.clone()].into_iter().collect(),
            ordered_nodes: vec![node_id.clone()],
            node_kind: [(node_id.clone(), FlowNodeKind::Loop)]
                .into_iter()
                .collect(),
            node_dependencies: [(node_id.clone(), Vec::new())].into_iter().collect(),
            node_dependency_modes: [(node_id.clone(), DependencyMode::All)]
                .into_iter()
                .collect(),
            node_branches: [(node_id.clone(), None)].into_iter().collect(),
            node_step_ids: Default::default(),
            node_loop_ids: [(node_id.clone(), LoopId::from("repeat"))]
                .into_iter()
                .collect(),
            node_status: [(node_id.clone(), NodeRunStatus::Ready)]
                .into_iter()
                .collect(),
            node_failure_policy: [(node_id.clone(), FlowNodeFailurePolicy::Escalate)]
                .into_iter()
                .collect(),
            ready_queue: vec![node_id.clone()],
            output_recorded: [(node_id.clone(), false)].into_iter().collect(),
            node_condition_results: [(node_id.clone(), None)].into_iter().collect(),
            last_admitted_node: None,
        }
    }

    fn seed_root_frame(
        authority: &mut MobMachineAuthority,
        run_id: &RunId,
        frame_id: &FrameId,
        node_id: &FlowNodeId,
    ) {
        seed_run(authority, run_id);
        MobMachineMutator::apply(authority, root_frame_seed_input(run_id, frame_id, node_id))
            .expect("CreateFrameSeed should be accepted before child loop seed");
    }

    /// Ratchets the machine-owned frame-seed idempotency disposition, replacing
    /// the former `error.to_string().contains("frame_seed_is_new")` shell string
    /// folklore. A fresh `CreateFrameSeed` emits `Seeded`; re-applying the same
    /// seed for an already-tracked frame is a no-op that emits `AlreadySeeded`
    /// (NOT a guard rejection) — detected purely from the typed effect.
    #[test]
    fn create_frame_seed_idempotency_is_decided_by_machine() {
        let run_id = RunId::from("run-frame-seed");
        let frame_id = FrameId::from("frame-root");
        let node_id = FlowNodeId::from("node-a");

        let mut authority = MobMachineAuthority::new();
        seed_run(&mut authority, &run_id);
        let seed = root_frame_seed_input(&run_id, &frame_id, &node_id);

        // First application: fresh seed.
        let first = MobMachineMutator::apply(&mut authority, seed.clone())
            .expect("fresh CreateFrameSeed should be accepted");
        let first_disposition = first.effects().iter().find_map(|effect| match effect {
            MobMachineEffect::FrameSeedConfirmed { disposition, .. } => Some(*disposition),
            _ => None,
        });
        assert_eq!(
            first_disposition,
            Some(MobFrameSeedDisposition::Seeded),
            "fresh seed must emit the Seeded disposition"
        );

        // Second application of the identical seed: idempotent no-op, NOT a
        // rejection. The disposition is read from the typed effect, never from
        // an error string.
        let second = MobMachineMutator::apply(&mut authority, seed)
            .expect("re-seeding an already-tracked frame must be accepted as a no-op");
        let second_disposition = second.effects().iter().find_map(|effect| match effect {
            MobMachineEffect::FrameSeedConfirmed { disposition, .. } => Some(*disposition),
            _ => None,
        });
        assert_eq!(
            second_disposition,
            Some(MobFrameSeedDisposition::AlreadySeeded),
            "re-seed must emit the AlreadySeeded disposition without rejecting"
        );
    }

    fn external_peer_edge_for_test(local: &str, name: &str) -> ExternalPeerEdge {
        ExternalPeerEdge::new(
            AgentIdentity::from(local),
            ExternalPeerEndpoint {
                name: PeerName::from(name),
                peer_id: PeerId::from(format!("{name}-peer")),
                address: PeerAddress::from(format!("https://{name}.example.test")),
                signing_key: PeerSigningKey::from([7; 32]),
            },
        )
    }

    #[test]
    fn external_peer_key_must_match_edge_payload() {
        let edge = external_peer_edge_for_test("local-a", "peer-a");
        let mismatched_local =
            ExternalPeerKey::new(AgentIdentity::from("local-b"), edge.endpoint.name.clone());
        let mut authority = MobMachineAuthority::new();

        let rejected = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::WireExternalPeer {
                key: mismatched_local,
                edge: edge.clone(),
            },
        );
        assert!(
            rejected.is_err(),
            "generated MobMachine authority must reject key.local mismatches"
        );
        assert!(authority.state().external_peer_edges.is_empty());
        assert!(authority.state().external_peer_edges_by_key.is_empty());

        let mismatched_name =
            ExternalPeerKey::new(edge.local.clone(), PeerName::from("different-peer"));
        let mut authority = MobMachineAuthority::new();
        let rejected = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::WireExternalPeer {
                key: mismatched_name,
                edge,
            },
        );
        assert!(
            rejected.is_err(),
            "generated MobMachine authority must reject key.name mismatches"
        );
        assert!(authority.state().external_peer_edges.is_empty());
        assert!(authority.state().external_peer_edges_by_key.is_empty());
    }

    #[test]
    fn recover_rejects_incoherent_external_peer_edges() {
        let edge = external_peer_edge_for_test("local-a", "peer-a");
        let matching_key = ExternalPeerKey::new(edge.local.clone(), edge.endpoint.name.clone());
        let mismatched_key =
            ExternalPeerKey::new(AgentIdentity::from("local-b"), edge.endpoint.name.clone());

        let mut mismatched_key_state = MobMachineState::default();
        mismatched_key_state
            .external_peer_edges
            .insert(edge.clone());
        mismatched_key_state
            .external_peer_edges_by_key
            .insert(mismatched_key, edge.clone());
        assert!(
            MobMachineAuthority::recover_from_state(mismatched_key_state).is_err(),
            "generated recovery invariant must reject key/payload mismatch"
        );

        let mut missing_set_state = MobMachineState::default();
        missing_set_state
            .external_peer_edges_by_key
            .insert(matching_key.clone(), edge.clone());
        assert!(
            MobMachineAuthority::recover_from_state(missing_set_state).is_err(),
            "generated recovery invariant must reject keyed edges missing from edge set"
        );

        let mut missing_key_state = MobMachineState::default();
        missing_key_state.external_peer_edges.insert(edge);
        assert!(
            MobMachineAuthority::recover_from_state(missing_key_state).is_err(),
            "generated recovery invariant must reject edge set entries missing keyed ownership"
        );
    }

    fn seed_body_frame(
        authority: &mut MobMachineAuthority,
        run_id: &RunId,
        frame_id: &FrameId,
        loop_instance_id: &LoopInstanceId,
        iteration: u32,
    ) {
        MobMachineMutator::apply(
            authority,
            MobMachineInput::CreateFrameSeed {
                run_id: run_id.clone(),
                frame_id: frame_id.clone(),
                frame_scope: FrameScope::Body,
                loop_instance_id: Some(loop_instance_id.clone()),
                iteration,
                tracked_nodes: Default::default(),
                ordered_nodes: Vec::new(),
                node_kind: Default::default(),
                node_dependencies: Default::default(),
                node_dependency_modes: Default::default(),
                node_branches: Default::default(),
                node_step_ids: Default::default(),
                node_loop_ids: Default::default(),
                node_status: Default::default(),
                node_failure_policy: Default::default(),
                ready_queue: Vec::new(),
                output_recorded: Default::default(),
                node_condition_results: Default::default(),
                last_admitted_node: None,
            },
        )
        .expect("CreateFrameSeed should activate a loop body frame");
    }

    #[test]
    fn create_run_seed_populates_canonical_run_maps() {
        let mut authority = MobMachineAuthority::new();
        let run_id = RunId::from("run-1");
        let step_id = StepId::from("step-a");
        let transition = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::CreateRunSeed {
                run_id: run_id.clone(),
                step_ids: [step_id.clone()].into_iter().collect(),
                ordered_steps: vec![step_id.clone()],
                step_status: [(step_id.clone(), None)].into_iter().collect(),
                output_recorded: [(step_id.clone(), false)].into_iter().collect(),
                step_condition_results: [(step_id.clone(), None)].into_iter().collect(),
                step_has_conditions: [(step_id.clone(), false)].into_iter().collect(),
                step_dependencies: [(step_id.clone(), Vec::new())].into_iter().collect(),
                step_dependency_modes: [(step_id.clone(), DependencyMode::All)]
                    .into_iter()
                    .collect(),
                step_branches: [(step_id.clone(), None)].into_iter().collect(),
                step_collection_policies: [(step_id.clone(), CollectionPolicyKind::All)]
                    .into_iter()
                    .collect(),
                step_quorum_thresholds: [(step_id.clone(), 0)].into_iter().collect(),
                step_target_counts: [(step_id.clone(), 0)].into_iter().collect(),
                step_target_success_counts: [(step_id.clone(), 0)].into_iter().collect(),
                step_target_terminal_failure_counts: [(step_id.clone(), 0)].into_iter().collect(),
                escalation_threshold: 0,
                max_step_retries: 0,
                max_active_nodes: 2,
                max_active_frames: 3,
                max_frame_depth: 4,
            },
        )
        .expect("CreateRunSeed should be accepted");

        assert_eq!(transition.to_phase, MobPhase::Running);
        assert_eq!(
            authority.state().run_status.get(&run_id),
            Some(&FlowRunStatus::Pending)
        );
        assert_eq!(
            authority.state().run_ordered_steps.get(&run_id),
            Some(&vec![step_id.clone()])
        );
        assert_eq!(
            authority
                .state()
                .run_step_dependency_modes
                .get(&run_id)
                .and_then(|map| map.get(&step_id)),
            Some(&DependencyMode::All)
        );
        assert_eq!(
            authority.state().run_max_active_nodes.get(&run_id),
            Some(&2)
        );
        assert_eq!(
            authority.state().run_ready_frames.get(&run_id),
            Some(&Vec::new())
        );
    }

    #[test]
    fn spawn_policy_resolution_records_machine_owned_revision_and_value() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("policy-worker");

        assert!(!authority.state().spawn_policy_enabled);
        assert_eq!(authority.state().spawn_policy_revision, 0);

        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::SetSpawnPolicy { enabled: true },
        )
        .expect("SetSpawnPolicy should enable generated policy authority");
        assert!(authority.state().spawn_policy_enabled);
        assert_eq!(authority.state().spawn_policy_revision, 1);

        let transition = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ResolveSpawnPolicy {
                agent_identity: identity.clone(),
                revision: 1,
                profile_name: Some("worker".to_string()),
                runtime_mode: Some(SpawnPolicyRuntimeMode::TurnDriven),
            },
        )
        .expect("matching policy revision should record typed resolution");
        assert!(transition.effects().iter().any(|effect| {
            matches!(
                effect,
                MobMachineEffect::SpawnPolicyResolutionRecorded {
                    agent_identity,
                    revision: 1,
                    profile_name: Some(profile),
                    runtime_mode: Some(SpawnPolicyRuntimeMode::TurnDriven),
                } if *agent_identity == identity && profile == "worker"
            )
        }));
        assert_eq!(
            authority
                .state()
                .spawn_policy_resolution_revision
                .get(&identity),
            Some(&1)
        );
        assert_eq!(
            authority
                .state()
                .spawn_policy_resolution_profiles
                .get(&identity),
            Some(&"worker".to_string())
        );
        assert_eq!(
            authority
                .state()
                .spawn_policy_resolution_runtime_modes
                .get(&identity),
            Some(&Some(SpawnPolicyRuntimeMode::TurnDriven))
        );

        let stale = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ResolveSpawnPolicy {
                agent_identity: AgentIdentity::from("stale-worker"),
                revision: 0,
                profile_name: Some("worker".to_string()),
                runtime_mode: None,
            },
        );
        assert!(
            stale.is_err(),
            "spawn-policy resolution must fail closed for stale generated revisions"
        );

        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::SetSpawnPolicy { enabled: false },
        )
        .expect("SetSpawnPolicy should clear generated policy authority");
        assert!(!authority.state().spawn_policy_enabled);
        assert_eq!(authority.state().spawn_policy_revision, 2);
        assert!(
            authority
                .state()
                .spawn_policy_resolution_profiles
                .is_empty()
        );

        let disabled = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ResolveSpawnPolicy {
                agent_identity: AgentIdentity::from("disabled-worker"),
                revision: 2,
                profile_name: Some("worker".to_string()),
                runtime_mode: None,
            },
        );
        assert!(
            disabled.is_err(),
            "spawn-policy resolution must fail closed when generated policy authority is disabled"
        );
    }

    #[test]
    fn spawn_profile_material_emits_typed_authorization() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("profile-worker");

        let transition = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::AuthorizeSpawnProfile {
                agent_identity: identity.clone(),
                profile_name: "worker".to_string(),
                model: "claude-sonnet-4-5".to_string(),
                profile_material_digest: "profile-digest".to_string(),
                tool_config_digest: "tool-config-digest".to_string(),
                skills_digest: "skills-digest".to_string(),
                provider_params_digest: Some("provider-digest".to_string()),
                output_schema_digest: None,
                external_addressable: true,
                resolved_spec_digest: None,
            },
        )
        .expect("running MobMachine should authorize effective spawn profile material");

        assert!(transition.effects().iter().any(|effect| {
            matches!(
                effect,
                MobMachineEffect::SpawnProfileAuthorized {
                    agent_identity,
                    profile_name,
                    model,
                    profile_material_digest,
                    tool_config_digest,
                    skills_digest,
                    provider_params_digest: Some(digest),
                    output_schema_digest: None,
                    external_addressable: true,
                    resolved_spec_digest: None,
                } if *agent_identity == identity
                    && profile_name == "worker"
                    && model == "claude-sonnet-4-5"
                    && profile_material_digest == "profile-digest"
                    && tool_config_digest == "tool-config-digest"
                    && skills_digest == "skills-digest"
                    && digest == "provider-digest"
            )
        }));
    }

    fn test_member_peer_endpoint(name: &str, signing_key: [u8; 32]) -> MemberPeerEndpoint {
        MemberPeerEndpoint::new(
            PeerName(name.to_string()),
            PeerId(meerkat_core::comms::PeerId::from_ed25519_pubkey(&signing_key).to_string()),
            PeerAddress(format!("inproc://{name}")),
            PeerSigningKey(signing_key),
        )
    }

    /// Drift guard: a member endpoint's transport is derived from its
    /// address on every construction path (the constructor, the trusted
    /// descriptor and the stored shape), never set by hand. An address that
    /// does not parse counts as a network transport.
    #[test]
    fn member_endpoint_transport_is_derived_from_its_address() {
        for (address, expected) in [
            ("inproc://alice", PeerTransportKind::Inproc),
            ("tcp://127.0.0.1:4200", PeerTransportKind::Tcp),
            ("uds:///tmp/peer.sock", PeerTransportKind::Uds),
            ("no-scheme", PeerTransportKind::Tcp),
        ] {
            let endpoint = MemberPeerEndpoint::new(
                PeerName("peer".to_string()),
                PeerId("peer-id".to_string()),
                PeerAddress(address.to_string()),
                PeerSigningKey([1; 32]),
            );
            assert_eq!(endpoint.transport, expected, "{address}");
            let stored = serde_json::to_value(&endpoint).expect("serialize endpoint");
            assert!(
                stored.get("transport").is_none(),
                "the stored endpoint shape is unchanged: {stored}"
            );
            let restored: MemberPeerEndpoint =
                serde_json::from_value(stored).expect("deserialize endpoint");
            assert_eq!(restored, endpoint, "{address}");
        }
        for address in [
            "inproc://alice",
            "tcp://127.0.0.1:4200",
            "uds:///tmp/peer.sock",
        ] {
            let descriptor = meerkat_core::comms::TrustedPeerDescriptor::test_only_unsigned(
                "alice",
                "11111111-2222-5333-8444-555555555555",
                address,
            )
            .expect("descriptor")
            .with_pubkey([7; 32]);
            let endpoint = MemberPeerEndpoint::from(&descriptor);
            assert_eq!(
                endpoint.transport,
                PeerTransportKind::from_address_str(endpoint.address.0.as_str()),
                "{address}"
            );
        }
    }

    fn register_test_member_peer(
        authority: &mut MobMachineAuthority,
        identity: &AgentIdentity,
        name: &str,
        signing_key: [u8; 32],
    ) {
        let agent_runtime_id = authority
            .state()
            .identity_to_runtime
            .get(identity)
            .expect("test member current runtime")
            .clone();
        let generation = *authority
            .state()
            .identity_runtime_generations
            .get(identity)
            .expect("test member generation");
        let fence_token = *authority
            .state()
            .identity_runtime_fence_tokens
            .get(identity)
            .expect("test member fence");
        MobMachineMutator::apply(
            authority,
            MobMachineInput::RegisterMemberPeer {
                agent_identity: identity.clone(),
                agent_runtime_id,
                generation,
                fence_token,
                peer_endpoint: test_member_peer_endpoint(name, signing_key),
            },
        )
        .expect("register test member peer endpoint");
    }

    #[test]
    fn prepared_member_trust_handoff_rejects_obligation_after_live_epoch_advance() {
        let mut authority = MobMachineAuthority::new();
        let a = AgentIdentity::from("member-a");
        let b = AgentIdentity::from("member-b");
        let c = AgentIdentity::from("member-c");

        seed_live_member(&mut authority, &a, &AgentRuntimeId::from("member-a:1"));
        seed_live_member(&mut authority, &b, &AgentRuntimeId::from("member-b:1"));
        seed_live_member(&mut authority, &c, &AgentRuntimeId::from("member-c:1"));
        register_test_member_peer(&mut authority, &a, "member-a", [1; 32]);
        register_test_member_peer(&mut authority, &b, "member-b", [2; 32]);
        register_test_member_peer(&mut authority, &c, "member-c", [3; 32]);

        let prepared_batch_authority =
            crate::generated::protocol_mob_member_trust_wiring::MobTopologyPreparedBatchAuthority::from_live_authority(
                &authority,
            );
        let mut prepared_authority =
            MobMachineAuthority::recover_from_state(authority.state().clone())
                .expect("recover prepared batch authority");
        let first_edge = WiringEdge::new(a.clone(), b.clone());
        let first_transition = MobMachineMutator::apply(
            &mut prepared_authority,
            MobMachineInput::WireMembersWithTrust {
                edge: first_edge.clone(),
                a_identity: first_edge.a.clone(),
                b_identity: first_edge.b.clone(),
            },
        )
        .expect("prepared authority should wire first member pair");
        let stale_edge = WiringEdge::new(b.clone(), c.clone());
        let stale_transition = MobMachineMutator::apply(
            &mut prepared_authority,
            MobMachineInput::WireMembersWithTrust {
                edge: stale_edge.clone(),
                a_identity: stale_edge.a.clone(),
                b_identity: stale_edge.b.clone(),
            },
        )
        .expect("prepared authority should wire second member pair");

        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::WireMembersWithTrust {
                edge: first_edge.clone(),
                a_identity: first_edge.a.clone(),
                b_identity: first_edge.b.clone(),
            },
        )
        .expect("live authority should advance after first member pair");
        let error = prepared_batch_authority
            .freshness_for_prepared_transitions(&authority, [&first_transition, &stale_transition])
            .expect_err("stale prepared batch must not bind freshness after live epoch advances");
        assert!(
            error.contains("stale generated MobMachine prepared trust batch"),
            "unexpected stale prepared batch error: {error}"
        );
    }

    #[test]
    fn prepared_member_trust_handoff_rejects_live_epoch_advance_after_binding() {
        let mut authority = MobMachineAuthority::new();
        let a = AgentIdentity::from("member-a");
        let b = AgentIdentity::from("member-b");

        seed_live_member(&mut authority, &a, &AgentRuntimeId::from("member-a:1"));
        seed_live_member(&mut authority, &b, &AgentRuntimeId::from("member-b:1"));
        register_test_member_peer(&mut authority, &a, "member-a", [1; 32]);
        register_test_member_peer(&mut authority, &b, "member-b", [2; 32]);

        let prepared_batch_authority =
            crate::generated::protocol_mob_member_trust_wiring::MobTopologyPreparedBatchAuthority::from_live_authority(
                &authority,
            );
        let first_edge = WiringEdge::new(a.clone(), b.clone());
        let mut prepared_authority =
            MobMachineAuthority::recover_from_state(authority.state().clone())
                .expect("recover prepared batch authority");
        let first_transition = MobMachineMutator::apply(
            &mut prepared_authority,
            MobMachineInput::WireMembersWithTrust {
                edge: first_edge.clone(),
                a_identity: first_edge.a.clone(),
                b_identity: first_edge.b.clone(),
            },
        )
        .expect("prepared authority should wire first member pair");
        let freshness_authority = prepared_batch_authority
            .freshness_for_prepared_transitions(&authority, [&first_transition])
            .expect("prepared batch authority should bind exact generated obligation");
        let mut obligations =
            crate::generated::protocol_mob_member_trust_wiring::extract_obligations_with_freshness(
                &first_transition,
                freshness_authority,
            );
        let obligation = obligations
            .pop()
            .expect("prepared transition should carry member trust obligation");
        let expected_peer_id = obligation.b_peer_id().0.clone();

        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::WireMembersWithTrust {
                edge: first_edge.clone(),
                a_identity: first_edge.a.clone(),
                b_identity: first_edge.b.clone(),
            },
        )
        .expect("live authority should advance after prepared freshness binding");
        let error = crate::generated::protocol_mob_member_trust_wiring::wiring_authority_for_identity_with_live_authority(
            &obligation,
            "member-b",
            &expected_peer_id,
            &authority,
        )
        .expect_err("stale prepared freshness must not mint after live epoch advances");
        assert!(
            error.contains("stale generated MobMachine prepared trust batch"),
            "unexpected stale prepared member trust error: {error}"
        );
    }

    #[test]
    fn member_trust_handoff_rejects_recovered_peer_rotation_after_epoch_advance() {
        let mut authority = MobMachineAuthority::new();
        let a = AgentIdentity::from("member-a");
        let b = AgentIdentity::from("member-b");
        let b_runtime_id = AgentRuntimeId::from("member-b:1");

        seed_live_member(&mut authority, &a, &AgentRuntimeId::from("member-a:1"));
        let b_session_id = seed_live_member(&mut authority, &b, &b_runtime_id);
        register_test_member_peer(&mut authority, &a, "member-a", [1; 32]);
        register_test_member_peer(&mut authority, &b, "member-b", [2; 32]);

        let edge = WiringEdge::new(a.clone(), b.clone());
        let transition = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::WireMembersWithTrust {
                edge: edge.clone(),
                a_identity: edge.a.clone(),
                b_identity: edge.b.clone(),
            },
        )
        .expect("live authority should wire member pair");
        let bound_epoch = authority.state().topology_epoch;
        let freshness_authority =
            crate::generated::protocol_mob_member_trust_wiring::MobTopologyFreshnessAuthority::from_live_member_trust_authority(
                &authority,
            );
        let mut obligations =
            crate::generated::protocol_mob_member_trust_wiring::extract_obligations_with_freshness(
                &transition,
                freshness_authority,
            );
        let obligation = obligations
            .pop()
            .expect("live transition should carry member trust obligation");
        let expected_peer_id = obligation.b_peer_id().0.clone();
        let bound_endpoint = authority
            .state()
            .member_peer_endpoints
            .get(&b)
            .cloned()
            .expect("member-b endpoint should be registered");
        let rebound_endpoint = test_member_peer_endpoint("member-b-rebound", [9; 32]);
        let b_runtime_id = authority
            .state()
            .identity_to_runtime
            .get(&b)
            .cloned()
            .expect("member-b current runtime");
        let b_generation = *authority
            .state()
            .identity_runtime_generations
            .get(&b)
            .expect("member-b current generation");
        let b_fence_token = *authority
            .state()
            .identity_runtime_fence_tokens
            .get(&b)
            .expect("member-b current fence");

        let unjournaled_rewrite = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RegisterMemberPeer {
                agent_identity: b.clone(),
                agent_runtime_id: b_runtime_id.clone(),
                generation: b_generation,
                fence_token: b_fence_token,
                peer_endpoint: rebound_endpoint.clone(),
            },
        );
        assert!(
            unjournaled_rewrite.is_err(),
            "RegisterMemberPeer must not rewrite an existing generation endpoint"
        );
        assert_eq!(
            authority.state().topology_epoch,
            bound_epoch,
            "rejected unjournaled peer rewrite must not advance topology"
        );
        assert_eq!(
            authority.state().member_peer_endpoints.get(&b),
            Some(&bound_endpoint),
            "rejected unjournaled peer rewrite must not replace the exact endpoint"
        );

        authority
            .apply_signal(MobMachineSignal::RecoverMemberPeerEndpoint {
                agent_identity: b.clone(),
                agent_runtime_id: b_runtime_id,
                bridge_session_id: b_session_id,
                peer_endpoint: rebound_endpoint,
            })
            .expect("durable endpoint recovery should rotate through generated authority");
        assert_eq!(
            authority.state().topology_epoch,
            bound_epoch + 1,
            "generated endpoint recovery must invalidate prior trust authority"
        );

        let error = crate::generated::protocol_mob_member_trust_wiring::wiring_authority_for_identity_with_live_authority(
            &obligation,
            "member-b",
            &expected_peer_id,
            &authority,
        )
        .expect_err("pre-rotation member trust obligation must be stale after recovery");
        assert!(
            error.contains("stale"),
            "unexpected stale member peer fact error: {error}"
        );
    }

    #[test]
    fn member_trust_handoff_rejects_foreign_live_authority_owner() {
        let mut authority = MobMachineAuthority::new();
        let a = AgentIdentity::from("member-a");
        let b = AgentIdentity::from("member-b");

        seed_live_member(&mut authority, &a, &AgentRuntimeId::from("member-a:1"));
        seed_live_member(&mut authority, &b, &AgentRuntimeId::from("member-b:1"));
        register_test_member_peer(&mut authority, &a, "member-a", [1; 32]);
        register_test_member_peer(&mut authority, &b, "member-b", [2; 32]);

        let edge = WiringEdge::new(a.clone(), b.clone());
        let transition = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::WireMembersWithTrust {
                edge: edge.clone(),
                a_identity: edge.a.clone(),
                b_identity: edge.b.clone(),
            },
        )
        .expect("live authority should wire member pair");
        let freshness_authority =
            crate::generated::protocol_mob_member_trust_wiring::MobTopologyFreshnessAuthority::from_live_member_trust_authority(
                &authority,
            );
        let mut obligations =
            crate::generated::protocol_mob_member_trust_wiring::extract_obligations_with_freshness(
                &transition,
                freshness_authority,
            );
        let obligation = obligations
            .pop()
            .expect("live transition should carry member trust obligation");
        let expected_peer_id = obligation.b_peer_id().0.clone();
        let foreign_authority = MobMachineAuthority::recover_from_state(authority.state().clone())
            .expect("recover same-state foreign authority");
        assert!(
            !std::sync::Arc::ptr_eq(
                &authority.generated_authority_owner_token(),
                &foreign_authority.generated_authority_owner_token()
            ),
            "test setup requires distinct generated owner tokens"
        );

        let error = crate::generated::protocol_mob_member_trust_wiring::wiring_authority_for_identity_with_live_authority(
            &obligation,
            "member-b",
            &expected_peer_id,
            &foreign_authority,
        )
        .expect_err("foreign live authority owner must not mint member trust authority");
        assert!(
            error.contains("different live authority owner"),
            "unexpected foreign owner member trust error: {error}"
        );
    }

    #[test]
    fn prepared_member_trust_handoff_rejects_prepared_authority_as_live() {
        let mut authority = MobMachineAuthority::new();
        let a = AgentIdentity::from("member-a");
        let b = AgentIdentity::from("member-b");

        seed_live_member(&mut authority, &a, &AgentRuntimeId::from("member-a:1"));
        seed_live_member(&mut authority, &b, &AgentRuntimeId::from("member-b:1"));
        register_test_member_peer(&mut authority, &a, "member-a", [1; 32]);
        register_test_member_peer(&mut authority, &b, "member-b", [2; 32]);

        let prepared_batch_authority =
            crate::generated::protocol_mob_member_trust_wiring::MobTopologyPreparedBatchAuthority::from_live_authority(
                &authority,
            );
        let edge = WiringEdge::new(a.clone(), b.clone());
        let mut prepared_authority =
            MobMachineAuthority::recover_from_state(authority.state().clone())
                .expect("recover prepared authority");
        let transition = MobMachineMutator::apply(
            &mut prepared_authority,
            MobMachineInput::WireMembersWithTrust {
                edge: edge.clone(),
                a_identity: edge.a.clone(),
                b_identity: edge.b.clone(),
            },
        )
        .expect("prepared authority should wire member pair");

        let error = prepared_batch_authority
            .freshness_for_prepared_transitions(&prepared_authority, [&transition])
            .expect_err("uncommitted prepared authority must not stand in for live authority");
        assert!(
            error.contains("different live authority owner"),
            "unexpected prepared-as-live member trust error: {error}"
        );
    }

    #[test]
    fn commit_prepared_authority_preserves_live_owner_token() {
        let mut authority = MobMachineAuthority::new();
        let owner = authority.generated_authority_owner_token();
        let mut prepared = authority.prepare_authority();
        MobMachineMutator::apply(
            &mut prepared,
            MobMachineInput::BeginPlacedCompletionLifecycleQuiesce {
                intent: PlacedCompletionLifecycleIntentKind::Stop,
            },
        )
        .expect("prepared authority should enter Stop quiesce");
        MobMachineMutator::apply(&mut prepared, MobMachineInput::Stop)
            .expect("prepared authority should accept Stop");

        authority
            .commit_prepared_authority(prepared)
            .expect("prepared authority should commit against unchanged live base");

        assert_eq!(authority.state().lifecycle_phase, MobPhase::Stopped);
        assert!(
            std::sync::Arc::ptr_eq(&owner, &authority.generated_authority_owner_token()),
            "committing a prepared generated authority must preserve the live owner token"
        );
    }

    #[test]
    fn commit_prepared_authority_rejects_stale_live_base() {
        let mut authority = MobMachineAuthority::new();
        let mut prepared = authority.prepare_authority();
        MobMachineMutator::apply(
            &mut prepared,
            MobMachineInput::BeginPlacedCompletionLifecycleQuiesce {
                intent: PlacedCompletionLifecycleIntentKind::Stop,
            },
        )
        .expect("prepared authority should enter Stop quiesce");
        MobMachineMutator::apply(&mut prepared, MobMachineInput::Stop)
            .expect("prepared authority should accept Stop");
        begin_completion_lifecycle_quiesce(
            &mut authority,
            PlacedCompletionLifecycleIntentKind::Complete,
        );
        MobMachineMutator::apply(&mut authority, MobMachineInput::Complete)
            .expect("live authority should move away from prepared base");

        let error = authority
            .commit_prepared_authority(prepared)
            .expect_err("prepared authority must not commit after live base changes");
        assert!(
            matches!(error, MobMachinePreparedCommitError::BaseChanged { .. }),
            "unexpected stale prepared commit error: {error}"
        );
    }

    #[test]
    fn prepared_authority_batch_applies_sequential_guards_and_commits_atomically() {
        let mut authority = MobMachineAuthority::new();
        let a = AgentIdentity::from("batch-member-a");
        let b = AgentIdentity::from("batch-member-b");
        let c = AgentIdentity::from("batch-member-c");
        seed_live_member(
            &mut authority,
            &a,
            &AgentRuntimeId::from("batch-member-a:1"),
        );
        seed_live_member(
            &mut authority,
            &b,
            &AgentRuntimeId::from("batch-member-b:1"),
        );
        seed_live_member(
            &mut authority,
            &c,
            &AgentRuntimeId::from("batch-member-c:1"),
        );
        register_test_member_peer(&mut authority, &a, "batch-member-a", [11; 32]);
        register_test_member_peer(&mut authority, &b, "batch-member-b", [12; 32]);
        register_test_member_peer(&mut authority, &c, "batch-member-c", [13; 32]);

        let first = WiringEdge::new(a.clone(), b.clone());
        let second = WiringEdge::new(b.clone(), c.clone());
        let mut prepared = authority.prepare_authority();
        let transitions = prepared
            .apply_batch([
                MobMachineInput::WireMembersWithTrust {
                    edge: first.clone(),
                    a_identity: first.a.clone(),
                    b_identity: first.b.clone(),
                },
                MobMachineInput::WireMembersWithTrust {
                    edge: second.clone(),
                    a_identity: second.a.clone(),
                    b_identity: second.b.clone(),
                },
            ])
            .expect("prepared batch should apply both guarded inputs");

        assert_eq!(transitions.len(), 2);
        assert!(prepared.state().wiring_edges.contains(&first));
        assert!(prepared.state().wiring_edges.contains(&second));
        assert!(authority.state().wiring_edges.is_empty());

        authority
            .commit_prepared_authority(prepared)
            .expect("prepared batch should commit against unchanged live base");
        assert!(authority.state().wiring_edges.contains(&first));
        assert!(authority.state().wiring_edges.contains(&second));
    }

    #[test]
    fn prepared_authority_batch_rolls_back_every_input_on_guard_rejection() {
        let mut authority = MobMachineAuthority::new();
        let a = AgentIdentity::from("rollback-member-a");
        let b = AgentIdentity::from("rollback-member-b");
        let c = AgentIdentity::from("rollback-member-c");
        seed_live_member(
            &mut authority,
            &a,
            &AgentRuntimeId::from("rollback-member-a:1"),
        );
        seed_live_member(
            &mut authority,
            &b,
            &AgentRuntimeId::from("rollback-member-b:1"),
        );
        seed_live_member(
            &mut authority,
            &c,
            &AgentRuntimeId::from("rollback-member-c:1"),
        );
        register_test_member_peer(&mut authority, &a, "rollback-member-a", [21; 32]);
        register_test_member_peer(&mut authority, &b, "rollback-member-b", [22; 32]);
        register_test_member_peer(&mut authority, &c, "rollback-member-c", [23; 32]);

        let valid = WiringEdge::new(a.clone(), b.clone());
        let rejected = WiringEdge::new(b.clone(), c.clone());
        let mut prepared = authority.prepare_authority();
        let before = prepared.state().clone();
        prepared
            .apply_batch([
                MobMachineInput::WireMembersWithTrust {
                    edge: valid.clone(),
                    a_identity: valid.a.clone(),
                    b_identity: valid.b.clone(),
                },
                MobMachineInput::WireMembersWithTrust {
                    edge: rejected,
                    a_identity: a,
                    b_identity: c,
                },
            ])
            .expect_err("a rejected later input must abort the whole prepared batch");

        assert_eq!(prepared.state(), &before);
        assert!(authority.state().wiring_edges.is_empty());
    }

    #[test]
    fn prepared_member_trust_handoff_rejects_live_phase_change_after_binding() {
        let mut authority = MobMachineAuthority::new();
        let a = AgentIdentity::from("member-a");
        let b = AgentIdentity::from("member-b");

        seed_live_member(&mut authority, &a, &AgentRuntimeId::from("member-a:1"));
        seed_live_member(&mut authority, &b, &AgentRuntimeId::from("member-b:1"));
        register_test_member_peer(&mut authority, &a, "member-a", [1; 32]);
        register_test_member_peer(&mut authority, &b, "member-b", [2; 32]);

        let prepared_batch_authority =
            crate::generated::protocol_mob_member_trust_wiring::MobTopologyPreparedBatchAuthority::from_live_authority(
                &authority,
            );
        let edge = WiringEdge::new(a.clone(), b.clone());
        let mut prepared_authority =
            MobMachineAuthority::recover_from_state(authority.state().clone())
                .expect("recover prepared batch authority");
        let transition = MobMachineMutator::apply(
            &mut prepared_authority,
            MobMachineInput::WireMembersWithTrust {
                edge: edge.clone(),
                a_identity: edge.a.clone(),
                b_identity: edge.b.clone(),
            },
        )
        .expect("prepared authority should wire member pair");
        let freshness_authority = prepared_batch_authority
            .freshness_for_prepared_transitions(&authority, [&transition])
            .expect("prepared batch authority should bind exact generated obligation");
        let mut obligations =
            crate::generated::protocol_mob_member_trust_wiring::extract_obligations_with_freshness(
                &transition,
                freshness_authority,
            );
        let obligation = obligations
            .pop()
            .expect("prepared transition should carry member trust obligation");
        let expected_peer_id = obligation.b_peer_id().0.clone();

        begin_completion_lifecycle_quiesce(
            &mut authority,
            PlacedCompletionLifecycleIntentKind::Stop,
        );
        MobMachineMutator::apply(&mut authority, MobMachineInput::Stop)
            .expect("live authority should stop without bumping topology");
        let error = crate::generated::protocol_mob_member_trust_wiring::wiring_authority_for_identity_with_live_authority(
            &obligation,
            "member-b",
            &expected_peer_id,
            &authority,
        )
        .expect_err("prepared member trust must not mint after live phase changes");
        assert!(
            error.contains("stale generated MobMachine prepared trust batch"),
            "unexpected stale prepared phase error: {error}"
        );
    }

    #[test]
    fn prepared_member_trust_handoff_rejects_unbound_exact_obligation() {
        let mut authority = MobMachineAuthority::new();
        let a = AgentIdentity::from("member-a");
        let b = AgentIdentity::from("member-b");
        let c = AgentIdentity::from("member-c");

        seed_live_member(&mut authority, &a, &AgentRuntimeId::from("member-a:1"));
        seed_live_member(&mut authority, &b, &AgentRuntimeId::from("member-b:1"));
        seed_live_member(&mut authority, &c, &AgentRuntimeId::from("member-c:1"));
        register_test_member_peer(&mut authority, &a, "member-a", [1; 32]);
        register_test_member_peer(&mut authority, &b, "member-b", [2; 32]);
        register_test_member_peer(&mut authority, &c, "member-c", [3; 32]);

        let prepared_batch_authority =
            crate::generated::protocol_mob_member_trust_wiring::MobTopologyPreparedBatchAuthority::from_live_authority(
                &authority,
            );
        let first_edge = WiringEdge::new(a.clone(), b.clone());
        let mut prepared_authority =
            MobMachineAuthority::recover_from_state(authority.state().clone())
                .expect("recover prepared batch authority");
        let first_transition = MobMachineMutator::apply(
            &mut prepared_authority,
            MobMachineInput::WireMembersWithTrust {
                edge: first_edge.clone(),
                a_identity: first_edge.a.clone(),
                b_identity: first_edge.b.clone(),
            },
        )
        .expect("prepared authority should wire first member pair");
        let freshness_authority = prepared_batch_authority
            .freshness_for_prepared_transitions(&authority, [&first_transition])
            .expect("prepared batch authority should bind exact generated obligation");

        let foreign_edge = WiringEdge::new(b.clone(), c.clone());
        let mut foreign_authority =
            MobMachineAuthority::recover_from_state(authority.state().clone())
                .expect("recover same-base foreign authority");
        let foreign_transition = MobMachineMutator::apply(
            &mut foreign_authority,
            MobMachineInput::WireMembersWithTrust {
                edge: foreign_edge.clone(),
                a_identity: foreign_edge.a.clone(),
                b_identity: foreign_edge.b.clone(),
            },
        )
        .expect("same-base foreign authority should wire different member pair");
        let raw_obligation =
            crate::generated::protocol_mob_member_trust_wiring::extract_obligations(
                &foreign_transition,
            )
            .pop()
            .expect("foreign transition should carry raw member trust obligation");
        let foreign_expected_peer_id = raw_obligation.b_peer_id().0.clone();
        let mut obligations =
            crate::generated::protocol_mob_member_trust_wiring::extract_obligations_with_freshness(
                &foreign_transition,
                freshness_authority,
            );
        let obligation = obligations
            .pop()
            .expect("foreign transition should carry member trust obligation");

        let error = crate::generated::protocol_mob_member_trust_wiring::wiring_authority_for_identity_with_live_authority(
            &obligation,
            "member-c",
            &foreign_expected_peer_id,
            &authority,
        )
        .expect_err("unbound exact obligation must not mint comms trust authority");
        assert!(
            error.contains("does not contain exact obligation"),
            "unexpected unbound prepared member trust error: {error}"
        );
    }

    #[test]
    fn submit_work_rejects_retiring_runtime() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("worker");
        let runtime_id = AgentRuntimeId::from("worker:1");
        let session_id = seed_live_member(&mut authority, &identity, &runtime_id);

        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::SubmitWork {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id.clone(),
                fence_token: FenceToken(7),
                work_id: WorkId::from("before-retire"),
                origin: WorkOrigin::External,
                content_attribution: WorkContentAttribution::Conversational,
                expected_session_id: None,
            },
        )
        .expect("live externally addressable member should accept work");

        authority
            .apply_signal(MobMachineSignal::RetireMember {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id.clone(),
                fence_token: FenceToken(7),
                session_id: Some(session_id),
            })
            .expect("RetireMember should mark the live member as retiring");

        let rejected = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::SubmitWork {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id.clone(),
                fence_token: FenceToken(7),
                work_id: WorkId::from("during-retire"),
                origin: WorkOrigin::External,
                content_attribution: WorkContentAttribution::Conversational,
                expected_session_id: None,
            },
        );
        assert!(
            rejected.is_err(),
            "Retiring work admission must be owned by generated SubmitWork guards"
        );

        let rejection = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ResolveSubmitWorkRejection {
                agent_identity: identity,
                agent_runtime_id: runtime_id,
                fence_token: FenceToken(7),
                origin: WorkOrigin::External,
                expected_session_id: None,
            },
        )
        .expect("retiring SubmitWork rejection should have typed machine feedback");
        assert!(
            rejection.effects.iter().any(|effect| matches!(
                effect,
                MobMachineEffect::SubmitWorkRejected {
                    reason: SubmitWorkRejectReasonKind::MemberNotFound,
                    ..
                }
            )),
            "SubmitWork rejection public class must be owned by generated feedback"
        );
    }

    /// Defect regression (downstream report, defect C): force-cancel is the
    /// operator remedy for a wedged member run and must stay admissible from
    /// Running for every KNOWN member identity. A member whose runtime retired
    /// out from under its identity binding (`ObserveRuntimeRetired`) used to
    /// be guard-rejected, which the shell surfaced as
    /// `invalid state transition: Running -> Running`.
    #[test]
    fn force_cancel_converges_for_wedged_member_without_live_runtime() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("worker");
        let runtime_id = AgentRuntimeId::from("worker:1");
        seed_live_member(&mut authority, &identity, &runtime_id);

        // Live member: the active arm admits and emits the interrupt marker.
        let active = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ForceCancel {
                agent_identity: identity.clone(),
            },
        )
        .expect("force-cancel of a live member must be admitted");
        assert!(
            active
                .effects
                .iter()
                .any(|effect| matches!(effect, MobMachineEffect::FlowTerminalized)),
            "the active cancel arm must emit FlowTerminalized"
        );

        // The runtime retires out from under the identity binding — the
        // wedged-run shape (identity retained, liveness gone).
        authority
            .apply_signal(MobMachineSignal::ObserveRuntimeRetired {
                agent_runtime_id: runtime_id.clone(),
                fence_token: FenceToken(7),
            })
            .expect("runtime retirement observation");
        assert!(!authority.state().live_runtime_ids.contains(&runtime_id));
        assert!(
            authority
                .state()
                .identity_to_runtime
                .contains_key(&identity)
        );

        let converged = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ForceCancel {
                agent_identity: identity.clone(),
            },
        )
        .expect("force-cancel of a member without a live runtime must converge as a no-op");
        assert!(
            converged.effects.is_empty(),
            "no interrupt authority may be minted without a live runtime"
        );

        // Idempotency: a second force-cancel is another no-op success.
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ForceCancel {
                agent_identity: identity,
            },
        )
        .expect("repeated force-cancel must stay a no-op success");

        // Unknown identities stay rejected: the wedge arms admit only KNOWN
        // members, never a missing identity binding.
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::ForceCancel {
                    agent_identity: AgentIdentity::from("no-such-member"),
                },
            )
            .is_err(),
            "force-cancel of an unknown identity must remain guard-rejected"
        );
    }

    /// A retiring member is already draining under cancel authority; a
    /// repeated force-cancel while cancelling must be a no-op success, not an
    /// error.
    #[test]
    fn force_cancel_converges_for_retiring_member() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("worker");
        let runtime_id = AgentRuntimeId::from("worker:1");
        let session_id = seed_live_member(&mut authority, &identity, &runtime_id);

        authority
            .apply_signal(MobMachineSignal::RetireMember {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id.clone(),
                fence_token: FenceToken(7),
                session_id: Some(session_id),
            })
            .expect("RetireMember should mark the live member as retiring");
        assert_eq!(
            authority.state().member_state_markers.get(&runtime_id),
            Some(&MobMemberState::Retiring)
        );

        let converged = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ForceCancel {
                agent_identity: identity,
            },
        )
        .expect("force-cancel of a retiring member must converge as a no-op");
        assert!(
            converged.effects.is_empty(),
            "the retiring arm must not mint interrupt authority"
        );
    }

    #[test]
    fn retire_member_rejects_absent_session_for_session_bound_member() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("worker");
        let runtime_id = AgentRuntimeId::from("worker:1");
        let session_id = seed_live_member(&mut authority, &identity, &runtime_id);

        let rejected = authority.apply_signal(MobMachineSignal::RetireMember {
            agent_identity: identity.clone(),
            agent_runtime_id: runtime_id.clone(),
            fence_token: FenceToken(7),
            session_id: None,
        });
        assert!(
            rejected.is_err(),
            "session-bound RetireMember must not accept caller-supplied None"
        );
        assert!(
            !authority
                .state()
                .member_state_markers
                .contains_key(&runtime_id),
            "rejected retire must not mutate lifecycle state"
        );

        authority
            .apply_signal(MobMachineSignal::RetireMember {
                agent_identity: identity,
                agent_runtime_id: runtime_id.clone(),
                fence_token: FenceToken(7),
                session_id: Some(session_id),
            })
            .expect("matching session binding should retire");
        assert!(
            authority
                .state()
                .member_state_markers
                .contains_key(&runtime_id)
        );
    }

    #[test]
    fn retire_input_rejects_mismatched_identity_runtime_or_generation() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("worker");
        let runtime_id = AgentRuntimeId::from("worker:1");
        let session_id = seed_live_member(&mut authority, &identity, &runtime_id);
        let other_identity = AgentIdentity::from("other");
        let other_runtime_id = AgentRuntimeId::from("other:1");
        seed_live_member(&mut authority, &other_identity, &other_runtime_id);

        let mismatched_runtime = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::Retire {
                mob_id: MobId::from("test-mob"),
                agent_runtime_id: other_runtime_id.clone(),
                agent_identity: identity.clone(),
                generation: Generation(0),
                releasing: None,
                session_id: Some(session_id.clone()),
            },
        );
        assert!(
            mismatched_runtime.is_err(),
            "Retire must bind caller identity to the current runtime id"
        );
        assert!(
            !authority
                .state()
                .member_state_markers
                .contains_key(&other_runtime_id),
            "rejected mismatched runtime retire must not mutate lifecycle state"
        );

        let stale_generation = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::Retire {
                mob_id: MobId::from("test-mob"),
                agent_runtime_id: runtime_id.clone(),
                agent_identity: identity.clone(),
                generation: Generation(99),
                releasing: None,
                session_id: Some(session_id.clone()),
            },
        );
        assert!(
            stale_generation.is_err(),
            "Retire must bind caller generation to generated identity state"
        );
        assert!(
            !authority
                .state()
                .member_state_markers
                .contains_key(&runtime_id),
            "rejected stale generation retire must not mutate lifecycle state"
        );

        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::Retire {
                mob_id: MobId::from("test-mob"),
                agent_runtime_id: runtime_id.clone(),
                agent_identity: identity,
                generation: Generation(0),
                releasing: None,
                session_id: Some(session_id),
            },
        )
        .expect("matching identity/runtime/generation retire should be accepted");
        assert!(
            authority
                .state()
                .member_state_markers
                .contains_key(&runtime_id)
        );
    }

    #[test]
    fn submit_work_rejects_stale_fence_token_with_typed_feedback() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("worker");
        let runtime_id = AgentRuntimeId::from("worker:1");
        seed_live_member(&mut authority, &identity, &runtime_id);

        let rejected = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::SubmitWork {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id.clone(),
                fence_token: FenceToken(99),
                work_id: WorkId::from("stale"),
                origin: WorkOrigin::Internal,
                content_attribution: WorkContentAttribution::Conversational,
                expected_session_id: None,
            },
        );
        assert!(
            rejected.is_err(),
            "stale fence token must be rejected by generated SubmitWork guards"
        );

        let rejection = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ResolveSubmitWorkRejection {
                agent_identity: identity,
                agent_runtime_id: runtime_id,
                fence_token: FenceToken(99),
                origin: WorkOrigin::Internal,
                expected_session_id: None,
            },
        )
        .expect("stale SubmitWork rejection should have typed machine feedback");
        assert!(
            rejection.effects.iter().any(|effect| matches!(
                effect,
                MobMachineEffect::SubmitWorkRejected {
                    reason: SubmitWorkRejectReasonKind::StaleFenceToken,
                    expected_fence_token: Some(FenceToken(7)),
                    actual_fence_token: Some(FenceToken(99)),
                    ..
                }
            )),
            "stale SubmitWork public class and fence payload must be generated feedback"
        );
    }

    #[test]
    fn scope_bound_submit_work_refuses_a_moved_session_binding_with_typed_feedback() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("worker");
        let runtime_id = AgentRuntimeId::from("worker:1");
        let current_session = seed_live_member(&mut authority, &identity, &runtime_id);
        let captured_session = SessionId::from("captured-before-the-move");
        assert_ne!(captured_session, current_session);

        let rejected = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::SubmitWork {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id.clone(),
                fence_token: FenceToken(7),
                expected_session_id: Some(captured_session.clone()),
                work_id: WorkId::from("scoped-stale"),
                origin: WorkOrigin::Internal,
                content_attribution: WorkContentAttribution::Conversational,
            },
        );
        assert!(
            rejected.is_err(),
            "a current runtime id and fence must not admit work scoped to another session"
        );

        let rejection = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ResolveSubmitWorkRejection {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id.clone(),
                fence_token: FenceToken(7),
                expected_session_id: Some(captured_session),
                origin: WorkOrigin::Internal,
            },
        )
        .expect("a moved session binding must resolve to typed machine feedback");
        assert!(
            rejection.effects.iter().any(|effect| matches!(
                effect,
                MobMachineEffect::SubmitWorkRejected {
                    reason: SubmitWorkRejectReasonKind::StaleSessionBinding,
                    ..
                }
            )),
            "the stale-session public class must be generated feedback"
        );

        let admitted = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::SubmitWork {
                agent_identity: identity,
                agent_runtime_id: runtime_id,
                fence_token: FenceToken(7),
                expected_session_id: Some(current_session.clone()),
                work_id: WorkId::from("scoped-current"),
                origin: WorkOrigin::Internal,
                content_attribution: WorkContentAttribution::Conversational,
            },
        )
        .expect("work scoped to the current session binding must be admitted");
        assert!(
            admitted.effects.iter().any(|effect| matches!(
                effect,
                MobMachineEffect::RequestRuntimeIngress { session_id, .. }
                    if *session_id == current_session
            )),
            "admitted scope-bound work must target exactly the expected session"
        );
    }

    #[test]
    fn create_frame_seed_populates_canonical_frame_maps() {
        let mut authority = MobMachineAuthority::new();
        let run_id = RunId::from("run-1");
        let frame_id = FrameId::from("frame-root");
        let node_id = FlowNodeId::from("node-a");
        seed_run(&mut authority, &run_id);

        let transition = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::CreateFrameSeed {
                run_id: run_id.clone(),
                frame_id: frame_id.clone(),
                frame_scope: FrameScope::Root,
                loop_instance_id: None,
                iteration: 0,
                tracked_nodes: [node_id.clone()].into_iter().collect(),
                ordered_nodes: vec![node_id.clone()],
                node_kind: [(node_id.clone(), FlowNodeKind::Step)]
                    .into_iter()
                    .collect(),
                node_dependencies: [(node_id.clone(), Vec::new())].into_iter().collect(),
                node_dependency_modes: [(node_id.clone(), DependencyMode::All)]
                    .into_iter()
                    .collect(),
                node_branches: [(node_id.clone(), None)].into_iter().collect(),
                node_step_ids: [(node_id.clone(), StepId::from("step-a"))]
                    .into_iter()
                    .collect(),
                node_loop_ids: Default::default(),
                node_status: [(node_id.clone(), NodeRunStatus::Ready)]
                    .into_iter()
                    .collect(),
                node_failure_policy: [(node_id.clone(), FlowNodeFailurePolicy::Escalate)]
                    .into_iter()
                    .collect(),
                ready_queue: vec![node_id.clone()],
                output_recorded: [(node_id.clone(), false)].into_iter().collect(),
                node_condition_results: [(node_id.clone(), None)].into_iter().collect(),
                last_admitted_node: None,
            },
        )
        .expect("CreateFrameSeed should be accepted");

        assert_eq!(transition.to_phase, MobPhase::Running);
        assert_eq!(
            authority.state().frame_scope.get(&frame_id),
            Some(&FrameScope::Root)
        );
        assert_eq!(authority.state().frame_run.get(&frame_id), Some(&run_id));
        assert_eq!(
            authority.state().frame_ordered_nodes.get(&frame_id),
            Some(&vec![node_id.clone()])
        );
        assert_eq!(
            authority
                .state()
                .frame_node_kind
                .get(&frame_id)
                .and_then(|map| map.get(&node_id)),
            Some(&FlowNodeKind::Step)
        );
    }

    #[test]
    fn create_loop_seed_populates_canonical_loop_maps() {
        let mut authority = MobMachineAuthority::new();
        let loop_instance_id = LoopInstanceId::from("loop-1");
        let frame_id = FrameId::from("frame-root");
        let node_id = FlowNodeId::from("loop-node");
        let loop_id = LoopId::from("repeat");
        seed_root_frame(&mut authority, &RunId::from("run-1"), &frame_id, &node_id);

        let transition = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::CreateLoopSeed {
                loop_instance_id: loop_instance_id.clone(),
                parent_frame_id: frame_id.clone(),
                parent_node_id: node_id.clone(),
                loop_id: loop_id.clone(),
                depth: 2,
                max_iterations: 5,
            },
        )
        .expect("CreateLoopSeed should be accepted");

        assert_eq!(transition.to_phase, MobPhase::Running);
        assert_eq!(
            authority.state().loop_parent_frame.get(&loop_instance_id),
            Some(&frame_id)
        );
        assert_eq!(
            authority.state().loop_parent_node.get(&loop_instance_id),
            Some(&node_id)
        );
        assert_eq!(
            authority.state().loop_definition.get(&loop_instance_id),
            Some(&loop_id)
        );
        assert_eq!(
            authority.state().loop_stage.get(&loop_instance_id),
            Some(&LoopIterationStage::AwaitingBodyFrame)
        );
        assert_eq!(
            authority
                .state()
                .loop_current_iteration
                .get(&loop_instance_id),
            Some(&0)
        );
        assert_eq!(
            authority
                .state()
                .loop_last_completed_iteration
                .get(&loop_instance_id),
            Some(&0)
        );
    }

    #[test]
    fn loop_until_feedback_is_recorded_by_mob_machine() {
        let mut authority = MobMachineAuthority::new();
        let run_id = RunId::from("run-1");
        let loop_instance_id = LoopInstanceId::from("loop-1");
        let parent_frame_id = FrameId::from("frame-root");
        let parent_node_id = FlowNodeId::from("loop-node");
        seed_root_frame(&mut authority, &run_id, &parent_frame_id, &parent_node_id);

        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::CreateLoopSeed {
                loop_instance_id: loop_instance_id.clone(),
                parent_frame_id,
                parent_node_id,
                loop_id: LoopId::from("repeat"),
                depth: 1,
                max_iterations: 2,
            },
        )
        .expect("CreateLoopSeed should be accepted");
        seed_body_frame(
            &mut authority,
            &run_id,
            &FrameId::from("frame-body-0"),
            &loop_instance_id,
            0,
        );

        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RecordLoopBodyFrameCompleted {
                loop_instance_id: loop_instance_id.clone(),
                iteration: 0,
            },
        )
        .expect("body completion should be accepted");
        assert_eq!(
            authority.state().loop_stage.get(&loop_instance_id),
            Some(&LoopIterationStage::AwaitingUntilEvaluation)
        );
        assert_eq!(
            authority
                .state()
                .loop_current_iteration
                .get(&loop_instance_id),
            Some(&1)
        );

        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RecordLoopUntilConditionFailed {
                loop_instance_id: loop_instance_id.clone(),
                iteration: 0,
            },
        )
        .expect("until=false should request another body frame");
        assert_eq!(
            authority.state().loop_stage.get(&loop_instance_id),
            Some(&LoopIterationStage::AwaitingBodyFrame)
        );

        seed_body_frame(
            &mut authority,
            &run_id,
            &FrameId::from("frame-body-1"),
            &loop_instance_id,
            1,
        );
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RecordLoopBodyFrameCompleted {
                loop_instance_id: loop_instance_id.clone(),
                iteration: 1,
            },
        )
        .expect("second body completion should be accepted");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RecordLoopUntilConditionMet {
                loop_instance_id: loop_instance_id.clone(),
                iteration: 1,
            },
        )
        .expect("until=true should complete the loop");
        assert_eq!(
            authority.state().loop_phase.get(&loop_instance_id),
            Some(&LoopStatus::Completed)
        );
    }

    #[test]
    fn observe_runtime_retired_keeps_retiring_marker_until_archive_completion() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("worker");
        let runtime_id = AgentRuntimeId::from("worker:1");
        let fence_token = FenceToken(7);
        let session_id = seed_live_member(&mut authority, &identity, &runtime_id);
        authority
            .apply_signal(MobMachineSignal::RetireMember {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id.clone(),
                fence_token,
                session_id: Some(session_id.clone()),
            })
            .expect("RetireMember should mark the live member as retiring");
        authority
            .apply_signal(MobMachineSignal::StartRun)
            .expect("StartRun should increment active run count");
        assert_eq!(authority.state().active_run_count, 1);

        let transition = authority
            .apply_signal(MobMachineSignal::ObserveRuntimeRetired {
                agent_runtime_id: runtime_id.clone(),
                fence_token,
            })
            .expect("runtime retire observation should be accepted");

        assert_eq!(transition.to_phase, MobPhase::Running);
        assert_eq!(authority.state().lifecycle_phase, MobPhase::Running);
        assert!(!authority.state().live_runtime_ids.contains(&runtime_id));
        assert!(
            !authority
                .state()
                .externally_addressable_runtime_ids
                .contains(&runtime_id)
        );
        assert!(
            !authority
                .state()
                .runtime_fence_tokens
                .contains_key(&runtime_id)
        );
        assert!(
            authority
                .state()
                .member_state_markers
                .contains_key(&runtime_id)
        );
        assert_eq!(
            authority.state().member_lifecycle_for_identity(&identity),
            MobMemberLifecycleMaterial {
                status: MobMemberLifecycleStatus::Retiring,
                terminal_class: MobMemberTerminalClass::Running,
                error: None,
            }
        );
        assert_eq!(
            authority.state().active_run_count,
            1,
            "a member runtime retired leaves the mob's run active"
        );

        authority
            .apply_signal(MobMachineSignal::ObserveMemberRetirementArchived {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id.clone(),
                fence_token,
                generation: Generation(0),
                session_id: Some(session_id),
                disposal: MemberSessionDisposal::Archived,
                preserve_machine_topology: false,
            })
            .expect("archive completion should clear the retiring marker");
        assert!(
            !authority
                .state()
                .member_state_markers
                .contains_key(&runtime_id)
        );
        assert_eq!(
            authority.state().member_lifecycle_for_identity(&identity),
            MobMemberLifecycleMaterial {
                status: MobMemberLifecycleStatus::Completed,
                terminal_class: MobMemberTerminalClass::TerminalCompleted,
                error: None,
            }
        );
        assert!(
            !authority
                .state()
                .identity_to_runtime
                .contains_key(&identity),
            "exact retirement final must remove the current runtime binding"
        );
        assert_eq!(
            authority
                .state()
                .identity_runtime_generations
                .get(&identity),
            Some(&Generation(0)),
            "retirement final must retain generation high-water history"
        );
        assert_eq!(
            authority
                .state()
                .identity_runtime_fence_tokens
                .get(&identity),
            Some(&fence_token),
            "retirement final must retain fence history"
        );
    }

    #[test]
    fn peer_only_retirement_final_settles_membership_before_respawn() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("peer-only-respawn");
        let runtime_v0 = AgentRuntimeId::from("peer-only-respawn:0");
        let runtime_v1 = AgentRuntimeId::from("peer-only-respawn:1");
        let profile_digest = "peer-only-profile-digest".to_string();

        let authorize = |authority: &mut MobMachineAuthority, digest: String| {
            MobMachineMutator::apply(
                authority,
                MobMachineInput::AuthorizeSpawnProfile {
                    agent_identity: identity.clone(),
                    profile_name: "peer-only".to_string(),
                    model: "test-model".to_string(),
                    profile_material_digest: digest,
                    tool_config_digest: "test-tool-config-digest".to_string(),
                    skills_digest: "test-skills-digest".to_string(),
                    provider_params_digest: None,
                    output_schema_digest: None,
                    external_addressable: true,
                    resolved_spec_digest: None,
                },
            )
            .expect("authorize peer-only spawn profile");
        };
        let begin = |authority: &mut MobMachineAuthority,
                     runtime_id: AgentRuntimeId,
                     fence_token: FenceToken,
                     generation: Generation,
                     digest: String| {
            MobMachineMutator::apply(
                authority,
                MobMachineInput::BeginSpawnExec {
                    agent_identity: identity.clone(),
                    agent_runtime_id: runtime_id,
                    fence_token,
                    generation,
                    profile_material_digest: digest,
                    external_addressable: true,
                    runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                    bridge_session_id: None,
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
                },
            )
            .expect("begin peer-only spawn execution");
        };

        authorize(&mut authority, profile_digest.clone());
        begin(
            &mut authority,
            runtime_v0.clone(),
            FenceToken(7),
            Generation(0),
            profile_digest.clone(),
        );
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::CommitSpawnMembership {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_v0.clone(),
                fence_token: FenceToken(7),
                generation: Generation(0),
                profile_material_digest: profile_digest,
                external_addressable: true,
                runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                bridge_session_id: None,
                replacing: None,
                member_peer_endpoint: None,
                spec_digest_echo: None,
                ack_engine_version: None,
                placed_spawn_id: None,
                provision_operation_id: None,
                definition_wiring_exempt: false,
            },
        )
        .expect("commit peer-only membership without an activation rung");
        assert_eq!(
            authority.state().spawn_exec_phase.get(&identity),
            Some(&SpawnExecPhase::MembershipCommitted)
        );

        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::Retire {
                mob_id: MobId::from("peer-only-respawn-mob"),
                agent_runtime_id: runtime_v0.clone(),
                agent_identity: identity.clone(),
                generation: Generation(0),
                releasing: None,
                session_id: None,
            },
        )
        .expect("admit peer-only retirement");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RecordRemoteMemberRuntimeRetired {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_v0.clone(),
                fence_token: FenceToken(7),
                generation: Generation(0),
            },
        )
        .expect("record peer-only runtime retirement");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RecordRemoteMemberSupervisorRevoked {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_v0.clone(),
                fence_token: FenceToken(7),
                generation: Generation(0),
            },
        )
        .expect("record peer-only supervisor revocation");
        authority
            .apply_signal(
                MobMachineSignal::ObserveRemoteMemberRetirementArchivedAndSupervisorRevoked {
                    agent_identity: identity.clone(),
                    agent_runtime_id: runtime_v0,
                    fence_token: FenceToken(7),
                    generation: Generation(0),
                    preserve_machine_topology: false,
                },
            )
            .expect("publish peer-only retirement terminal");

        assert!(
            !authority
                .state()
                .identity_to_runtime
                .contains_key(&identity)
                && !authority.state().spawn_exec_phase.contains_key(&identity),
            "peer-only retirement terminal must settle current membership and spawn execution"
        );
        assert_eq!(
            authority
                .state()
                .identity_runtime_generations
                .get(&identity),
            Some(&Generation(0)),
            "retirement must retain the generation high-water"
        );

        let replacement_digest = "peer-only-replacement-digest".to_string();
        authorize(&mut authority, replacement_digest.clone());
        begin(
            &mut authority,
            runtime_v1,
            FenceToken(8),
            Generation(1),
            replacement_digest,
        );
        assert_eq!(
            authority.state().spawn_exec_phase.get(&identity),
            Some(&SpawnExecPhase::Opened),
            "the exact next peer-only generation must open after retirement settles"
        );
    }

    #[test]
    fn non_live_retirement_finals_reject_stale_fence_in_every_phase_and_family() {
        for (destroy, stopped) in [(false, false), (false, true), (true, false), (true, true)] {
            let label = format!(
                "{}-{}",
                if destroy { "destroy" } else { "ordinary" },
                if stopped { "stopped" } else { "running" }
            );
            let mut authority = MobMachineAuthority::new();
            let identity = AgentIdentity::from(format!("stale-fence-{label}"));
            let runtime_id = AgentRuntimeId::from(format!("stale-fence-{label}:0"));
            let session_id = seed_live_member(&mut authority, &identity, &runtime_id);

            if destroy {
                if stopped {
                    begin_completion_lifecycle_quiesce(
                        &mut authority,
                        PlacedCompletionLifecycleIntentKind::Stop,
                    );
                    MobMachineMutator::apply(&mut authority, MobMachineInput::Stop)
                        .expect("move destroy-family retirement to stopped");
                }
                begin_completion_lifecycle_quiesce(
                    &mut authority,
                    PlacedCompletionLifecycleIntentKind::Destroy,
                );
                authority
                    .apply_signal(MobMachineSignal::AdmitDestroyCleanup)
                    .expect("admit destroy cleanup");
                authority
                    .apply_signal(MobMachineSignal::AdmitDestroyMemberRetire {
                        mob_id: MobId::from("test-mob"),
                        agent_identity: identity.clone(),
                        agent_runtime_id: runtime_id.clone(),
                        fence_token: FenceToken(7),
                        generation: Generation(0),
                        session_id: Some(session_id.clone()),
                    })
                    .expect("admit destroy member retirement");
                MobMachineMutator::apply(
                    &mut authority,
                    MobMachineInput::SessionIngressDetachedForMobDestroy {
                        mob_id: MobId::from("test-mob"),
                        agent_runtime_id: runtime_id.clone(),
                    },
                )
                .expect("close destroy session-ingress detach");
            } else {
                authority
                    .apply_signal(MobMachineSignal::RetireMember {
                        agent_identity: identity.clone(),
                        agent_runtime_id: runtime_id.clone(),
                        fence_token: FenceToken(7),
                        session_id: Some(session_id.clone()),
                    })
                    .expect("admit ordinary member retirement");
            }
            authority
                .apply_signal(MobMachineSignal::ObserveRuntimeRetired {
                    agent_runtime_id: runtime_id.clone(),
                    fence_token: FenceToken(7),
                })
                .expect("observe runtime retirement");
            if stopped && !destroy {
                begin_completion_lifecycle_quiesce(
                    &mut authority,
                    PlacedCompletionLifecycleIntentKind::Stop,
                );
                MobMachineMutator::apply(&mut authority, MobMachineInput::Stop)
                    .expect("move non-live retirement to stopped");
            }

            let final_signal = |fence_token| {
                if destroy {
                    MobMachineSignal::ObserveDestroyMemberRetirementArchived {
                        agent_identity: identity.clone(),
                        agent_runtime_id: runtime_id.clone(),
                        fence_token,
                        generation: Generation(0),
                        session_id: Some(session_id.clone()),
                        disposal: MemberSessionDisposal::Archived,
                    }
                } else {
                    MobMachineSignal::ObserveMemberRetirementArchived {
                        agent_identity: identity.clone(),
                        agent_runtime_id: runtime_id.clone(),
                        fence_token,
                        generation: Generation(0),
                        session_id: Some(session_id.clone()),
                        disposal: MemberSessionDisposal::Archived,
                        preserve_machine_topology: false,
                    }
                }
            };

            assert!(
                authority
                    .apply_signal(final_signal(FenceToken(99)))
                    .is_err(),
                "{label}: a non-live exact final must reject a stale fence"
            );
            assert_eq!(
                authority.state().identity_to_runtime.get(&identity),
                Some(&runtime_id),
                "{label}: rejected final must retain the current binding"
            );
            assert_eq!(
                authority.state().member_state_markers.get(&runtime_id),
                Some(&MobMemberState::Retiring),
                "{label}: rejected final must retain retirement progress"
            );

            authority
                .apply_signal(final_signal(FenceToken(7)))
                .unwrap_or_else(|error| panic!("{label}: exact fence must finalize: {error}"));
            assert!(
                !authority
                    .state()
                    .identity_to_runtime
                    .contains_key(&identity),
                "{label}: exact final removes only the current binding"
            );
            assert_eq!(
                authority
                    .state()
                    .identity_runtime_fence_tokens
                    .get(&identity),
                Some(&FenceToken(7)),
                "{label}: exact final retains fence high-water history"
            );
        }
    }

    #[test]
    fn recovered_reset_requires_old_history_ascent_and_new_fence() {
        let identity = AgentIdentity::from("reset-history");
        let runtime_v0 = AgentRuntimeId::from("reset-history:0");
        let runtime_v1 = AgentRuntimeId::from("reset-history:1");
        let mut seeded = MobMachineAuthority::new();
        seed_live_member(&mut seeded, &identity, &runtime_v0);
        MobMachineMutator::apply(
            &mut seeded,
            MobMachineInput::KickoffMarkPending {
                member_id: identity.clone(),
                objective_id: "00000000-0000-0000-0000-000000000001".into(),
            },
        )
        .expect("seed reset kickoff pending");
        MobMachineMutator::apply(
            &mut seeded,
            MobMachineInput::KickoffMarkStarting {
                member_id: identity.clone(),
            },
        )
        .expect("seed reset kickoff starting");
        MobMachineMutator::apply(
            &mut seeded,
            MobMachineInput::KickoffResolveFailed {
                member_id: identity.clone(),
                error: "old kickoff failure".to_string(),
            },
        )
        .expect("seed reset kickoff failure and error");
        let base = as_replayed_dormant(seeded.state().clone(), &identity, &runtime_v0);

        let reset_signal = |previous_generation, generation, fence_token| {
            MobMachineSignal::RecoverRosterMemberReset {
                agent_identity: identity.clone(),
                previous_agent_runtime_id: runtime_v0.clone(),
                previous_generation,
                agent_runtime_id: runtime_v1.clone(),
                fence_token,
                generation,
            }
        };
        for (label, previous_generation, generation, fence_token) in [
            (
                "wrong retained generation",
                Generation(1),
                Generation(2),
                FenceToken(8),
            ),
            (
                "repeated generation",
                Generation(0),
                Generation(0),
                FenceToken(8),
            ),
            ("reused fence", Generation(0), Generation(1), FenceToken(7)),
        ] {
            let mut authority =
                MobMachineAuthority::recover_from_state(base.clone()).expect("recover reset base");
            assert!(
                authority
                    .apply_signal(reset_signal(previous_generation, generation, fence_token))
                    .is_err(),
                "{label} must fail closed"
            );
            assert_eq!(
                authority.state().identity_to_runtime.get(&identity),
                Some(&runtime_v0),
                "{label} must leave the old incarnation current"
            );
        }

        // A mint above the high-water after a reused generation leaves a gap,
        // and the replay accepts any ascending generation.
        let mut skipped =
            MobMachineAuthority::recover_from_state(base.clone()).expect("recover gap base");
        skipped
            .apply_signal(MobMachineSignal::RecoverRosterMemberReset {
                agent_identity: identity.clone(),
                previous_agent_runtime_id: runtime_v0.clone(),
                previous_generation: Generation(0),
                agent_runtime_id: AgentRuntimeId::from("reset-history:2"),
                fence_token: FenceToken(8),
                generation: Generation(2),
            })
            .expect("an ascending reset replay may skip generations");
        assert_eq!(
            skipped.state().identity_runtime_generations.get(&identity),
            Some(&Generation(2))
        );

        let mut authority =
            MobMachineAuthority::recover_from_state(base).expect("recover valid base");
        authority
            .apply_signal(reset_signal(Generation(0), Generation(1), FenceToken(8)))
            .expect("exact reset replay advances the incarnation");
        assert_eq!(
            authority.state().identity_to_runtime.get(&identity),
            Some(&runtime_v1)
        );
        assert_eq!(
            authority
                .state()
                .identity_runtime_generations
                .get(&identity),
            Some(&Generation(1))
        );
        assert_eq!(
            authority
                .state()
                .identity_runtime_fence_tokens
                .get(&identity),
            Some(&FenceToken(8))
        );
        assert!(
            !authority.state().member_kickoff_pending.contains(&identity)
                && !authority
                    .state()
                    .member_kickoff_starting
                    .contains(&identity)
                && !authority
                    .state()
                    .member_kickoff_callback_pending
                    .contains(&identity)
                && !authority.state().member_kickoff_started.contains(&identity)
                && !authority.state().member_kickoff_failed.contains(&identity)
                && !authority
                    .state()
                    .member_kickoff_cancelled
                    .contains(&identity)
                && !authority
                    .state()
                    .member_kickoff_error
                    .contains_key(&identity),
            "valid reset must clear every prior kickoff fact"
        );
    }

    #[test]
    fn committed_placed_recovery_accepts_ascending_generations_only() {
        // Like the roster and reset replays, the placed replay sees only the
        // events after the last reset, so a member's first recovered
        // generation can sit above zero, and a mint above the high-water
        // leaves gaps. A repeated, regressed or exhausted generation stays
        // refused.
        let identity = AgentIdentity::from("ascending-placed-worker");
        let host = HostId("placed-host".to_string());
        let owner = SessionId("owner-session".to_string());
        let recovery_signal =
            |generation: Generation| MobMachineSignal::RecoverCommittedPlacedSpawn {
                spawn_id: PlacedSpawnId(format!("ascending-spawn-{}", generation.0)),
                agent_identity: identity.clone(),
                agent_runtime_id: AgentRuntimeId(format!(
                    "ascending-placed-worker:{}",
                    generation.0
                )),
                generation,
                fence_token: FenceToken(51),
                host_id: host.clone(),
                host_binding_generation: 1,
                member_session_id: SessionId("member-session".to_string()),
                member_peer_endpoint: MemberPeerEndpoint::new(
                    PeerName("mob/worker/ascending-placed-worker".to_string()),
                    PeerId("ascending-peer-id".to_string()),
                    PeerAddress("tcp://placed-member.test:4200".to_string()),
                    PeerSigningKey([3; 32]),
                ),
                profile_name: "worker".to_string(),
                runtime_mode: SpawnPolicyRuntimeMode::TurnDriven,
                external_addressable: true,
                provision_operation_id: "ascending-operation-id".to_string(),
                operation_owner_session_id: owner.clone(),
                member_work_orders: false,
            };
        let mut seeded = MobMachineAuthority::new();
        seeded
            .apply_signal(MobMachineSignal::RecoverOwnerBridgeSession {
                bridge_session_id: owner.clone(),
                destroy_on_owner_archive: false,
                implicit_delegation_mob: false,
            })
            .expect("recover owner before committed placed carrier");
        seeded
            .apply_signal(MobMachineSignal::RecoverHostBinding {
                host_id: host.clone(),
                pubkey: PeerSigningKey([8; 32]),
                endpoint: PeerAddress("tcp://placed-host.test:4100".to_string()),
                epoch: 1,
                binding_generation: 1,
                protocol_min: 4,
                protocol_max: 4,
                engine_version: "placed-test-engine".to_string(),
                durable_sessions: true,
                autonomous_members: true,
                hard_cancel_member: true,
                tracked_input_cancel: true,
                memory_store: true,
                mcp: true,
                resolvable_providers: std::collections::BTreeSet::from(["anthropic".to_string()]),
                approval_forwarding: false,
                member_work_orders: false,
                live_endpoint: None,
            })
            .expect("recover bound host before committed placed carrier");
        let base = seeded.state().clone();

        let mut first =
            MobMachineAuthority::recover_from_state(base.clone()).expect("recover placed base");
        first
            .apply_signal(recovery_signal(Generation(3)))
            .expect("a first recovered placed generation may sit above zero");
        assert_eq!(
            first.state().identity_runtime_generations.get(&identity),
            Some(&Generation(3))
        );

        // The identity retired at generation 1 earlier in the replayed epoch.
        let retired_at = |generation: Generation| {
            let mut state = base.clone();
            state
                .identity_runtime_generations
                .insert(identity.clone(), generation);
            state
                .identity_runtime_fence_tokens
                .insert(identity.clone(), FenceToken(50));
            state
                .member_profile_names
                .insert(identity.clone(), "worker".to_string());
            state
                .member_runtime_modes
                .insert(identity.clone(), SpawnPolicyRuntimeMode::TurnDriven);
            MobMachineAuthority::recover_from_state(state).expect("recover retired history")
        };
        for (label, retired, generation) in [
            ("repeated generation", Generation(1), Generation(1)),
            ("regressed generation", Generation(1), Generation(0)),
            (
                "exhausted generation space",
                Generation(u64::MAX),
                Generation(u64::MAX),
            ),
        ] {
            let mut authority = retired_at(retired);
            assert!(
                authority.apply_signal(recovery_signal(generation)).is_err(),
                "{label} must fail closed"
            );
            assert!(
                !authority
                    .state()
                    .identity_to_runtime
                    .contains_key(&identity),
                "{label} must recover nothing"
            );
        }
        let mut gap = retired_at(Generation(1));
        gap.apply_signal(recovery_signal(Generation(3)))
            .expect("an ascending placed replay may skip generations");
        assert_eq!(
            gap.state().identity_runtime_generations.get(&identity),
            Some(&Generation(3))
        );
    }

    #[test]
    fn retired_history_requires_next_generation_and_cannot_accept_late_peer_registration() {
        let fresh_identity = AgentIdentity::from("fresh-generation");
        let mut fresh_authority = MobMachineAuthority::new();
        let fresh_generation = MobMachineMutator::apply(
            &mut fresh_authority,
            MobMachineInput::ComputeRespawnGeneration {
                agent_identity: fresh_identity,
            },
        )
        .expect("compute a fresh identity generation");
        assert!(fresh_generation.effects().iter().any(|effect| {
            matches!(
                effect,
                MobMachineEffect::RespawnGenerationComputed {
                    next_generation: Generation(0),
                    ..
                }
            )
        }));

        let mut pre_activation = MobMachineAuthority::new();
        let pre_activation_identity = AgentIdentity::from("retired-before-activation");
        let pre_activation_runtime = AgentRuntimeId::from("retired-before-activation:0");
        seed_membership_committed_member(
            &mut pre_activation,
            &pre_activation_identity,
            &pre_activation_runtime,
        );
        assert_eq!(
            pre_activation
                .state()
                .spawn_exec_phase
                .get(&pre_activation_identity),
            Some(&SpawnExecPhase::MembershipCommitted)
        );
        pre_activation
            .apply_signal(MobMachineSignal::RecoverRosterMemberRetired {
                agent_identity: pre_activation_identity.clone(),
                agent_runtime_id: pre_activation_runtime,
                generation: Generation(0),
                preserve_machine_topology: false,
                preservation_started: false,
                session_archived: true,
                hosted_incarnation: false,
            })
            .expect("pre-activation retirement final must settle spawn execution");
        assert!(
            !pre_activation
                .state()
                .identity_to_runtime
                .contains_key(&pre_activation_identity)
                && !pre_activation
                    .state()
                    .spawn_exec_phase
                    .contains_key(&pre_activation_identity),
            "finalization must remove both current membership and a pre-activation spawn rung"
        );

        let mut pre_activation_absent = MobMachineAuthority::new();
        let absent_identity = AgentIdentity::from("retired-before-activation-absent");
        let absent_runtime = AgentRuntimeId::from("retired-before-activation-absent:0");
        seed_membership_committed_member(
            &mut pre_activation_absent,
            &absent_identity,
            &absent_runtime,
        );
        let mut absent_state = pre_activation_absent.state().clone();
        absent_state.live_runtime_ids.remove(&absent_runtime);
        let mut pre_activation_absent = MobMachineAuthority::recover_from_state(absent_state)
            .expect("recover current membership after its runtime is already absent");
        pre_activation_absent
            .apply_signal(MobMachineSignal::RecoverRosterMemberRetired {
                agent_identity: absent_identity.clone(),
                agent_runtime_id: absent_runtime,
                generation: Generation(0),
                preserve_machine_topology: false,
                preservation_started: false,
                session_archived: true,
                hosted_incarnation: false,
            })
            .expect("absent-runtime retirement final must settle spawn execution");
        assert!(
            !pre_activation_absent
                .state()
                .identity_to_runtime
                .contains_key(&absent_identity)
                && !pre_activation_absent
                    .state()
                    .spawn_exec_phase
                    .contains_key(&absent_identity),
            "current absent-runtime finalization must settle a committed spawn rung"
        );

        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("retired-reuse");
        let runtime_v0 = AgentRuntimeId::from("retired-reuse:0");
        let runtime_v1 = AgentRuntimeId::from("retired-reuse:1");
        seed_live_member(&mut authority, &identity, &runtime_v0);
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::KickoffMarkPending {
                member_id: identity.clone(),
                objective_id: "00000000-0000-0000-0000-000000000001".into(),
            },
        )
        .expect("seed old-generation kickoff");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::KickoffCancelRequested {
                member_id: identity.clone(),
            },
        )
        .expect("terminalize old-generation kickoff");
        authority
            .apply_signal(MobMachineSignal::RecoverRosterMemberRetired {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_v0.clone(),
                generation: Generation(0),
                preserve_machine_topology: false,
                preservation_started: false,
                session_archived: true,
                hosted_incarnation: false,
            })
            .expect("recover exact generation-zero final");

        assert!(
            !authority
                .state()
                .identity_to_runtime
                .contains_key(&identity)
        );
        assert_eq!(
            authority
                .state()
                .identity_runtime_generations
                .get(&identity),
            Some(&Generation(0))
        );
        assert!(
            authority
                .state()
                .member_kickoff_cancelled
                .contains(&identity)
        );
        authority
            .apply_signal(MobMachineSignal::RecoverRosterMemberRetired {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_v0.clone(),
                generation: Generation(0),
                preserve_machine_topology: false,
                preservation_started: false,
                session_archived: true,
                hosted_incarnation: false,
            })
            .expect("duplicate retirement final should converge idempotently");
        assert!(
            authority
                .state()
                .member_kickoff_cancelled
                .contains(&identity),
            "duplicate retirement final must retain old-generation kickoff history"
        );
        let successor_generation = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ComputeRespawnGeneration {
                agent_identity: identity.clone(),
            },
        )
        .expect("compute a retired identity successor generation");
        assert!(successor_generation.effects().iter().any(|effect| {
            matches!(
                effect,
                MobMachineEffect::RespawnGenerationComputed {
                    next_generation: Generation(1),
                    ..
                }
            )
        }));

        let endpoint = MemberPeerEndpoint::new(
            PeerName("late-retired-peer".to_string()),
            PeerId(meerkat_core::comms::PeerId::from_ed25519_pubkey(&[9; 32]).to_string()),
            PeerAddress("inproc://late-retired-peer".to_string()),
            PeerSigningKey([9; 32]),
        );
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::RegisterMemberPeer {
                    agent_identity: identity.clone(),
                    agent_runtime_id: runtime_v0.clone(),
                    generation: Generation(0),
                    fence_token: FenceToken(7),
                    peer_endpoint: endpoint.clone(),
                },
            )
            .is_err(),
            "a delayed peer registration must not recreate routing for retired history"
        );

        let retired_state = authority.state().clone();
        let mut spawn_authority = MobMachineAuthority::recover_from_state(retired_state.clone())
            .expect("recover history");
        MobMachineMutator::apply(
            &mut spawn_authority,
            MobMachineInput::AuthorizeSpawnProfile {
                agent_identity: identity.clone(),
                profile_name: "worker".to_string(),
                model: "test-model".to_string(),
                profile_material_digest: "reuse-digest".to_string(),
                tool_config_digest: "tool-digest".to_string(),
                skills_digest: "skills-digest".to_string(),
                provider_params_digest: None,
                output_schema_digest: None,
                external_addressable: true,
                resolved_spec_digest: None,
            },
        )
        .expect("authorize replacement profile");
        let replacement_session = SessionId::from("replacement-session");
        let begin = |generation| MobMachineInput::BeginSpawnExec {
            agent_identity: identity.clone(),
            agent_runtime_id: runtime_v1.clone(),
            fence_token: FenceToken(8),
            generation,
            profile_material_digest: "reuse-digest".to_string(),
            external_addressable: true,
            runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
            bridge_session_id: Some(replacement_session.clone()),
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
        };
        assert!(
            MobMachineMutator::apply(&mut spawn_authority, begin(Generation(0))).is_err(),
            "equal-generation reuse must fail at the generated spawn opener"
        );
        MobMachineMutator::apply(&mut spawn_authority, begin(Generation(1)))
            .expect("strict successor should open spawn execution");
        spawn_authority
            .apply_signal(MobMachineSignal::RecoverRosterMemberRetired {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_v0.clone(),
                generation: Generation(0),
                preserve_machine_topology: false,
                preservation_started: false,
                session_archived: true,
                hosted_incarnation: false,
            })
            .expect("duplicate retired-generation final should remain idempotent");
        assert_eq!(
            spawn_authority.state().spawn_exec_phase.get(&identity),
            Some(&SpawnExecPhase::Opened),
            "a delayed retired-generation final must preserve the replacement spawn opener"
        );
        assert!(
            MobMachineMutator::apply(
                &mut spawn_authority,
                MobMachineInput::CommitSpawnMembership {
                    agent_identity: identity.clone(),
                    agent_runtime_id: runtime_v1.clone(),
                    fence_token: FenceToken(8),
                    generation: Generation(0),
                    profile_material_digest: "reuse-digest".to_string(),
                    external_addressable: true,
                    runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                    bridge_session_id: Some(replacement_session.clone()),
                    replacing: None,
                    member_peer_endpoint: None,
                    spec_digest_echo: None,
                    ack_engine_version: None,
                    placed_spawn_id: None,
                    provision_operation_id: None,
                    definition_wiring_exempt: false,
                },
            )
            .is_err(),
            "equal-generation reuse must also fail at membership commit"
        );
        MobMachineMutator::apply(
            &mut spawn_authority,
            MobMachineInput::CommitSpawnMembership {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_v1.clone(),
                fence_token: FenceToken(8),
                generation: Generation(1),
                profile_material_digest: "reuse-digest".to_string(),
                external_addressable: true,
                runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                bridge_session_id: Some(replacement_session),
                replacing: None,
                member_peer_endpoint: None,
                spec_digest_echo: None,
                ack_engine_version: None,
                placed_spawn_id: None,
                provision_operation_id: None,
                definition_wiring_exempt: false,
            },
        )
        .expect("strict successor should commit membership");
        assert!(
            MobMachineMutator::apply(
                &mut spawn_authority,
                MobMachineInput::RegisterMemberPeer {
                    agent_identity: identity.clone(),
                    agent_runtime_id: runtime_v0.clone(),
                    generation: Generation(0),
                    fence_token: FenceToken(7),
                    peer_endpoint: endpoint,
                },
            )
            .is_err(),
            "generation-zero peer registration delayed until after generation one must fail"
        );
        assert!(
            !spawn_authority
                .state()
                .member_kickoff_cancelled
                .contains(&identity),
            "new membership commit must clear the prior generation kickoff terminal"
        );

        let mut replay_authority =
            MobMachineAuthority::recover_from_state(retired_state).expect("recover replay history");
        assert!(
            replay_authority
                .apply_signal(MobMachineSignal::RecoverRosterMember {
                    agent_identity: identity.clone(),
                    agent_runtime_id: runtime_v0,
                    fence_token: FenceToken(7),
                    generation: Generation(0),
                    profile_name: "worker".to_string(),
                    runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                    external_addressable: true,
                })
                .is_err(),
            "an equal-generation replay must not resurrect the retired incarnation"
        );
        replay_authority
            .apply_signal(MobMachineSignal::RecoverRosterMember {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_v1.clone(),
                fence_token: FenceToken(8),
                generation: Generation(1),
                profile_name: "worker".to_string(),
                runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                external_addressable: true,
            })
            .expect("strictly newer replay should install the current binding");
        assert_eq!(
            replay_authority.state().identity_to_runtime.get(&identity),
            Some(&runtime_v1)
        );
        assert!(
            !replay_authority
                .state()
                .member_kickoff_cancelled
                .contains(&identity),
            "new-generation replay must clear the prior kickoff terminal"
        );
    }

    #[test]
    fn retired_replay_for_another_generation_never_prunes_the_current_runtime() {
        let mut seeded = MobMachineAuthority::new();
        let identity = AgentIdentity::from("retired-replay-current-runtime");
        let runtime = AgentRuntimeId::from("retired-replay-current-runtime:0");
        seed_live_member(&mut seeded, &identity, &runtime);

        // The identity still maps to its generation-zero runtime, which is no
        // longer live. A Retired record naming that runtime with another
        // generation is inconsistent (a runtime id names its generation) and
        // matches no arm.
        let mut current = seeded.state().clone();
        current.live_runtime_ids.remove(&runtime);
        let mut authority = MobMachineAuthority::recover_from_state(current)
            .expect("recover a current incarnation whose runtime is gone");
        let before = authority.state().clone();
        assert!(
            authority
                .apply_signal(MobMachineSignal::RecoverRosterMemberRetired {
                    agent_identity: identity.clone(),
                    agent_runtime_id: runtime.clone(),
                    generation: Generation(1),
                    preserve_machine_topology: false,
                    preservation_started: false,
                    session_archived: true,
                    hosted_incarnation: false,
                })
                .is_err(),
            "a Retired record with another generation must not settle the current runtime"
        );
        assert_eq!(authority.state(), &before);

        // Control: a delayed final of an older generation, for an identity
        // that maps to no runtime, still takes the stale-incarnation arm. It
        // prunes the stale runtime's bookkeeping and keeps the identity's
        // history. The later incarnation's own retirement replay removed its
        // membership and, with it, its residency (the materialization phase
        // and its epoch), as RecoverRosterMemberRetiredRunning does.
        let mut retired = seeded.state().clone();
        retired.identity_to_runtime.remove(&identity);
        retired.member_session_bindings.remove(&identity);
        // A replayed retirement removes the residency phase with the seat
        // (RecoverRosterMemberRetiredRunning): a phase belongs to seated,
        // session-bound members only.
        retired.member_materialization.remove(&identity);
        retired.member_materialization_epoch.remove(&identity);
        retired
            .identity_runtime_generations
            .insert(identity.clone(), Generation(1));
        let mut authority = MobMachineAuthority::recover_from_state(retired)
            .expect("recover an identity whose later incarnation retired");
        assert!(authority.state().live_runtime_ids.contains(&runtime));
        assert!(
            authority
                .state()
                .runtime_fence_tokens
                .contains_key(&runtime)
        );
        authority
            .apply_signal(MobMachineSignal::RecoverRosterMemberRetired {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime.clone(),
                generation: Generation(0),
                preserve_machine_topology: false,
                preservation_started: false,
                session_archived: true,
                hosted_incarnation: false,
            })
            .expect("a delayed final of an older generation prunes its runtime");
        assert!(!authority.state().live_runtime_ids.contains(&runtime));
        assert!(
            !authority
                .state()
                .runtime_fence_tokens
                .contains_key(&runtime)
        );
        assert_eq!(
            authority
                .state()
                .identity_runtime_generations
                .get(&identity),
            Some(&Generation(1))
        );
    }

    fn retire_at_scope_verdict(
        authority: &mut MobMachineAuthority,
        identity: &AgentIdentity,
        runtime_id: &AgentRuntimeId,
        fence_token: FenceToken,
        session_id: &SessionId,
    ) -> RetireAtScopeVerdictKind {
        MobMachineMutator::apply(
            authority,
            MobMachineInput::RetireAtScope {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id.clone(),
                fence_token,
                session_id: session_id.clone(),
            },
        )
        .expect("RetireAtScope classifies every scope in every phase")
        .into_effects()
        .into_iter()
        .find_map(|effect| match effect {
            MobMachineEffect::RetireAtScopeResolved { verdict, .. } => Some(verdict),
            _ => None,
        })
        .expect("RetireAtScope resolves exactly one verdict")
    }

    #[test]
    fn retire_at_scope_names_the_current_incarnation_and_nothing_else() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("scoped-retire-live");
        let runtime_id = AgentRuntimeId::from("scoped-retire-live:0");
        let session_id = seed_live_member(&mut authority, &identity, &runtime_id);
        let fence = *authority
            .state()
            .identity_runtime_fence_tokens
            .get(&identity)
            .expect("seeded fence");
        let before = authority.state().clone();
        for (runtime, fence, session, expected) in [
            (
                runtime_id.clone(),
                fence,
                session_id.clone(),
                RetireAtScopeVerdictKind::Current,
            ),
            (
                runtime_id.clone(),
                FenceToken(fence.0 + 1),
                session_id.clone(),
                RetireAtScopeVerdictKind::StaleFenceToken,
            ),
            (
                AgentRuntimeId::from("scoped-retire-live:1"),
                fence,
                session_id.clone(),
                RetireAtScopeVerdictKind::StaleFenceToken,
            ),
            (
                runtime_id.clone(),
                fence,
                SessionId::from("scoped-retire-other-session"),
                RetireAtScopeVerdictKind::StaleSessionBinding,
            ),
        ] {
            assert_eq!(
                retire_at_scope_verdict(&mut authority, &identity, &runtime, fence, &session),
                expected,
                "scope ({runtime:?}, {fence:?}, {session:?})"
            );
        }
        let never = AgentIdentity::from("scoped-retire-never-a-member");
        assert_eq!(
            retire_at_scope_verdict(
                &mut authority,
                &never,
                &AgentRuntimeId::from("scoped-retire-never-a-member:0"),
                fence,
                &session_id,
            ),
            RetireAtScopeVerdictKind::NoCurrentIncarnation
        );
        assert_eq!(
            authority.state(),
            &before,
            "the classifier changes no state"
        );

        begin_completion_lifecycle_quiesce(
            &mut authority,
            PlacedCompletionLifecycleIntentKind::Stop,
        );
        MobMachineMutator::apply(&mut authority, MobMachineInput::Stop).expect("stop");
        assert_eq!(
            retire_at_scope_verdict(&mut authority, &identity, &runtime_id, fence, &session_id),
            RetireAtScopeVerdictKind::Current,
            "a stopped mob still names its current incarnation"
        );
    }

    #[test]
    fn retire_at_scope_keeps_a_releasing_retirement_current_for_its_own_session() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("scoped-retire-releasing");
        let runtime_id = AgentRuntimeId::from("scoped-retire-releasing:0");
        let session_id = seed_live_member(&mut authority, &identity, &runtime_id);
        let fence = *authority
            .state()
            .identity_runtime_fence_tokens
            .get(&identity)
            .expect("seeded fence");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::Retire {
                mob_id: MobId::from("scoped-retire-releasing-mob"),
                agent_runtime_id: runtime_id.clone(),
                agent_identity: identity.clone(),
                generation: Generation(0),
                releasing: Some(session_id.clone()),
                session_id: Some(session_id.clone()),
            },
        )
        .expect("open a releasing retirement");
        assert!(
            !authority
                .state()
                .member_session_bindings
                .contains_key(&identity),
            "the releasing retirement moved the session binding"
        );
        assert_eq!(
            retire_at_scope_verdict(&mut authority, &identity, &runtime_id, fence, &session_id),
            RetireAtScopeVerdictKind::Current,
            "the Retiring incarnation is current for the session its retirement releases"
        );
        assert_eq!(
            retire_at_scope_verdict(
                &mut authority,
                &identity,
                &runtime_id,
                fence,
                &SessionId::from("scoped-retire-releasing-other"),
            ),
            RetireAtScopeVerdictKind::StaleSessionBinding
        );
    }

    #[test]
    fn retire_at_scope_keeps_a_retiring_placed_member_current_through_its_binding() {
        let identity = AgentIdentity::from("scoped-retire-placed");
        let runtime_id = AgentRuntimeId("scoped-retire-placed:0".to_string());
        let host_id = HostId("scoped-retire-placed-host".to_string());
        let member_session_id = SessionId("scoped-retire-placed-session".to_string());
        let owner_session_id = SessionId("scoped-retire-placed-owner".to_string());
        let fence = FenceToken(51);
        let mut authority = MobMachineAuthority::new();
        authority
            .apply_signal(MobMachineSignal::RecoverOwnerBridgeSession {
                bridge_session_id: owner_session_id.clone(),
                destroy_on_owner_archive: false,
                implicit_delegation_mob: false,
            })
            .expect("recover the placed member's owner");
        authority
            .apply_signal(MobMachineSignal::RecoverHostBinding {
                host_id: host_id.clone(),
                pubkey: PeerSigningKey([8; 32]),
                endpoint: PeerAddress("tcp://scoped-retire-placed-host.test:4100".to_string()),
                epoch: 1,
                binding_generation: 1,
                protocol_min: 4,
                protocol_max: 4,
                engine_version: "scoped-retire-placed-engine".to_string(),
                durable_sessions: true,
                autonomous_members: true,
                hard_cancel_member: true,
                tracked_input_cancel: true,
                memory_store: true,
                mcp: true,
                resolvable_providers: std::collections::BTreeSet::from(["anthropic".to_string()]),
                approval_forwarding: false,
                member_work_orders: false,
                live_endpoint: None,
            })
            .expect("recover the placed member's host");
        authority
            .apply_signal(MobMachineSignal::RecoverCommittedPlacedSpawn {
                spawn_id: PlacedSpawnId("scoped-retire-placed-spawn".to_string()),
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id.clone(),
                generation: Generation(0),
                fence_token: fence,
                host_id,
                host_binding_generation: 1,
                member_session_id: member_session_id.clone(),
                member_peer_endpoint: MemberPeerEndpoint::new(
                    PeerName("mob/worker/scoped-retire-placed".to_string()),
                    PeerId("scoped-retire-placed-peer".to_string()),
                    PeerAddress("tcp://scoped-retire-placed-member.test:4200".to_string()),
                    PeerSigningKey([3; 32]),
                ),
                profile_name: "worker".to_string(),
                runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                external_addressable: true,
                provision_operation_id: "scoped-retire-placed-operation".to_string(),
                operation_owner_session_id: owner_session_id,
                member_work_orders: false,
            })
            .expect("recover the placed member");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::Retire {
                mob_id: MobId::from("scoped-retire-placed-mob"),
                agent_runtime_id: runtime_id.clone(),
                agent_identity: identity.clone(),
                generation: Generation(0),
                releasing: Some(member_session_id.clone()),
                session_id: Some(member_session_id.clone()),
            },
        )
        .expect("open the placed member's releasing retirement");
        assert_eq!(
            authority.state().member_state_markers.get(&runtime_id),
            Some(&MobMemberState::Retiring)
        );
        assert!(
            !authority
                .state()
                .runtime_retire_pending_sessions
                .contains_key(&runtime_id),
            "a placed retirement keeps its binding and parks no session"
        );
        assert_eq!(
            retire_at_scope_verdict(
                &mut authority,
                &identity,
                &runtime_id,
                fence,
                &member_session_id,
            ),
            RetireAtScopeVerdictKind::Current,
            "the retiring placed member is current through its kept binding"
        );
    }

    #[test]
    fn retire_at_scope_refuses_in_a_completed_mob() {
        let mut authority = MobMachineAuthority::new();
        begin_completion_lifecycle_quiesce(
            &mut authority,
            PlacedCompletionLifecycleIntentKind::Complete,
        );
        MobMachineMutator::apply(&mut authority, MobMachineInput::Complete)
            .expect("complete the mob");
        assert_eq!(
            retire_at_scope_verdict(
                &mut authority,
                &AgentIdentity::from("scoped-retire-completed"),
                &AgentRuntimeId::from("scoped-retire-completed:0"),
                FenceToken(1),
                &SessionId::from("scoped-retire-completed-session"),
            ),
            RetireAtScopeVerdictKind::MobNotRunning
        );
    }

    #[test]
    fn exhausted_generation_history_cannot_compute_or_recover_generation_zero() {
        let identity = AgentIdentity::from("generation-exhausted");
        let runtime = AgentRuntimeId::from("generation-exhausted:max");
        let mut seeded = MobMachineAuthority::new();
        seed_live_member(&mut seeded, &identity, &runtime);
        let mut exhausted_state = as_replayed_dormant(seeded.state().clone(), &identity, &runtime);
        exhausted_state
            .identity_runtime_generations
            .insert(identity.clone(), Generation(u64::MAX));
        let mut authority = MobMachineAuthority::recover_from_state(exhausted_state)
            .expect("MAX generation is valid retained history");

        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::ComputeRespawnGeneration {
                    agent_identity: identity.clone(),
                },
            )
            .is_err(),
            "MAX generation has no successor"
        );
        assert!(
            authority
                .apply_signal(MobMachineSignal::RecoverRosterMemberReset {
                    agent_identity: identity,
                    previous_agent_runtime_id: runtime,
                    previous_generation: Generation(u64::MAX),
                    agent_runtime_id: AgentRuntimeId::from("generation-exhausted:0"),
                    fence_token: FenceToken(99),
                    generation: Generation(0),
                })
                .is_err(),
            "MAX generation must never wrap to generation zero during recovery"
        );
    }

    #[test]
    fn member_lifecycle_projection_is_derived_from_machine_membership() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("worker");
        let runtime_id = AgentRuntimeId::from("worker:1");

        assert_eq!(
            authority.state().member_lifecycle_for_identity(&identity),
            MobMemberLifecycleMaterial {
                status: MobMemberLifecycleStatus::Unknown,
                terminal_class: MobMemberTerminalClass::TerminalUnknown,
                error: None,
            }
        );

        let session_id = seed_live_member(&mut authority, &identity, &runtime_id);
        let active = authority.state().member_lifecycle_for_identity(&identity);
        assert_eq!(
            active,
            MobMemberLifecycleMaterial {
                status: MobMemberLifecycleStatus::Active,
                terminal_class: MobMemberTerminalClass::Running,
                error: None,
            }
        );
        assert!(!active.is_terminal());

        authority
            .apply_signal(MobMachineSignal::RetireMember {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id.clone(),
                fence_token: FenceToken(7),
                session_id: Some(session_id.clone()),
            })
            .expect("RetireMember should mark the live member as retiring");
        let retiring = authority.state().member_lifecycle_for_identity(&identity);
        assert_eq!(
            retiring,
            MobMemberLifecycleMaterial {
                status: MobMemberLifecycleStatus::Retiring,
                terminal_class: MobMemberTerminalClass::Running,
                error: None,
            }
        );
        assert!(!retiring.is_terminal());

        authority
            .apply_signal(MobMachineSignal::ObserveRuntimeRetired {
                agent_runtime_id: runtime_id.clone(),
                fence_token: FenceToken(7),
            })
            .expect("runtime retire observation should remove runtime liveness");
        authority
            .apply_signal(MobMachineSignal::ObserveMemberRetirementArchived {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id.clone(),
                fence_token: FenceToken(7),
                generation: Generation(0),
                session_id: Some(session_id),
                disposal: MemberSessionDisposal::Archived,
                preserve_machine_topology: false,
            })
            .expect("archive completion should clear retiring marker");
        let completed = authority.state().member_lifecycle_for_identity(&identity);
        assert_eq!(
            completed,
            MobMemberLifecycleMaterial {
                status: MobMemberLifecycleStatus::Completed,
                terminal_class: MobMemberTerminalClass::TerminalCompleted,
                error: None,
            }
        );
        assert!(completed.is_terminal());
    }

    #[test]
    fn active_profile_projection_returns_every_machine_owned_identity() {
        let profile = crate::ids::ProfileName::from("test");
        let mut authority = MobMachineAuthority::new();
        assert_eq!(
            authority
                .state()
                .active_member_identities_for_profile(&profile),
            Vec::<crate::ids::AgentIdentity>::new()
        );

        let first = AgentIdentity::from("lead-one");
        seed_live_member(&mut authority, &first, &AgentRuntimeId::from("lead-one:1"));
        assert_eq!(
            authority
                .state()
                .active_member_identities_for_profile(&profile),
            vec![crate::ids::AgentIdentity::from("lead-one")]
        );

        let second = AgentIdentity::from("lead-two");
        seed_live_member(&mut authority, &second, &AgentRuntimeId::from("lead-two:1"));
        assert_eq!(
            authority
                .state()
                .active_member_identities_for_profile(&profile),
            vec![
                crate::ids::AgentIdentity::from("lead-one"),
                crate::ids::AgentIdentity::from("lead-two"),
            ]
        );
    }

    #[test]
    fn member_lifecycle_restore_failure_is_machine_terminal_truth() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("worker");
        let runtime_id = AgentRuntimeId::from("worker:1");

        seed_live_member(&mut authority, &identity, &runtime_id);
        authority
            .apply_signal(MobMachineSignal::RecoverMemberRestoreFailure {
                agent_identity: identity.clone(),
                reason: "missing durable session".to_string(),
            })
            .expect("restore failure should be recorded by machine authority");

        assert_eq!(
            authority.state().member_lifecycle_for_identity(&identity),
            MobMemberLifecycleMaterial {
                status: MobMemberLifecycleStatus::Broken,
                terminal_class: MobMemberTerminalClass::TerminalFailure,
                error: Some("missing durable session".to_string()),
            }
        );
    }

    #[test]
    fn kickoff_cancelled_outcome_uses_machine_cancelled_truth() {
        let mut authority = MobMachineAuthority::new();
        let member_id = AgentIdentity::from("worker");

        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::KickoffMarkPending {
                member_id: member_id.clone(),
                objective_id: "00000000-0000-0000-0000-000000000001".into(),
            },
        )
        .expect("kickoff should enter pending state");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::KickoffMarkStarting {
                member_id: member_id.clone(),
            },
        )
        .expect("kickoff should enter starting state");

        let cancelled = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::KickoffCancelRequested {
                member_id: member_id.clone(),
            },
        )
        .expect("generated kickoff cancellation should be accepted");

        assert!(cancelled.effects().iter().any(|effect| {
            matches!(
                effect,
                MobMachineEffect::PersistKickoffUpdate {
                    member_id: effect_member_id,
                    phase: KickoffPhase::Cancelled,
                } if effect_member_id == &member_id
            )
        }));
        assert!(
            authority
                .state()
                .member_kickoff_cancelled
                .contains(&member_id)
        );
        assert!(!authority.state().member_kickoff_failed.contains(&member_id));
        assert!(
            !authority
                .state()
                .member_kickoff_error
                .contains_key(&member_id)
        );
    }

    #[test]
    fn member_progress_health_is_classified_by_machine_elapsed_time() {
        let mut authority = MobMachineAuthority::new();
        let member_id = AgentIdentity::from("worker");

        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ObserveMemberProgress {
                agent_identity: member_id.clone(),
                run_open: true,
                in_flight_work: 2,
                progress_token: "run-1:started".into(),
                observed_at_ms: 1_000,
            },
        )
        .expect("first open observation should establish progress");
        assert_eq!(
            authority.state().member_health_class.get(&member_id),
            Some(&MemberHealthClass::Healthy)
        );

        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ObserveMemberProgress {
                agent_identity: member_id.clone(),
                run_open: true,
                in_flight_work: 2,
                progress_token: "run-1:started".into(),
                observed_at_ms: 61_000,
            },
        )
        .expect("unchanged open work should become degraded at the machine threshold");
        assert_eq!(
            authority.state().member_health_class.get(&member_id),
            Some(&MemberHealthClass::Degraded)
        );

        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ObserveMemberProgress {
                agent_identity: member_id.clone(),
                run_open: true,
                in_flight_work: 2,
                progress_token: "run-1:started".into(),
                observed_at_ms: 301_000,
            },
        )
        .expect("unchanged open work should become wedged at the machine threshold");
        assert_eq!(
            authority.state().member_health_class.get(&member_id),
            Some(&MemberHealthClass::Wedged)
        );

        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ObserveMemberProgress {
                agent_identity: member_id.clone(),
                run_open: false,
                in_flight_work: 0,
                progress_token: "stale-clock-heal".into(),
                observed_at_ms: 60_000,
            },
        )
        .expect("stale wall-clock observation should be accepted as a no-op");
        assert_eq!(
            authority.state().member_health_class.get(&member_id),
            Some(&MemberHealthClass::Wedged),
            "a regressed wall clock must not heal machine-owned health"
        );
        assert_eq!(
            authority.state().member_progress_tokens.get(&member_id),
            Some(&"run-1:started".to_string())
        );

        let near_max = AgentIdentity::from("near-max-clock");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ObserveMemberProgress {
                agent_identity: near_max.clone(),
                run_open: true,
                in_flight_work: 1,
                progress_token: "open".into(),
                observed_at_ms: u64::MAX - 1,
            },
        )
        .expect("near-max observation should establish progress");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ObserveMemberProgress {
                agent_identity: near_max.clone(),
                run_open: true,
                in_flight_work: 1,
                progress_token: "open".into(),
                observed_at_ms: u64::MAX,
            },
        )
        .expect("elapsed classification must not overflow at u64::MAX");
        assert_eq!(
            authority.state().member_health_class.get(&near_max),
            Some(&MemberHealthClass::Healthy)
        );
    }

    /// Records a wedged execution-health history for `identity`: an open run
    /// whose progress token does not change for five minutes.
    fn observe_wedged_member(authority: &mut MobMachineAuthority, identity: &AgentIdentity) {
        for observed_at_ms in [1_000, 301_000] {
            MobMachineMutator::apply(
                authority,
                MobMachineInput::ObserveMemberProgress {
                    agent_identity: identity.clone(),
                    run_open: true,
                    in_flight_work: 2,
                    progress_token: "previous-incarnation:open".into(),
                    observed_at_ms,
                },
            )
            .expect("observe the previous incarnation's execution");
        }
        assert_eq!(
            authority.state().member_health_class.get(identity),
            Some(&MemberHealthClass::Wedged),
            "the previous incarnation is wedged"
        );
    }

    /// The minted incarnation has no execution-health history, and its first
    /// observation starts a fresh progress clock: the raw snapshot the
    /// previous incarnation was wedged on reads as progress, not as a wait.
    fn assert_fresh_execution_health(
        authority: &mut MobMachineAuthority,
        identity: &AgentIdentity,
        label: &str,
    ) {
        let state = authority.state();
        assert!(
            !state.member_run_open.contains_key(identity),
            "{label}: run state carried over"
        );
        assert!(
            !state.member_in_flight_work.contains_key(identity),
            "{label}: in-flight work carried over"
        );
        assert!(
            !state.member_progress_tokens.contains_key(identity),
            "{label}: progress token carried over"
        );
        assert!(
            !state.member_last_observed_at_ms.contains_key(identity),
            "{label}: last observation carried over"
        );
        assert!(
            !state.member_last_progress_at_ms.contains_key(identity),
            "{label}: progress clock carried over"
        );
        assert!(
            !state.member_last_progress_event.contains_key(identity),
            "{label}: progress event carried over"
        );
        assert!(
            !state.member_health_class.contains_key(identity),
            "{label}: health class carried over"
        );

        MobMachineMutator::apply(
            authority,
            MobMachineInput::ObserveMemberProgress {
                agent_identity: identity.clone(),
                run_open: true,
                in_flight_work: 2,
                progress_token: "previous-incarnation:open".into(),
                observed_at_ms: 302_000,
            },
        )
        .unwrap_or_else(|error| {
            panic!("{label}: first observation of the new incarnation: {error:?}")
        });
        let state = authority.state();
        assert_eq!(
            state.member_last_progress_event.get(identity),
            Some(&MemberProgressEventKind::ExecutionAdvanced),
            "{label}: the first observation is progress"
        );
        assert_eq!(
            state.member_health_class.get(identity),
            Some(&MemberHealthClass::Healthy),
            "{label}: the new incarnation starts healthy"
        );
        assert_eq!(
            state.member_last_progress_at_ms.get(identity),
            Some(&302_000),
            "{label}: the progress clock starts at the first observation"
        );
    }

    #[test]
    fn respawned_member_starts_without_the_previous_execution_health() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("respawn-health-history");
        let runtime_v0 = AgentRuntimeId::from("respawn-health-history:0");
        let runtime_v1 = AgentRuntimeId::from("respawn-health-history:1");
        let digest = "respawn-health-profile-digest".to_string();

        let spawn = |authority: &mut MobMachineAuthority,
                     runtime_id: &AgentRuntimeId,
                     fence_token: FenceToken,
                     generation: Generation| {
            MobMachineMutator::apply(
                authority,
                MobMachineInput::AuthorizeSpawnProfile {
                    agent_identity: identity.clone(),
                    profile_name: "worker".to_string(),
                    model: "test-model".to_string(),
                    profile_material_digest: digest.clone(),
                    tool_config_digest: "test-tool-config-digest".to_string(),
                    skills_digest: "test-skills-digest".to_string(),
                    provider_params_digest: None,
                    output_schema_digest: None,
                    external_addressable: true,
                    resolved_spec_digest: None,
                },
            )
            .expect("authorize the spawn profile");
            MobMachineMutator::apply(
                authority,
                MobMachineInput::BeginSpawnExec {
                    agent_identity: identity.clone(),
                    agent_runtime_id: runtime_id.clone(),
                    fence_token,
                    generation,
                    profile_material_digest: digest.clone(),
                    external_addressable: true,
                    runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                    bridge_session_id: None,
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
                },
            )
            .expect("open the spawn execution");
            MobMachineMutator::apply(
                authority,
                MobMachineInput::CommitSpawnMembership {
                    agent_identity: identity.clone(),
                    agent_runtime_id: runtime_id.clone(),
                    fence_token,
                    generation,
                    profile_material_digest: digest.clone(),
                    external_addressable: true,
                    runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                    bridge_session_id: None,
                    replacing: None,
                    member_peer_endpoint: None,
                    spec_digest_echo: None,
                    ack_engine_version: None,
                    placed_spawn_id: None,
                    provision_operation_id: None,
                    definition_wiring_exempt: false,
                },
            )
            .expect("commit the membership");
        };

        spawn(&mut authority, &runtime_v0, FenceToken(7), Generation(0));
        observe_wedged_member(&mut authority, &identity);

        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::Retire {
                mob_id: MobId::from("respawn-health-history-mob"),
                agent_runtime_id: runtime_v0.clone(),
                agent_identity: identity.clone(),
                generation: Generation(0),
                releasing: None,
                session_id: None,
            },
        )
        .expect("admit the retirement");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RecordRemoteMemberRuntimeRetired {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_v0.clone(),
                fence_token: FenceToken(7),
                generation: Generation(0),
            },
        )
        .expect("record the runtime retirement");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RecordRemoteMemberSupervisorRevoked {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_v0.clone(),
                fence_token: FenceToken(7),
                generation: Generation(0),
            },
        )
        .expect("record the supervisor revocation");
        authority
            .apply_signal(
                MobMachineSignal::ObserveRemoteMemberRetirementArchivedAndSupervisorRevoked {
                    agent_identity: identity.clone(),
                    agent_runtime_id: runtime_v0,
                    fence_token: FenceToken(7),
                    generation: Generation(0),
                    preserve_machine_topology: false,
                },
            )
            .expect("settle the retirement");
        assert!(
            !authority
                .state()
                .identity_to_runtime
                .contains_key(&identity)
        );

        spawn(&mut authority, &runtime_v1, FenceToken(8), Generation(1));
        assert_eq!(
            authority.state().identity_to_runtime.get(&identity),
            Some(&runtime_v1)
        );
        assert_fresh_execution_health(&mut authority, &identity, "respawn commit");
    }

    #[test]
    fn recovered_roster_member_starts_without_the_previous_execution_health() {
        let identity = AgentIdentity::from("recovered-health-history");
        let mut authority = MobMachineAuthority::new();
        observe_wedged_member(&mut authority, &identity);
        authority
            .apply_signal(MobMachineSignal::RecoverRosterMember {
                agent_identity: identity.clone(),
                agent_runtime_id: AgentRuntimeId::from("recovered-health-history:0"),
                fence_token: FenceToken(7),
                generation: Generation(0),
                profile_name: "worker".to_string(),
                runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                external_addressable: true,
            })
            .expect("recover the roster member");
        assert_fresh_execution_health(&mut authority, &identity, "roster recovery");
    }

    #[test]
    fn recovered_reset_starts_without_the_previous_execution_health() {
        let identity = AgentIdentity::from("reset-health-history");
        let runtime_v0 = AgentRuntimeId::from("reset-health-history:0");
        let runtime_v1 = AgentRuntimeId::from("reset-health-history:1");
        let mut seeded = MobMachineAuthority::new();
        seed_live_member(&mut seeded, &identity, &runtime_v0);
        observe_wedged_member(&mut seeded, &identity);
        let mut authority = MobMachineAuthority::recover_from_state(as_replayed_dormant(
            seeded.state().clone(),
            &identity,
            &runtime_v0,
        ))
        .expect("recover a member with an execution-health history");
        authority
            .apply_signal(MobMachineSignal::RecoverRosterMemberReset {
                agent_identity: identity.clone(),
                previous_agent_runtime_id: runtime_v0,
                previous_generation: Generation(0),
                agent_runtime_id: runtime_v1.clone(),
                fence_token: FenceToken(8),
                generation: Generation(1),
            })
            .expect("an exact reset replay mints the next incarnation");
        assert_eq!(
            authority.state().identity_to_runtime.get(&identity),
            Some(&runtime_v1)
        );
        assert_fresh_execution_health(&mut authority, &identity, "reset recovery");
    }

    #[test]
    fn recovered_placed_member_starts_without_the_previous_execution_health() {
        let identity = AgentIdentity::from("placed-health-history");
        let host = HostId("placed-health-host".to_string());
        let mut authority = MobMachineAuthority::new();
        authority
            .apply_signal(MobMachineSignal::RecoverOwnerBridgeSession {
                bridge_session_id: SessionId("owner-session".to_string()),
                destroy_on_owner_archive: false,
                implicit_delegation_mob: false,
            })
            .expect("recover owner");
        authority
            .apply_signal(MobMachineSignal::RecoverHostBinding {
                host_id: host.clone(),
                pubkey: PeerSigningKey([8; 32]),
                endpoint: PeerAddress("tcp://placed-health-host.test:4100".to_string()),
                epoch: 1,
                binding_generation: 1,
                protocol_min: 4,
                protocol_max: 4,
                engine_version: "placed-test-engine".to_string(),
                durable_sessions: true,
                autonomous_members: true,
                hard_cancel_member: true,
                tracked_input_cancel: true,
                memory_store: true,
                mcp: true,
                resolvable_providers: std::collections::BTreeSet::from(["anthropic".to_string()]),
                approval_forwarding: false,
                member_work_orders: false,
                live_endpoint: None,
            })
            .expect("recover bound host");
        observe_wedged_member(&mut authority, &identity);
        authority
            .apply_signal(MobMachineSignal::RecoverCommittedPlacedSpawn {
                spawn_id: PlacedSpawnId("placed-health-spawn".to_string()),
                agent_identity: identity.clone(),
                agent_runtime_id: AgentRuntimeId("placed-health-history:0".to_string()),
                generation: Generation(0),
                fence_token: FenceToken(7),
                host_id: host,
                host_binding_generation: 1,
                member_session_id: SessionId("placed-health-session".to_string()),
                member_peer_endpoint: MemberPeerEndpoint::new(
                    PeerName("mob/worker/placed-health-history".to_string()),
                    PeerId("placed-health-peer".to_string()),
                    PeerAddress("tcp://placed-health-member.test:4200".to_string()),
                    PeerSigningKey([3; 32]),
                ),
                profile_name: "worker".to_string(),
                runtime_mode: SpawnPolicyRuntimeMode::TurnDriven,
                external_addressable: true,
                provision_operation_id: "placed-health-operation".to_string(),
                operation_owner_session_id: SessionId("owner-session".to_string()),
                member_work_orders: false,
            })
            .expect("recover the committed placed member");
        assert_fresh_execution_health(&mut authority, &identity, "placed recovery");
    }

    #[test]
    fn objective_conclusion_is_owned_idempotent_and_outcome_stable() {
        let mut authority = MobMachineAuthority::new();
        let member_id = AgentIdentity::from("worker");
        let objective_id = "00000000-0000-0000-0000-000000000029";

        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::KickoffMarkPending {
                member_id: member_id.clone(),
                objective_id: objective_id.into(),
            },
        )
        .expect("kickoff should mint an objective binding");
        let concluded = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ConcludeObjective {
                member_id: member_id.clone(),
                objective_id: objective_id.into(),
                outcome: "completed".into(),
            },
        )
        .expect("the owning member objective should conclude");
        assert!(concluded.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::PersistObjectiveConclusion { objective_id: id, outcome, .. }
                if id.as_str() == objective_id && outcome.as_str() == "completed"
        )));

        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ConcludeObjective {
                member_id: member_id.clone(),
                objective_id: objective_id.into(),
                outcome: "completed".into(),
            },
        )
        .expect("an identical conclusion should be idempotent");
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::ConcludeObjective {
                    member_id,
                    objective_id: objective_id.into(),
                    outcome: "failed".into(),
                },
            )
            .is_err(),
            "a concluded objective must reject outcome rewriting"
        );
    }

    #[test]
    fn recovered_kickoff_lifecycle_is_machine_owned() {
        let mut authority = MobMachineAuthority::new();
        let member_id = AgentIdentity::from("worker");

        authority
            .apply_signal(MobMachineSignal::RecoverMemberKickoff {
                member_id: member_id.clone(),
                phase: KickoffPhase::Starting,
                error: None,
            })
            .expect("recovered starting kickoff should be accepted");
        assert_eq!(
            authority
                .state()
                .kickoff_material_for_member_id(member_id.0.as_str()),
            Some(MobMemberKickoffMaterial {
                phase: KickoffPhase::Starting,
                error: None,
            })
        );

        authority
            .apply_signal(MobMachineSignal::RecoverMemberKickoff {
                member_id: member_id.clone(),
                phase: KickoffPhase::Failed,
                error: Some("runtime failed".to_string()),
            })
            .expect("recovered failed kickoff should be accepted");
        assert_eq!(
            authority
                .state()
                .kickoff_material_for_member_id(member_id.0.as_str()),
            Some(MobMemberKickoffMaterial {
                phase: KickoffPhase::Failed,
                error: Some("runtime failed".to_string()),
            })
        );
        assert!(
            !authority
                .state()
                .member_kickoff_starting
                .contains(&member_id)
        );
    }

    #[test]
    fn respawn_topology_restore_result_class_is_machine_owned() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("worker");
        let runtime_id = AgentRuntimeId::from("worker:1");
        let failed_peer = RespawnTopologyPeerId::from("peer");
        let expected_failed_peer_ids = vec![failed_peer];

        seed_live_member(&mut authority, &identity, &runtime_id);

        let completed = authority
            .apply_signal(MobMachineSignal::ResolveRespawnTopologyRestore {
                agent_identity: identity.clone(),
                failed_peer_ids: Vec::new(),
            })
            .expect("machine should classify empty restore failures as completed");
        assert!(completed.effects().iter().any(|effect| {
            matches!(
                effect,
                MobMachineEffect::RespawnTopologyRestoreResolved {
                    agent_identity,
                    result: RespawnTopologyRestoreResultKind::Completed,
                    failed_peer_ids,
                } if *agent_identity == identity && failed_peer_ids.is_empty()
            )
        }));

        let failed = authority
            .apply_signal(MobMachineSignal::ResolveRespawnTopologyRestore {
                agent_identity: identity.clone(),
                failed_peer_ids: expected_failed_peer_ids.clone(),
            })
            .expect("machine should classify non-empty restore failures as topology failure");
        assert!(failed.effects().iter().any(|effect| {
            matches!(
                effect,
                MobMachineEffect::RespawnTopologyRestoreResolved {
                    agent_identity,
                    result: RespawnTopologyRestoreResultKind::TopologyRestoreFailed,
                    failed_peer_ids,
                } if *agent_identity == identity && failed_peer_ids == &expected_failed_peer_ids
            )
        }));
    }

    /// Dogma row R044: the trust-install-before-authorization-terminality
    /// window is a machine-owned obligation. Record opens it, Resolve (on
    /// confirmed-accept terminality) and Rollback (after a failure path
    /// removed the installed trust) close it; all three are idempotent set
    /// operations so nested authorize-then-bind windows compose.
    #[test]
    fn pending_recipient_trust_obligation_lifecycle() {
        let mut authority = MobMachineAuthority::new();
        let peer_id = PeerId::from("peer-r044");
        assert!(authority.state().pending_recipient_trust.is_empty());

        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RecordPendingRecipientTrust {
                peer_id: peer_id.clone(),
            },
        )
        .expect("record pending recipient trust");
        assert!(
            authority.state().pending_recipient_trust.contains(&peer_id),
            "recorded obligation must be visible in machine state"
        );

        // Re-recording the same peer is idempotent (nested windows).
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RecordPendingRecipientTrust {
                peer_id: peer_id.clone(),
            },
        )
        .expect("re-record pending recipient trust");
        assert_eq!(authority.state().pending_recipient_trust.len(), 1);

        // Success terminality closes the window.
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ResolvePendingRecipientTrust {
                peer_id: peer_id.clone(),
            },
        )
        .expect("resolve pending recipient trust");
        assert!(
            authority.state().pending_recipient_trust.is_empty(),
            "obligation must be empty after success terminality"
        );

        // Failure terminality (after the shell untrusted) closes the window.
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RecordPendingRecipientTrust {
                peer_id: peer_id.clone(),
            },
        )
        .expect("record pending recipient trust before failure");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RollbackPendingRecipientTrust {
                peer_id: peer_id.clone(),
            },
        )
        .expect("rollback pending recipient trust");
        assert!(
            authority.state().pending_recipient_trust.is_empty(),
            "obligation must be empty after failure terminality"
        );

        // Closing an absent obligation stays a no-op.
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RollbackPendingRecipientTrust { peer_id },
        )
        .expect("rollback of an absent obligation is a no-op");
        assert!(authority.state().pending_recipient_trust.is_empty());
    }

    fn placed_cleanup_obligation(
        identity: &AgentIdentity,
        spawn_id: &PlacedSpawnId,
        expected_phase: PlacedSpawnCarrierExpectedPhase,
    ) -> PlacedCarrierCleanupObligation {
        PlacedCarrierCleanupObligation {
            agent_identity: identity.clone(),
            spawn_id: spawn_id.clone(),
            generation: Generation(0),
            fence_token: FenceToken(41),
            provision_operation_id: format!("operation-{}", spawn_id.0),
            operation_owner_session_id: SessionId("owner-session".to_string()),
            expected_phase,
        }
    }

    fn authorize_remote_placed_spawn(
        authority: &mut MobMachineAuthority,
        identity: &AgentIdentity,
        host: &HostId,
        spec_digest: &str,
    ) {
        if !authority.state().mob_hosts.contains(host) {
            authority
                .apply_signal(MobMachineSignal::RecoverHostBinding {
                    host_id: host.clone(),
                    pubkey: PeerSigningKey([8; 32]),
                    endpoint: PeerAddress("tcp://placed-host.test:4100".to_string()),
                    epoch: 1,
                    binding_generation: 1,
                    protocol_min: 4,
                    protocol_max: 4,
                    engine_version: "placed-test-engine".to_string(),
                    durable_sessions: true,
                    autonomous_members: true,
                    hard_cancel_member: true,
                    tracked_input_cancel: true,
                    memory_store: true,
                    mcp: true,
                    resolvable_providers: std::collections::BTreeSet::from([
                        "anthropic".to_string()
                    ]),
                    approval_forwarding: false,
                    member_work_orders: false,
                    live_endpoint: None,
                })
                .expect("recover placed-spawn host binding");
        }
        authority
            .apply_signal(MobMachineSignal::RecoverOwnerBridgeSession {
                bridge_session_id: SessionId("owner-session".to_string()),
                destroy_on_owner_archive: false,
                implicit_delegation_mob: false,
            })
            .expect("recover placed-spawn owner session");
        MobMachineMutator::apply(
            authority,
            MobMachineInput::AuthorizeSpawnProfile {
                agent_identity: identity.clone(),
                profile_name: "worker".to_string(),
                model: "test-model".to_string(),
                profile_material_digest: "profile-digest".to_string(),
                tool_config_digest: "tool-digest".to_string(),
                skills_digest: "skills-digest".to_string(),
                provider_params_digest: None,
                output_schema_digest: None,
                external_addressable: true,
                resolved_spec_digest: Some(spec_digest.to_string()),
            },
        )
        .expect("authorize placed-spawn profile");
    }

    fn begin_remote_placed_spawn(
        identity: &AgentIdentity,
        host: &HostId,
        spawn_id: &PlacedSpawnId,
    ) -> MobMachineInput {
        begin_remote_placed_spawn_at(identity, host, spawn_id, 0)
    }

    fn begin_remote_placed_spawn_at(
        identity: &AgentIdentity,
        host: &HostId,
        spawn_id: &PlacedSpawnId,
        generation: u64,
    ) -> MobMachineInput {
        MobMachineInput::BeginSpawnExec {
            agent_identity: identity.clone(),
            agent_runtime_id: AgentRuntimeId(format!("{}:{generation}", identity.0)),
            fence_token: FenceToken(42),
            generation: Generation(generation),
            profile_material_digest: "profile-digest".to_string(),
            external_addressable: true,
            runtime_mode: SpawnPolicyRuntimeMode::TurnDriven,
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
            placed_spawn_id: Some(spawn_id.clone()),
            placed_provision_operation_id: Some(format!("operation-{}", spawn_id.0)),
            placed_operation_owner_session_id: Some(SessionId("owner-session".to_string())),
            effective_profile_override_present: true,
            effective_model_override_present: true,
            entry_custody: false,
            created_custody: false,
            member_work_orders_required: false,
        }
    }

    #[test]
    fn pending_placed_recovery_is_cleanup_only_and_blocks_successor_until_exact_resolution() {
        let identity = AgentIdentity::from("pending-placed-worker");
        let pending_spawn_id = PlacedSpawnId("pending-spawn-id".to_string());
        let successor_spawn_id = PlacedSpawnId("successor-spawn-id".to_string());
        let host = HostId("placed-host".to_string());
        let obligation = placed_cleanup_obligation(
            &identity,
            &pending_spawn_id,
            PlacedSpawnCarrierExpectedPhase::Pending,
        );
        let mut authority = MobMachineAuthority::new();
        authority
            .apply_signal(MobMachineSignal::RecoverOwnerBridgeSession {
                bridge_session_id: SessionId("owner-session".to_string()),
                destroy_on_owner_archive: false,
                implicit_delegation_mob: false,
            })
            .expect("recover owner before Pending carrier");
        authority
            .apply_signal(MobMachineSignal::RecoverHostBinding {
                host_id: host.clone(),
                pubkey: PeerSigningKey([8; 32]),
                endpoint: PeerAddress("tcp://placed-host.test:4100".to_string()),
                epoch: 1,
                binding_generation: 1,
                protocol_min: 4,
                protocol_max: 4,
                engine_version: "placed-test-engine".to_string(),
                durable_sessions: true,
                autonomous_members: true,
                hard_cancel_member: true,
                tracked_input_cancel: true,
                memory_store: true,
                mcp: true,
                resolvable_providers: std::collections::BTreeSet::from(["anthropic".to_string()]),
                approval_forwarding: false,
                member_work_orders: false,
                live_endpoint: None,
            })
            .expect("recover host before Pending carrier");

        let recovery = authority
            .apply_signal(MobMachineSignal::RecoverPendingPlacedSpawn {
                spawn_id: pending_spawn_id.clone(),
                agent_identity: identity.clone(),
                generation: Generation(0),
                fence_token: FenceToken(41),
                host_id: host.clone(),
                host_binding_generation: 1,
                spec_digest: "spec-digest".to_string(),
                runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                provision_operation_id: format!("operation-{}", pending_spawn_id.0),
                operation_owner_session_id: SessionId("owner-session".to_string()),
            })
            .expect("recover pending placed carrier");
        assert!(recovery.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::PlacedCarrierCleanupRequested { obligation: emitted }
                if emitted == &obligation
        )));
        assert_eq!(
            authority.state().pending_placed_spawn_ids.get(&identity),
            Some(&pending_spawn_id)
        );
        assert!(
            authority
                .state()
                .pending_autonomous_placed_spawns
                .contains(&identity),
            "recovery must retain the pending autonomous capability contract"
        );
        assert!(
            !authority
                .state()
                .identity_to_runtime
                .contains_key(&identity)
                && authority.state().live_runtime_ids.is_empty(),
            "a Pending carrier must not manufacture roster membership"
        );
        assert!(
            authority
                .state()
                .pending_placed_carrier_cleanup
                .contains(&obligation)
        );

        authorize_remote_placed_spawn(&mut authority, &identity, &host, "spec-digest");
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                begin_remote_placed_spawn(&identity, &host, &successor_spawn_id),
            )
            .is_err(),
            "a successor attempt must remain blocked while the exact carrier cleanup is open"
        );

        let authorized = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::AuthorizePlacedCarrierCleanup {
                obligation: obligation.clone(),
            },
        )
        .expect("authorize exact pending carrier deletion");
        assert!(authorized.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::PlacedCarrierCleanupAuthorized { obligation: emitted }
                if emitted == &obligation
        )));
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ResolvePlacedCarrierCleanup {
                obligation: obligation.clone(),
            },
        )
        .expect("resolve exact pending carrier deletion");
        assert!(
            !authority
                .state()
                .pending_placed_carrier_cleanup
                .contains(&obligation)
                && !authority
                    .state()
                    .pending_placed_spawn_ids
                    .contains_key(&identity)
                && !authority
                    .state()
                    .pending_autonomous_placed_spawns
                    .contains(&identity)
        );

        let successor = MobMachineMutator::apply(
            &mut authority,
            begin_remote_placed_spawn(&identity, &host, &successor_spawn_id),
        )
        .expect("successor attempt may open only after exact cleanup resolution");
        assert!(successor.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::PersistPendingPlacedSpawn {
                spawn_id,
                effective_profile_override_present,
                effective_model_override_present,
                ..
            } if spawn_id == &successor_spawn_id
                && *effective_profile_override_present
                && *effective_model_override_present
        )));
    }

    /// Authority with one committed placed member on a bound host and one
    /// external edge from it, for the external route ledger rows.
    fn placed_member_with_external_edge() -> (MobMachineAuthority, HostId, ExternalPeerEdge) {
        let identity = AgentIdentity::from("placed-ext-worker");
        let host = HostId("placed-ext-host".to_string());
        let mut authority = MobMachineAuthority::new();
        authority
            .apply_signal(MobMachineSignal::RecoverOwnerBridgeSession {
                bridge_session_id: SessionId("owner-session".to_string()),
                destroy_on_owner_archive: false,
                implicit_delegation_mob: false,
            })
            .expect("recover owner");
        authority
            .apply_signal(MobMachineSignal::RecoverHostBinding {
                host_id: host.clone(),
                pubkey: PeerSigningKey([8; 32]),
                endpoint: PeerAddress("tcp://placed-ext-host.test:4100".to_string()),
                epoch: 1,
                binding_generation: 1,
                protocol_min: 4,
                protocol_max: 4,
                engine_version: "placed-test-engine".to_string(),
                durable_sessions: true,
                autonomous_members: true,
                hard_cancel_member: true,
                tracked_input_cancel: true,
                memory_store: true,
                mcp: true,
                resolvable_providers: std::collections::BTreeSet::from(["anthropic".to_string()]),
                approval_forwarding: false,
                member_work_orders: false,
                live_endpoint: None,
            })
            .expect("recover bound host");
        authority
            .apply_signal(MobMachineSignal::RecoverCommittedPlacedSpawn {
                spawn_id: PlacedSpawnId("placed-ext-spawn".to_string()),
                agent_identity: identity.clone(),
                agent_runtime_id: AgentRuntimeId("placed-ext-worker:0".to_string()),
                generation: Generation(0),
                fence_token: FenceToken(7),
                host_id: host.clone(),
                host_binding_generation: 1,
                member_session_id: SessionId("placed-ext-session".to_string()),
                member_peer_endpoint: MemberPeerEndpoint::new(
                    PeerName("mob/worker/placed-ext-worker".to_string()),
                    PeerId("placed-ext-peer".to_string()),
                    PeerAddress("tcp://placed-ext-member.test:4200".to_string()),
                    PeerSigningKey([3; 32]),
                ),
                profile_name: "worker".to_string(),
                runtime_mode: SpawnPolicyRuntimeMode::TurnDriven,
                external_addressable: true,
                provision_operation_id: "placed-ext-operation".to_string(),
                operation_owner_session_id: SessionId("owner-session".to_string()),
                member_work_orders: false,
            })
            .expect("recover committed placed member");
        let edge = external_peer_edge_for_test("placed-ext-worker", "remote-peer");
        authority
            .apply_signal(MobMachineSignal::RecoverExternalPeerWiring {
                key: ExternalPeerKey::new(edge.local.clone(), edge.endpoint.name.clone()),
                edge: edge.clone(),
            })
            .expect("recover the external edge");
        (authority, host, edge)
    }

    fn external_obligation(
        edge: &ExternalPeerEdge,
        host: &HostId,
        kind: RouteObligationKind,
    ) -> ExternalRouteObligation {
        ExternalRouteObligation {
            edge: edge.clone(),
            host: host.clone(),
            kind,
        }
    }

    #[test]
    fn external_route_install_is_recorded_for_a_placed_members_edge() {
        let (mut authority, host, edge) = placed_member_with_external_edge();
        let obligation = external_obligation(&edge, &host, RouteObligationKind::Install);
        let transition = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RecordExternalRouteInstall {
                obligation: obligation.clone(),
            },
        )
        .expect("record the external route install");
        assert!(transition.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::ExternalRouteInstallRequested { obligation: requested }
                if requested == &obligation
        )));
        assert!(
            authority
                .state()
                .pending_external_route_installs
                .contains(&obligation)
        );

        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ResolveExternalRouteInstall {
                obligation: obligation.clone(),
            },
        )
        .expect("resolve the install");
        assert!(authority.state().pending_external_route_installs.is_empty());
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RollbackExternalRouteInstall { obligation },
        )
        .expect("rollback of an absent install is idempotent");
    }

    #[test]
    fn external_route_install_refuses_remove_unwired_and_unplaced_obligations() {
        let (mut authority, host, edge) = placed_member_with_external_edge();
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::RecordExternalRouteInstall {
                    obligation: external_obligation(&edge, &host, RouteObligationKind::Remove),
                },
            )
            .is_err(),
            "the ledger accepts Install obligations only"
        );
        let unwired = external_peer_edge_for_test("placed-ext-worker", "never-wired");
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::RecordExternalRouteInstall {
                    obligation: external_obligation(&unwired, &host, RouteObligationKind::Install),
                },
            )
            .is_err(),
            "an edge that is not wired has no route"
        );
        let other_host = HostId("some-other-host".to_string());
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::RecordExternalRouteInstall {
                    obligation: external_obligation(
                        &edge,
                        &other_host,
                        RouteObligationKind::Install
                    ),
                },
            )
            .is_err(),
            "the route lives on the host the local member is placed on"
        );
        assert!(authority.state().pending_external_route_installs.is_empty());
    }

    #[test]
    fn external_route_removal_is_synchronous_authority_outside_the_ledger() {
        let (mut authority, host, edge) = placed_member_with_external_edge();
        let removal = external_obligation(&edge, &host, RouteObligationKind::Remove);
        let transition = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::AuthorizeExternalRouteRemovalBeforeUnwire {
                obligation: removal.clone(),
            },
        )
        .expect("authorize the removal while the edge is wired");
        assert!(transition.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::ExternalRouteInstallRequested { obligation: requested }
                if requested == &removal
        )));
        assert!(
            authority.state().pending_external_route_installs.is_empty(),
            "a removal never enters the pending ledger"
        );
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::AuthorizeExternalRouteRemovalBeforeUnwire {
                    obligation: external_obligation(&edge, &host, RouteObligationKind::Install),
                },
            )
            .is_err(),
            "pre-unwire authority is for Remove obligations only"
        );
    }

    #[test]
    fn committed_placed_recovery_restores_exact_roster_and_routing_facts() {
        let identity = AgentIdentity::from("committed-placed-worker");
        let runtime_id = AgentRuntimeId("committed-placed-worker:0".to_string());
        let spawn_id = PlacedSpawnId("committed-spawn-id".to_string());
        let host = HostId("placed-host".to_string());
        let session_id = SessionId("member-session".to_string());
        let endpoint = MemberPeerEndpoint::new(
            PeerName("mob/worker/committed-placed-worker".to_string()),
            PeerId("peer-id".to_string()),
            PeerAddress("tcp://placed-member.test:4200".to_string()),
            PeerSigningKey([3; 32]),
        );
        let recovery_signal = || MobMachineSignal::RecoverCommittedPlacedSpawn {
            spawn_id: spawn_id.clone(),
            agent_identity: identity.clone(),
            agent_runtime_id: runtime_id.clone(),
            generation: Generation(0),
            fence_token: FenceToken(51),
            host_id: host.clone(),
            host_binding_generation: 1,
            member_session_id: session_id.clone(),
            member_peer_endpoint: endpoint.clone(),
            profile_name: "worker".to_string(),
            runtime_mode: SpawnPolicyRuntimeMode::TurnDriven,
            external_addressable: true,
            provision_operation_id: "committed-operation-id".to_string(),
            operation_owner_session_id: SessionId("owner-session".to_string()),
            member_work_orders: false,
        };
        assert!(
            MobMachineAuthority::new()
                .apply_signal(recovery_signal())
                .is_err(),
            "committed placed recovery must fail closed before owner authority is restored"
        );
        let mut authority = MobMachineAuthority::new();
        authority
            .apply_signal(MobMachineSignal::RecoverOwnerBridgeSession {
                bridge_session_id: SessionId("owner-session".to_string()),
                destroy_on_owner_archive: false,
                implicit_delegation_mob: false,
            })
            .expect("recover owner before committed placed carrier");
        assert!(
            authority.apply_signal(recovery_signal()).is_err(),
            "committed placed recovery must reject an absent or unbound carrier host"
        );
        authority
            .apply_signal(MobMachineSignal::RecoverHostBinding {
                host_id: host.clone(),
                pubkey: PeerSigningKey([8; 32]),
                endpoint: PeerAddress("tcp://placed-host.test:4100".to_string()),
                epoch: 1,
                binding_generation: 1,
                protocol_min: 4,
                protocol_max: 4,
                engine_version: "placed-test-engine".to_string(),
                durable_sessions: true,
                autonomous_members: true,
                hard_cancel_member: true,
                tracked_input_cancel: true,
                memory_store: true,
                mcp: true,
                resolvable_providers: std::collections::BTreeSet::from(["anthropic".to_string()]),
                approval_forwarding: false,
                member_work_orders: false,
                live_endpoint: None,
            })
            .expect("recover bound host before committed placed carrier");

        authority
            .apply_signal(recovery_signal())
            .expect("recover committed placed carrier");

        let state = authority.state();
        assert_eq!(state.identity_to_runtime.get(&identity), Some(&runtime_id));
        assert!(state.live_runtime_ids.contains(&runtime_id));
        assert!(
            state
                .externally_addressable_runtime_ids
                .contains(&runtime_id)
        );
        assert_eq!(
            state.runtime_fence_tokens.get(&runtime_id),
            Some(&FenceToken(51))
        );
        assert_eq!(
            state.identity_runtime_generations.get(&identity),
            Some(&Generation(0))
        );
        assert_eq!(
            state.member_session_bindings.get(&identity),
            Some(&session_id)
        );
        assert_eq!(state.member_peer_endpoints.get(&identity), Some(&endpoint));
        assert_eq!(state.member_placement.get(&identity), Some(&host));
        assert_eq!(
            state.current_placed_spawn_ids.get(&identity),
            Some(&spawn_id)
        );
        assert!(!state.pending_placed_spawn_ids.contains_key(&identity));
    }

    #[test]
    fn committed_placed_recovery_rejects_peer_ids_owned_by_members_or_hosts() {
        let host = HostId("placed-host".to_string());
        let owner = SessionId("owner-session".to_string());
        let shared_endpoint = MemberPeerEndpoint::new(
            PeerName("mob/worker/shared-peer".to_string()),
            PeerId("shared-peer-id".to_string()),
            PeerAddress("tcp://placed-member.test:4200".to_string()),
            PeerSigningKey([3; 32]),
        );
        let mut authority = MobMachineAuthority::new();
        authority
            .apply_signal(MobMachineSignal::RecoverOwnerBridgeSession {
                bridge_session_id: owner.clone(),
                destroy_on_owner_archive: false,
                implicit_delegation_mob: false,
            })
            .expect("recover owner");
        authority
            .apply_signal(MobMachineSignal::RecoverHostBinding {
                host_id: host.clone(),
                pubkey: PeerSigningKey([8; 32]),
                endpoint: PeerAddress("tcp://placed-host.test:4100".to_string()),
                epoch: 1,
                binding_generation: 1,
                protocol_min: 4,
                protocol_max: 4,
                engine_version: "placed-test-engine".to_string(),
                durable_sessions: true,
                autonomous_members: true,
                hard_cancel_member: true,
                tracked_input_cancel: true,
                memory_store: true,
                mcp: true,
                resolvable_providers: std::collections::BTreeSet::from(["anthropic".to_string()]),
                approval_forwarding: false,
                member_work_orders: false,
                live_endpoint: None,
            })
            .expect("recover host");

        let recovery = |name: &str, fence: u64| {
            let identity = AgentIdentity::from(name);
            MobMachineSignal::RecoverCommittedPlacedSpawn {
                spawn_id: PlacedSpawnId(format!("spawn-{name}")),
                agent_identity: identity.clone(),
                agent_runtime_id: AgentRuntimeId(format!("{name}:0")),
                generation: Generation(0),
                fence_token: FenceToken(fence),
                host_id: host.clone(),
                host_binding_generation: 1,
                member_session_id: SessionId(format!("session-{name}")),
                member_peer_endpoint: shared_endpoint.clone(),
                profile_name: "worker".to_string(),
                runtime_mode: SpawnPolicyRuntimeMode::TurnDriven,
                external_addressable: true,
                provision_operation_id: format!("operation-{name}"),
                operation_owner_session_id: owner.clone(),
                member_work_orders: false,
            }
        };
        let first = AgentIdentity::from("placed-first");
        let second = AgentIdentity::from("placed-second");
        authority
            .apply_signal(recovery("placed-first", 61))
            .expect("first endpoint owner recovers");
        assert!(
            authority
                .apply_signal(recovery("placed-second", 62))
                .is_err(),
            "the same live peer id must not route a second placed identity"
        );
        assert_eq!(
            authority.state().member_peer_endpoints.get(&first),
            Some(&shared_endpoint)
        );
        assert!(!authority.state().identity_to_runtime.contains_key(&second));

        let host_collision_identity = AgentIdentity::from("placed-host-collision");
        let mut host_collision_endpoint = shared_endpoint.clone();
        host_collision_endpoint.peer_id = PeerId(host.0.clone());
        assert!(
            authority
                .apply_signal(MobMachineSignal::RecoverCommittedPlacedSpawn {
                    spawn_id: PlacedSpawnId("spawn-host-collision".to_string()),
                    agent_identity: host_collision_identity.clone(),
                    agent_runtime_id: AgentRuntimeId("placed-host-collision:0".to_string()),
                    generation: Generation(0),
                    fence_token: FenceToken(63),
                    host_id: host.clone(),
                    host_binding_generation: 1,
                    member_session_id: SessionId("session-host-collision".to_string()),
                    member_peer_endpoint: host_collision_endpoint,
                    profile_name: "worker".to_string(),
                    runtime_mode: SpawnPolicyRuntimeMode::TurnDriven,
                    external_addressable: true,
                    provision_operation_id: "operation-host-collision".to_string(),
                    operation_owner_session_id: owner,
                    member_work_orders: false,
                })
                .is_err(),
            "a member ACK must not claim a bound host's peer id"
        );
        assert!(
            !authority
                .state()
                .identity_to_runtime
                .contains_key(&host_collision_identity)
        );
    }

    #[test]
    fn placed_cleanup_obligation_blocks_destroy_until_authorized_resolution() {
        let identity = AgentIdentity::from("cleanup-blocks-destroy");
        let spawn_id = PlacedSpawnId("cleanup-spawn-id".to_string());
        let obligation = placed_cleanup_obligation(
            &identity,
            &spawn_id,
            PlacedSpawnCarrierExpectedPhase::Committed,
        );
        let mut authority = MobMachineAuthority::new();
        authority
            .apply_signal(MobMachineSignal::RecoverOwnerBridgeSession {
                bridge_session_id: obligation.operation_owner_session_id.clone(),
                destroy_on_owner_archive: false,
                implicit_delegation_mob: false,
            })
            .expect("recover cleanup operation owner");
        authority
            .apply_signal(MobMachineSignal::RecoverPlacedCarrierCleanup {
                obligation: obligation.clone(),
            })
            .expect("recover exact cleanup obligation");

        begin_completion_lifecycle_quiesce(
            &mut authority,
            PlacedCompletionLifecycleIntentKind::Destroy,
        );

        assert!(
            authority
                .apply_signal(MobMachineSignal::DestroyMob {
                    session_id: SessionId("destroy-session".to_string()),
                })
                .is_err(),
            "destroy must fail while a carrier cleanup obligation remains"
        );
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::AuthorizePlacedCarrierCleanup {
                obligation: obligation.clone(),
            },
        )
        .expect("authorize exact committed carrier deletion");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ResolvePlacedCarrierCleanup { obligation },
        )
        .expect("resolve exact committed carrier deletion");
        authority
            .apply_signal(MobMachineSignal::DestroyMob {
                session_id: SessionId("destroy-session".to_string()),
            })
            .expect("destroy may commit after exact carrier cleanup resolves");
    }

    fn seed_preserving_retirement_with_topology() -> (
        MobMachineAuthority,
        AgentIdentity,
        AgentRuntimeId,
        FenceToken,
        SessionId,
        WiringEdge,
        ExternalPeerEdge,
        ExternalPeerKey,
    ) {
        let mut authority = MobMachineAuthority::new();
        let retiring = AgentIdentity::from("abandoning-member");
        let peer = AgentIdentity::from("surviving-peer");
        let retiring_runtime = AgentRuntimeId::from("abandoning-member:0");
        let peer_runtime = AgentRuntimeId::from("surviving-peer:0");
        let fence_token = FenceToken(7);
        let session_id = seed_live_member(&mut authority, &retiring, &retiring_runtime);
        seed_live_member(&mut authority, &peer, &peer_runtime);
        register_test_member_peer(&mut authority, &retiring, "abandoning-member", [21; 32]);
        register_test_member_peer(&mut authority, &peer, "surviving-peer", [22; 32]);

        let member_edge = WiringEdge::new(retiring.clone(), peer);
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::WireMembersWithTrust {
                a_identity: member_edge.a.clone(),
                b_identity: member_edge.b.clone(),
                edge: member_edge.clone(),
            },
        )
        .expect("wire retained member edge");
        let external_edge = external_peer_edge_for_test(retiring.0.as_str(), "external-peer");
        let external_key = ExternalPeerKey::new(
            external_edge.local.clone(),
            external_edge.endpoint.name.clone(),
        );
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::WireExternalPeer {
                key: external_key.clone(),
                edge: external_edge.clone(),
            },
        )
        .expect("wire retained external edge");

        authority
            .apply_signal(MobMachineSignal::RetireMember {
                agent_identity: retiring.clone(),
                agent_runtime_id: retiring_runtime.clone(),
                fence_token,
                session_id: Some(session_id.clone()),
            })
            .expect("admit retiring member");
        authority
            .apply_signal(
                MobMachineSignal::ObserveRespawnTopologyPreservationStarted {
                    agent_identity: retiring.clone(),
                    agent_runtime_id: retiring_runtime.clone(),
                    fence_token,
                    generation: Generation(0),
                },
            )
            .expect("record exact topology preservation start");

        (
            authority,
            retiring,
            retiring_runtime,
            fence_token,
            session_id,
            member_edge,
            external_edge,
            external_key,
        )
    }

    #[test]
    fn respawn_topology_abandonment_paths_prune_atomically_with_epoch_parity() {
        let (
            base,
            identity,
            runtime_id,
            fence_token,
            session_id,
            member_edge,
            external_edge,
            external_key,
        ) = seed_preserving_retirement_with_topology();
        let preservation_epoch = base.state().topology_epoch;
        assert!(base.state().pending_respawn_topology.contains(&identity));
        assert!(base.state().wiring_edges.contains(&member_edge));
        assert!(base.state().external_peer_edges.contains(&external_edge));
        assert_eq!(
            base.state().external_peer_edges_by_key.get(&external_key),
            Some(&external_edge)
        );

        let abandonment_signal = || MobMachineSignal::ObserveRespawnTopologyAbandoned {
            agent_identity: identity.clone(),
            agent_runtime_id: runtime_id.clone(),
            fence_token,
            generation: Generation(0),
        };

        // If abandonment is recorded while the old runtime is still retiring,
        // graph authority must remain intact for physical trust cleanup. The
        // following ordinary terminal is the single pruning transition.
        let mut preterminal = MobMachineAuthority::recover_from_state(base.state().clone())
            .expect("fork preterminal abandonment authority");
        let preterminal_marker = preterminal
            .apply_signal(abandonment_signal())
            .expect("record preterminal abandonment");
        assert!(preterminal.state().wiring_edges.contains(&member_edge));
        assert!(
            preterminal
                .state()
                .external_peer_edges
                .contains(&external_edge)
        );
        assert_eq!(
            preterminal
                .state()
                .external_peer_edges_by_key
                .get(&external_key),
            Some(&external_edge)
        );
        assert_eq!(preterminal.state().topology_epoch, preservation_epoch);
        assert!(preterminal_marker.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::AppendLifecycleJournal {
                kind: MobLifecycleJournalKind::RespawnTopologyAbandoned,
                ..
            }
        )));
        assert!(
            !preterminal_marker
                .effects()
                .iter()
                .any(|effect| matches!(effect, MobMachineEffect::WiringGraphChanged { .. }))
        );
        let duplicate_preterminal = preterminal
            .apply_signal(abandonment_signal())
            .expect("duplicate preterminal abandonment is idempotent");
        assert!(duplicate_preterminal.effects().is_empty());
        assert_eq!(preterminal.state().topology_epoch, preservation_epoch);

        preterminal
            .apply_signal(MobMachineSignal::ObserveRuntimeRetired {
                agent_runtime_id: runtime_id.clone(),
                fence_token,
            })
            .expect("retire old runtime after abandonment");
        let ordinary_terminal = preterminal
            .apply_signal(MobMachineSignal::ObserveMemberRetirementArchived {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id.clone(),
                fence_token,
                generation: Generation(0),
                session_id: Some(session_id.clone()),
                disposal: MemberSessionDisposal::Archived,
                preserve_machine_topology: false,
            })
            .expect("ordinary terminal prunes abandoned topology");
        assert!(!preterminal.state().wiring_edges.contains(&member_edge));
        assert!(
            !preterminal
                .state()
                .external_peer_edges
                .contains(&external_edge)
        );
        assert!(
            !preterminal
                .state()
                .external_peer_edges_by_key
                .contains_key(&external_key)
        );
        assert_eq!(preterminal.state().topology_epoch, preservation_epoch + 1);
        assert!(
            ordinary_terminal
                .effects()
                .iter()
                .any(|effect| matches!(effect, MobMachineEffect::WiringGraphChanged { .. }))
        );

        // If retirement reaches terminal first, the marker itself must prune
        // all three graph projections and publish the journal+epoch effects in
        // one accepted transition.
        let mut terminal = MobMachineAuthority::recover_from_state(base.state().clone())
            .expect("fork terminal abandonment authority");
        terminal
            .apply_signal(MobMachineSignal::ObserveRuntimeRetired {
                agent_runtime_id: runtime_id.clone(),
                fence_token,
            })
            .expect("retire old runtime while preserving topology");
        terminal
            .apply_signal(MobMachineSignal::ObserveMemberRetirementArchived {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id.clone(),
                fence_token,
                generation: Generation(0),
                session_id: Some(session_id),
                disposal: MemberSessionDisposal::Archived,
                preserve_machine_topology: true,
            })
            .expect("terminal retirement retains preserved topology");
        assert!(terminal.state().wiring_edges.contains(&member_edge));
        assert!(
            terminal
                .state()
                .external_peer_edges
                .contains(&external_edge)
        );
        assert_eq!(terminal.state().topology_epoch, preservation_epoch);

        let terminal_marker = terminal
            .apply_signal(abandonment_signal())
            .expect("terminal abandonment prunes atomically");
        assert!(!terminal.state().wiring_edges.contains(&member_edge));
        assert!(
            !terminal
                .state()
                .external_peer_edges
                .contains(&external_edge)
        );
        assert!(
            !terminal
                .state()
                .external_peer_edges_by_key
                .contains_key(&external_key)
        );
        assert_eq!(terminal.state().topology_epoch, preservation_epoch + 1);
        assert_eq!(
            terminal.state().topology_epoch,
            preterminal.state().topology_epoch,
            "preterminal and terminal marker orderings must converge to the same epoch"
        );
        assert!(terminal_marker.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::AppendLifecycleJournal {
                kind: MobLifecycleJournalKind::RespawnTopologyAbandoned,
                ..
            }
        )));
        assert!(terminal_marker
            .effects()
            .iter()
            .any(|effect| matches!(effect, MobMachineEffect::WiringGraphChanged { epoch } if *epoch == preservation_epoch + 1)));
        let duplicate_terminal = terminal
            .apply_signal(abandonment_signal())
            .expect("duplicate terminal abandonment is idempotent");
        assert!(duplicate_terminal.effects().is_empty());
        assert_eq!(terminal.state().topology_epoch, preservation_epoch + 1);
    }

    #[test]
    fn respawn_topology_abandonment_is_noop_after_successor_rebind() {
        let (
            mut authority,
            identity,
            runtime_id,
            fence_token,
            session_id,
            member_edge,
            external_edge,
            external_key,
        ) = seed_preserving_retirement_with_topology();
        authority
            .apply_signal(MobMachineSignal::ObserveRuntimeRetired {
                agent_runtime_id: runtime_id.clone(),
                fence_token,
            })
            .expect("retire old runtime while preserving topology");
        authority
            .apply_signal(MobMachineSignal::ObserveMemberRetirementArchived {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id.clone(),
                fence_token,
                generation: Generation(0),
                session_id: Some(session_id),
                disposal: MemberSessionDisposal::Archived,
                preserve_machine_topology: true,
            })
            .expect("terminal retirement retains topology for successor");

        let successor_runtime = AgentRuntimeId::from("abandoning-member:1");
        authority
            .apply_signal(MobMachineSignal::RecoverRosterMember {
                agent_identity: identity.clone(),
                agent_runtime_id: successor_runtime.clone(),
                fence_token: FenceToken(8),
                generation: Generation(1),
                profile_name: "worker".to_string(),
                runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                external_addressable: true,
            })
            .expect("recover exact successor membership");
        let successor_epoch = authority.state().topology_epoch;

        let stale = authority
            .apply_signal(MobMachineSignal::ObserveRespawnTopologyAbandoned {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id,
                fence_token,
                generation: Generation(0),
            })
            .expect("old-generation marker after successor is a no-op");
        assert!(stale.effects().is_empty());
        assert_eq!(authority.state().topology_epoch, successor_epoch);
        assert_eq!(
            authority.state().identity_to_runtime.get(&identity),
            Some(&successor_runtime)
        );
        assert!(authority.state().wiring_edges.contains(&member_edge));
        assert!(
            authority
                .state()
                .external_peer_edges
                .contains(&external_edge)
        );
        assert_eq!(
            authority
                .state()
                .external_peer_edges_by_key
                .get(&external_key),
            Some(&external_edge)
        );
    }

    /// A resume folds a retirement whose abandonment marker exists as a plain
    /// terminal (the respawn hold gone), and the marker's replay then takes
    /// the recovered terminal arm. That arm names the identity's end, as the
    /// live terminal abandonment does, so the resume ends its grants: no
    /// incarnation after the abandoned one holds the name.
    #[test]
    fn a_recovered_abandonment_of_a_terminal_names_the_identitys_end() {
        let (
            mut authority,
            identity,
            runtime_id,
            fence_token,
            session_id,
            _member_edge,
            _external_edge,
            _external_key,
        ) = seed_preserving_retirement_with_topology();
        authority
            .apply_signal(MobMachineSignal::ObserveRuntimeRetired {
                agent_runtime_id: runtime_id.clone(),
                fence_token,
            })
            .expect("retire the old runtime");
        authority
            .apply_signal(MobMachineSignal::ObserveMemberRetirementArchived {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id.clone(),
                fence_token,
                generation: Generation(0),
                session_id: Some(session_id),
                disposal: MemberSessionDisposal::Archived,
                preserve_machine_topology: false,
            })
            .expect("a plain terminal of the preserving retirement");
        assert!(
            !authority
                .state()
                .pending_respawn_topology
                .contains(&identity)
        );

        let recovered = authority
            .apply_signal(MobMachineSignal::ObserveRespawnTopologyAbandoned {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id,
                fence_token,
                generation: Generation(0),
            })
            .expect("the marker's replay");
        assert_eq!(
            authority.state().abandoned_respawn_topology.get(&identity),
            Some(&Generation(0))
        );
        assert!(
            recovered.effects().iter().any(|effect| matches!(
                effect,
                MobMachineEffect::IdentityEnded { agent_identity } if agent_identity == &identity
            )),
            "the recovered abandonment names the identity's end: {:?}",
            recovered.effects()
        );
    }

    /// The name's later life, as a resume replays it: recovered at
    /// generation 1 (fence 8) on its own runtime, then retired by its own
    /// ordinary terminal.
    fn recover_retired_later_life(authority: &mut MobMachineAuthority, identity: &AgentIdentity) {
        let later_runtime = AgentRuntimeId::from("abandoning-member:1");
        authority
            .apply_signal(MobMachineSignal::RecoverRosterMember {
                agent_identity: identity.clone(),
                agent_runtime_id: later_runtime.clone(),
                fence_token: FenceToken(8),
                generation: Generation(1),
                profile_name: "worker".to_string(),
                runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                external_addressable: true,
            })
            .expect("the name's later life");
        authority
            .apply_signal(MobMachineSignal::RecoverRosterMemberRetired {
                agent_identity: identity.clone(),
                agent_runtime_id: later_runtime,
                generation: Generation(1),
                preserve_machine_topology: false,
                preservation_started: false,
                session_archived: true,
                hosted_incarnation: false,
            })
            .expect("the later life retires");
        assert!(
            !authority.state().identity_to_runtime.contains_key(identity),
            "the later life's terminal leaves the name unbound"
        );
        assert_eq!(
            authority.state().identity_runtime_generations.get(identity),
            Some(&Generation(1)),
            "the name's recorded generation is the later life's"
        );
    }

    /// The abandonment of a respawn after the old member's archive, replayed
    /// after the name was spawned again and that later life retired, names
    /// a generation the name has moved past: MobMachine answers it as a
    /// no-op. It records nothing, prunes nothing and ends nothing, since the
    /// abandoned generation's hold and tombstone went with the later spawn,
    /// and the later life ended at its own terminal.
    #[test]
    fn a_terminal_abandonment_replayed_after_a_later_life_retired_is_a_no_op() {
        let (
            mut authority,
            identity,
            runtime_id,
            fence_token,
            session_id,
            _member_edge,
            _external_edge,
            _external_key,
        ) = seed_preserving_retirement_with_topology();
        authority
            .apply_signal(MobMachineSignal::ObserveRuntimeRetired {
                agent_runtime_id: runtime_id.clone(),
                fence_token,
            })
            .expect("retire the old runtime");
        authority
            .apply_signal(MobMachineSignal::ObserveMemberRetirementArchived {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id.clone(),
                fence_token,
                generation: Generation(0),
                session_id: Some(session_id),
                disposal: MemberSessionDisposal::Archived,
                preserve_machine_topology: true,
            })
            .expect("the old member's archive keeps the respawn hold");
        let abandonment_signal = || MobMachineSignal::ObserveRespawnTopologyAbandoned {
            agent_identity: identity.clone(),
            agent_runtime_id: runtime_id.clone(),
            fence_token,
            generation: Generation(0),
        };
        authority
            .apply_signal(abandonment_signal())
            .expect("the live terminal abandonment");
        recover_retired_later_life(&mut authority, &identity);
        let before = authority.state().clone();

        let replayed = authority
            .apply_signal(abandonment_signal())
            .expect("the stale marker's replay is answered");
        assert!(
            replayed.effects().is_empty(),
            "the stale marker ends nothing: {:?}",
            replayed.effects()
        );
        assert_eq!(
            authority.state(),
            &before,
            "the stale marker records nothing"
        );
    }

    /// The abandonment recorded while the old member was still Retiring,
    /// whose retirement then finished as an ordinary terminal, replayed
    /// after the name was spawned again and that later life retired: the
    /// same no-op.
    #[test]
    fn a_retiring_abandonment_replayed_after_a_later_life_retired_is_a_no_op() {
        let (
            mut authority,
            identity,
            runtime_id,
            fence_token,
            session_id,
            _member_edge,
            _external_edge,
            _external_key,
        ) = seed_preserving_retirement_with_topology();
        let abandonment_signal = || MobMachineSignal::ObserveRespawnTopologyAbandoned {
            agent_identity: identity.clone(),
            agent_runtime_id: runtime_id.clone(),
            fence_token,
            generation: Generation(0),
        };
        authority
            .apply_signal(abandonment_signal())
            .expect("the abandonment while the old member is Retiring");
        authority
            .apply_signal(MobMachineSignal::ObserveRuntimeRetired {
                agent_runtime_id: runtime_id.clone(),
                fence_token,
            })
            .expect("retire the old runtime");
        authority
            .apply_signal(MobMachineSignal::ObserveMemberRetirementArchived {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id.clone(),
                fence_token,
                generation: Generation(0),
                session_id: Some(session_id),
                disposal: MemberSessionDisposal::Archived,
                preserve_machine_topology: false,
            })
            .expect("the old member's ordinary terminal");
        recover_retired_later_life(&mut authority, &identity);
        let before = authority.state().clone();

        let replayed = authority
            .apply_signal(abandonment_signal())
            .expect("the stale marker's replay is answered");
        assert!(
            replayed.effects().is_empty(),
            "the stale marker ends nothing: {:?}",
            replayed.effects()
        );
        assert_eq!(
            authority.state(),
            &before,
            "the stale marker records nothing"
        );
    }

    /// A marker for a generation the name never reached (its recorded
    /// generation is below the marker's) is no stale marker: no arm answers
    /// it, and MobMachine refuses it, as before.
    #[test]
    fn an_abandonment_of_a_generation_the_name_never_reached_is_refused() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("abandoning-member");
        let runtime_id = AgentRuntimeId::from("abandoning-member:0");
        authority
            .apply_signal(MobMachineSignal::RecoverRosterMember {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id.clone(),
                fence_token: FenceToken(7),
                generation: Generation(0),
                profile_name: "worker".to_string(),
                runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                external_addressable: true,
            })
            .expect("recover the name's only life");
        authority
            .apply_signal(MobMachineSignal::RecoverRosterMemberRetired {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id,
                generation: Generation(0),
                preserve_machine_topology: false,
                preservation_started: false,
                session_archived: true,
                hosted_incarnation: false,
            })
            .expect("the only life retires");
        let before = authority.state().clone();

        let refused = authority.apply_signal(MobMachineSignal::ObserveRespawnTopologyAbandoned {
            agent_identity: identity,
            agent_runtime_id: AgentRuntimeId::from("abandoning-member:1"),
            fence_token: FenceToken(8),
            generation: Generation(1),
        });
        assert!(
            refused.is_err(),
            "a marker past the name's history is refused: {refused:?}"
        );
        assert_eq!(authority.state(), &before);
    }

    fn seed_autonomous_placed_kickoff()
    -> (MobMachineAuthority, AgentIdentity, PlacedKickoffObligation) {
        let identity = AgentIdentity::from("placed-kickoff-worker");
        let runtime_id = AgentRuntimeId("placed-kickoff-worker:0".to_string());
        let host_id = HostId("placed-kickoff-host".to_string());
        let member_session_id = SessionId("placed-kickoff-session".to_string());
        let owner_session_id = SessionId("placed-kickoff-owner".to_string());
        let objective_id = "00000000-0000-4000-8000-000000000001".to_string();
        let mut authority = MobMachineAuthority::new();
        authority
            .apply_signal(MobMachineSignal::RecoverOwnerBridgeSession {
                bridge_session_id: owner_session_id.clone(),
                destroy_on_owner_archive: false,
                implicit_delegation_mob: false,
            })
            .expect("recover placed kickoff owner");
        authority
            .apply_signal(MobMachineSignal::RecoverHostBinding {
                host_id: host_id.clone(),
                pubkey: PeerSigningKey([8; 32]),
                endpoint: PeerAddress("tcp://placed-kickoff-host.test:4100".to_string()),
                epoch: 1,
                binding_generation: 1,
                protocol_min: 4,
                protocol_max: 4,
                engine_version: "placed-kickoff-test-engine".to_string(),
                durable_sessions: true,
                autonomous_members: true,
                hard_cancel_member: true,
                tracked_input_cancel: true,
                memory_store: true,
                mcp: true,
                resolvable_providers: std::collections::BTreeSet::from(["anthropic".to_string()]),
                approval_forwarding: false,
                member_work_orders: false,
                live_endpoint: None,
            })
            .expect("recover placed kickoff host");
        authority
            .apply_signal(MobMachineSignal::RecoverCommittedPlacedSpawn {
                spawn_id: PlacedSpawnId("placed-kickoff-spawn".to_string()),
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id,
                generation: Generation(0),
                fence_token: FenceToken(51),
                host_id: host_id.clone(),
                host_binding_generation: 1,
                member_session_id: member_session_id.clone(),
                member_peer_endpoint: MemberPeerEndpoint::new(
                    PeerName("mob/worker/placed-kickoff-worker".to_string()),
                    PeerId("placed-kickoff-peer".to_string()),
                    PeerAddress("tcp://placed-kickoff-member.test:4200".to_string()),
                    PeerSigningKey([3; 32]),
                ),
                profile_name: "worker".to_string(),
                runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                external_addressable: true,
                provision_operation_id: "placed-kickoff-operation".to_string(),
                operation_owner_session_id: owner_session_id,
                member_work_orders: false,
            })
            .expect("recover autonomous placed member");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::KickoffMarkPending {
                member_id: identity.clone(),
                objective_id: objective_id.clone(),
            },
        )
        .expect("mark placed kickoff pending");

        let obligation = PlacedKickoffObligation {
            agent_identity: identity.clone(),
            host_id,
            host_binding_generation: 1,
            member_session_id,
            generation: Generation(0),
            fence_token: FenceToken(51),
            input_id: InputId("00000000-0000-4000-8000-000000000002".to_string()),
            objective_id,
        };
        (authority, identity, obligation)
    }

    #[test]
    fn placed_kickoff_start_resolve_and_ack_preserve_exact_custody() {
        let (mut authority, identity, obligation) = seed_autonomous_placed_kickoff();
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::StartPlacedKickoff {
                obligation: obligation.clone(),
            },
        )
        .expect("record placed kickoff before send");
        assert!(
            authority
                .state()
                .pending_placed_kickoff_outcomes
                .contains(&obligation)
        );
        assert!(
            authority
                .state()
                .member_kickoff_starting
                .contains(&identity)
        );
        assert_eq!(
            authority.state().member_kickoff_input_ids.get(&identity),
            Some(&obligation.input_id)
        );
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::KickoffResolveStarted {
                    member_id: identity.clone(),
                },
            )
            .is_err(),
            "ordinary kickoff resolution must not bypass placed custody"
        );

        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ResolvePlacedKickoffStarted {
                obligation: obligation.clone(),
            },
        )
        .expect("resolve exact retained host terminal");
        assert!(authority.state().member_kickoff_started.contains(&identity));
        assert!(
            !authority
                .state()
                .pending_placed_kickoff_outcomes
                .contains(&obligation)
                && authority
                    .state()
                    .resolved_placed_kickoff_outcomes
                    .contains(&obligation)
        );
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::ResolvePlacedKickoffFailed {
                    obligation: obligation.clone(),
                    error: "different terminal".to_string(),
                },
            )
            .is_err(),
            "a different host terminal kind is not a replay"
        );
        let mut forged_residency = obligation.clone();
        forged_residency.host_id = HostId("forged-host".to_string());
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::AcknowledgePlacedKickoffOutcome {
                    obligation: forged_residency,
                },
            )
            .is_err(),
            "ACK must match the retained full residency tuple"
        );

        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::AcknowledgePlacedKickoffOutcome {
                obligation: obligation.clone(),
            },
        )
        .expect("ack exact resolved host outcome");
        assert!(
            !authority
                .state()
                .resolved_placed_kickoff_outcomes
                .contains(&obligation)
        );
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::AcknowledgePlacedKickoffOutcome {
                obligation: obligation.clone(),
            },
        )
        .expect("exact ACK replay is idempotent");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ResolvePlacedKickoffStarted {
                obligation: obligation.clone(),
            },
        )
        .expect("exact host terminal replay remains total after ACK");
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::DisposePlacedKickoffObligation {
                    obligation: obligation.clone(),
                },
            )
            .is_err(),
            "ACK closure cannot be laundered into disposal replay"
        );

        let mut wrong = obligation;
        wrong.input_id = InputId("00000000-0000-4000-8000-000000000003".to_string());
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::AcknowledgePlacedKickoffOutcome { obligation: wrong },
            )
            .is_err(),
            "an absent but differently correlated ACK is not an exact replay"
        );
    }

    #[test]
    fn placed_kickoff_certified_no_effect_rejection_has_no_ack_custody() {
        let (mut authority, identity, obligation) = seed_autonomous_placed_kickoff();
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::StartPlacedKickoff {
                obligation: obligation.clone(),
            },
        )
        .expect("record placed kickoff before send");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RejectPlacedKickoffBeforeAdmission {
                obligation: obligation.clone(),
                error: "host certified no admission".to_string(),
            },
        )
        .expect("terminalize certified no-effect rejection");
        assert!(authority.state().member_kickoff_failed.contains(&identity));
        assert_eq!(
            authority
                .state()
                .member_kickoff_error
                .get(&identity)
                .map(String::as_str),
            Some("host certified no admission")
        );
        assert!(
            authority.state().pending_placed_kickoff_outcomes.is_empty()
                && authority
                    .state()
                    .resolved_placed_kickoff_outcomes
                    .is_empty(),
            "certified no-effect rejection must not enter host ACK custody"
        );
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RejectPlacedKickoffBeforeAdmission {
                obligation: obligation.clone(),
                error: "host certified no admission".to_string(),
            },
        )
        .expect("exact rejection replay is idempotent");
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::RejectPlacedKickoffBeforeAdmission {
                    obligation,
                    error: "different rejection".to_string(),
                },
            )
            .is_err(),
            "replay must match the exact retained failure"
        );
    }

    #[test]
    fn placed_kickoff_cancellation_and_cross_family_aliases_stay_fenced() {
        let (mut authority, identity, obligation) = seed_autonomous_placed_kickoff();
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::StartPlacedKickoff {
                obligation: obligation.clone(),
            },
        )
        .expect("record placed kickoff before send");
        let aliased_flow = RemoteTurnObligation {
            agent_identity: obligation.agent_identity.clone(),
            host_id: obligation.host_id.clone(),
            host_binding_generation: obligation.host_binding_generation,
            member_session_id: obligation.member_session_id.clone(),
            generation: obligation.generation,
            fence_token: obligation.fence_token,
            dispatch_sequence: 1,
            input_id: obligation.input_id.clone(),
            run_id: RunId("placed-kickoff-alias-run".to_string()),
            step_id: StepId("placed-kickoff-alias-step".to_string()),
        };
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::RecordRemoteTurnObligation {
                    obligation: aliased_flow,
                },
            )
            .is_err(),
            "flow and kickoff custody must never share an input correlation"
        );
        begin_completion_lifecycle_quiesce(
            &mut authority,
            PlacedCompletionLifecycleIntentKind::Reset,
        );
        assert!(
            MobMachineMutator::apply(&mut authority, MobMachineInput::AdmitReset).is_err(),
            "the reset's admission must wait for placed kickoff custody to drain"
        );
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::KickoffCancelRequested {
                member_id: identity.clone(),
            },
        )
        .expect("request local cancellation while the host terminal is pending");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RejectPlacedKickoffBeforeAdmission {
                obligation: obligation.clone(),
                error: "late no-effect claim".to_string(),
            },
        )
        .expect("no-effect proof closes custody while preserving cancellation");
        assert!(
            authority
                .state()
                .member_kickoff_cancelled
                .contains(&identity)
        );
        assert!(
            authority.state().pending_placed_kickoff_outcomes.is_empty()
                && authority
                    .state()
                    .resolved_placed_kickoff_outcomes
                    .is_empty()
        );
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RejectPlacedKickoffBeforeAdmission {
                obligation,
                error: "late no-effect claim".to_string(),
            },
        )
        .expect("cancelled no-effect replay is idempotent");
        MobMachineMutator::apply(&mut authority, MobMachineInput::AdmitReset)
            .expect("the reset is admitted after certified no-effect custody closure");
        assert!(
            MobMachineMutator::apply(&mut authority, MobMachineInput::Reset).is_err(),
            "the reset itself commits only once the placed member's retirement emptied the roster"
        );
    }

    #[test]
    fn definition_epoch_advance_requires_idle_running_authority_and_strict_cas() {
        let mut authority = MobMachineAuthority::new();
        let advanced = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::AdvanceDefinitionEpoch {
                expected_epoch: 1,
                next_epoch: 2,
            },
        )
        .expect("idle running authority advances its definition epoch");
        assert_eq!(authority.state().definition_epoch, 2);
        assert!(advanced.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::DefinitionEpochAdvanced {
                previous_epoch: 1,
                epoch: 2,
            }
        )));
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::AdvanceDefinitionEpoch {
                    expected_epoch: 1,
                    next_epoch: 2,
                },
            )
            .is_err(),
            "stale epoch CAS must fail closed"
        );

        let mut busy_state = authority.state().clone();
        busy_state.active_run_count = 1;
        let mut busy =
            MobMachineAuthority::recover_from_state(busy_state).expect("recover busy authority");
        assert!(
            MobMachineMutator::apply(
                &mut busy,
                MobMachineInput::AdvanceDefinitionEpoch {
                    expected_epoch: 2,
                    next_epoch: 3,
                },
            )
            .is_err(),
            "an active flow run must block definition mutation"
        );

        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::BeginPlacedCompletionLifecycleQuiesce {
                intent: PlacedCompletionLifecycleIntentKind::Complete,
            },
        )
        .expect("begin completion");
        MobMachineMutator::apply(&mut authority, MobMachineInput::Complete)
            .expect("complete idle mob");
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::AdvanceDefinitionEpoch {
                    expected_epoch: 2,
                    next_epoch: 3,
                },
            )
            .is_err(),
            "completed lifecycle must block definition mutation"
        );
    }

    /// The fence `runtime_id` holds in `authority`.
    fn live_fence(authority: &MobMachineAuthority, runtime_id: &AgentRuntimeId) -> FenceToken {
        *authority
            .state()
            .runtime_fence_tokens
            .get(runtime_id)
            .expect("the runtime is fenced")
    }

    /// A member runtime destroyed outside the mob's own destroy (a host
    /// destroying one runtime through the runtime control plane) removes only
    /// that runtime, as a runtime retired outside the mob does: the mob stays
    /// Running and its other member stays live. Before the fix this ended
    /// the whole mob Destroyed.
    #[test]
    fn a_member_runtime_destroyed_outside_the_mob_removes_only_that_runtime() {
        let mut authority = MobMachineAuthority::new();
        let destroyed = AgentRuntimeId::from("destroyed-member:0");
        let kept = AgentRuntimeId::from("kept-member:0");
        seed_live_member(
            &mut authority,
            &AgentIdentity::from("destroyed-member"),
            &destroyed,
        );
        seed_live_member(&mut authority, &AgentIdentity::from("kept-member"), &kept);
        let fence_token = live_fence(&authority, &destroyed);

        authority
            .apply_signal(MobMachineSignal::ObserveRuntimeDestroyed {
                agent_runtime_id: destroyed.clone(),
                fence_token,
            })
            .expect("the mob observes the member runtime destroyed outside it");

        assert_eq!(authority.state().lifecycle_phase, MobPhase::Running);
        assert!(!authority.state().destroy_admitted);
        assert!(!authority.state().live_runtime_ids.contains(&destroyed));
        assert!(
            !authority
                .state()
                .runtime_fence_tokens
                .contains_key(&destroyed)
        );
        assert!(authority.state().live_runtime_ids.contains(&kept));
        assert!(authority.state().runtime_fence_tokens.contains_key(&kept));
    }

    /// The same in a Stopped mob: it stays Stopped.
    #[test]
    fn a_member_runtime_destroyed_outside_a_stopped_mob_keeps_it_stopped() {
        let mut authority = MobMachineAuthority::new();
        let destroyed = AgentRuntimeId::from("destroyed-member:0");
        seed_live_member(
            &mut authority,
            &AgentIdentity::from("destroyed-member"),
            &destroyed,
        );
        begin_completion_lifecycle_quiesce(
            &mut authority,
            PlacedCompletionLifecycleIntentKind::Stop,
        );
        MobMachineMutator::apply(&mut authority, MobMachineInput::Stop).expect("stop");
        let fence_token = live_fence(&authority, &destroyed);

        authority
            .apply_signal(MobMachineSignal::ObserveRuntimeDestroyed {
                agent_runtime_id: destroyed.clone(),
                fence_token,
            })
            .expect("the stopped mob observes the member runtime destroyed outside it");

        assert_eq!(authority.state().lifecycle_phase, MobPhase::Stopped);
        assert!(!authority.state().live_runtime_ids.contains(&destroyed));
    }

    /// A member runtime destroyed while the mob's own destroy is admitted
    /// removes only that runtime, as one destroyed outside the mob does: the
    /// mob stays Running with its destroy admitted, its other member stays
    /// live, and only the Destroy input ends the mob.
    #[test]
    fn a_member_runtime_destroyed_during_the_mobs_own_destroy_removes_only_that_runtime() {
        let mut authority = MobMachineAuthority::new();
        let destroyed = AgentRuntimeId::from("destroyed-member:0");
        let other = AgentRuntimeId::from("other-member:0");
        seed_live_member(
            &mut authority,
            &AgentIdentity::from("destroyed-member"),
            &destroyed,
        );
        seed_live_member(&mut authority, &AgentIdentity::from("other-member"), &other);
        begin_completion_lifecycle_quiesce(
            &mut authority,
            PlacedCompletionLifecycleIntentKind::Destroy,
        );
        authority
            .apply_signal(MobMachineSignal::AdmitDestroyCleanup)
            .expect("the mob admits its destroy");
        let fence_token = live_fence(&authority, &destroyed);

        authority
            .apply_signal(MobMachineSignal::ObserveRuntimeDestroyed {
                agent_runtime_id: destroyed.clone(),
                fence_token,
            })
            .expect("the destroying mob observes a member runtime destroyed");

        let state = authority.state();
        assert_eq!(state.lifecycle_phase, MobPhase::Running);
        assert!(state.destroy_admitted);
        assert!(!state.live_runtime_ids.contains(&destroyed));
        assert!(!state.runtime_fence_tokens.contains_key(&destroyed));
        assert!(state.live_runtime_ids.contains(&other));
    }

    /// A member runtime destroyed while the mob's own destroy is admitted but
    /// not finished (an earlier destroy attempt returned incomplete) leaves
    /// every fact the destroy still has to drain: a bound host stays tracked,
    /// so the Destroy input is refused until RevokeHost revokes the host, and
    /// only then ends the mob. Before, the observation ended the mob without
    /// the destroy's drains, and a bound host was never revoked.
    #[test]
    fn a_member_runtime_destroyed_during_an_incomplete_destroy_keeps_the_destroy_and_its_host() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("destroyed-member");
        let destroyed = AgentRuntimeId::from("destroyed-member:0");
        seed_live_member(&mut authority, &identity, &destroyed);
        let host = HostId::from("bound-host");
        authority
            .apply_signal(MobMachineSignal::RecoverHostBinding {
                host_id: host.clone(),
                pubkey: PeerSigningKey([9; 32]),
                endpoint: PeerAddress("tcp://bound-host.test:4100".to_string()),
                epoch: 1,
                binding_generation: 1,
                protocol_min: 4,
                protocol_max: 4,
                engine_version: "bound-host-engine".to_string(),
                durable_sessions: true,
                autonomous_members: true,
                hard_cancel_member: true,
                tracked_input_cancel: true,
                memory_store: true,
                mcp: true,
                resolvable_providers: std::collections::BTreeSet::from(["anthropic".to_string()]),
                approval_forwarding: false,
                member_work_orders: false,
                live_endpoint: None,
            })
            .expect("bind a host");
        begin_completion_lifecycle_quiesce(
            &mut authority,
            PlacedCompletionLifecycleIntentKind::Destroy,
        );
        authority
            .apply_signal(MobMachineSignal::AdmitDestroyCleanup)
            .expect("the mob admits its destroy");
        let fence_token = live_fence(&authority, &destroyed);

        authority
            .apply_signal(MobMachineSignal::ObserveRuntimeDestroyed {
                agent_runtime_id: destroyed.clone(),
                fence_token,
            })
            .expect("the destroying mob observes a member runtime destroyed");

        let state = authority.state();
        assert_eq!(state.lifecycle_phase, MobPhase::Running);
        assert!(state.destroy_admitted);
        assert!(!state.live_runtime_ids.contains(&destroyed));
        assert_eq!(state.identity_to_runtime.get(&identity), Some(&destroyed));
        assert!(state.mob_hosts.contains(&host));
        assert!(
            MobMachineMutator::apply(&mut authority, MobMachineInput::Destroy).is_err(),
            "the Destroy input waits for the bound host's revoke"
        );
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RevokeHost {
                host_id: host.clone(),
                binding_generation: 1,
            },
        )
        .expect("the destroying mob revokes its bound host");
        assert!(authority.state().mob_hosts.is_empty());
    }

    /// The mob's own destroy over a member held for a respawn: the member's
    /// retirement preserves its topology for the respawn (it is Retiring, its
    /// identity still maps to the runtime, and its wiring waits in the
    /// pending respawn topology) when AdmitDestroyCleanup admits the destroy,
    /// and the member's runtime is then destroyed. Only that runtime is
    /// removed: the identity, its binding, its pending respawn topology and
    /// its edges stay for the destroy to drain, the member stays Retiring,
    /// and the generated invariants hold
    /// (pending_respawn_topology_has_no_current_runtime among them).
    #[test]
    fn a_member_runtime_destroyed_during_the_mobs_own_destroy_keeps_a_member_held_for_a_respawn() {
        let (
            mut authority,
            identity,
            runtime_id,
            fence_token,
            session_id,
            member_edge,
            external_edge,
            external_key,
        ) = seed_preserving_retirement_with_topology();
        assert!(
            authority
                .state()
                .pending_respawn_topology
                .contains(&identity)
        );
        begin_completion_lifecycle_quiesce(
            &mut authority,
            PlacedCompletionLifecycleIntentKind::Destroy,
        );
        authority
            .apply_signal(MobMachineSignal::AdmitDestroyCleanup)
            .expect("the mob admits its destroy");

        authority
            .apply_signal(MobMachineSignal::ObserveRuntimeDestroyed {
                agent_runtime_id: runtime_id.clone(),
                fence_token,
            })
            .expect("the destroying mob observes the held member's runtime destroyed");

        let state = authority.state();
        assert_eq!(state.lifecycle_phase, MobPhase::Running);
        assert!(!state.live_runtime_ids.contains(&runtime_id));
        assert!(state.pending_respawn_topology.contains(&identity));
        assert_eq!(state.identity_to_runtime.get(&identity), Some(&runtime_id));
        assert_eq!(
            state.member_session_bindings.get(&identity),
            Some(&session_id)
        );
        assert_eq!(
            state.member_state_markers.get(&runtime_id),
            Some(&MobMemberState::Retiring)
        );
        assert!(state.wiring_edges.contains(&member_edge));
        assert!(state.external_peer_edges.contains(&external_edge));
        assert!(state.external_peer_edges_by_key.contains_key(&external_key));
    }

    /// A member runtime ended outside the mob (retired or destroyed) removes
    /// only that runtime: a run the mob has active keeps its count, so the
    /// mob cannot stop or complete under it. Both observations used to zero
    /// the mob-wide count.
    #[test]
    fn a_member_runtime_ended_outside_the_mob_keeps_the_mobs_active_runs() {
        for destroyed in [false, true] {
            let mut authority = MobMachineAuthority::new();
            let ended = AgentRuntimeId::from("ended-member:0");
            seed_live_member(&mut authority, &AgentIdentity::from("ended-member"), &ended);
            authority
                .apply_signal(MobMachineSignal::CreateRun)
                .expect("the mob starts a run");
            assert_eq!(authority.state().active_run_count, 1);
            let fence_token = live_fence(&authority, &ended);
            let signal = if destroyed {
                MobMachineSignal::ObserveRuntimeDestroyed {
                    agent_runtime_id: ended.clone(),
                    fence_token,
                }
            } else {
                MobMachineSignal::ObserveRuntimeRetired {
                    agent_runtime_id: ended.clone(),
                    fence_token,
                }
            };

            authority
                .apply_signal(signal)
                .expect("the mob observes the member runtime ended outside it");

            assert!(!authority.state().live_runtime_ids.contains(&ended));
            assert_eq!(
                authority.state().active_run_count,
                1,
                "the mob's run stays active (destroyed: {destroyed})"
            );
        }
    }

    /// The mob's destroy admits the retirement of a member whose runtime
    /// ended outside the mob (retired or destroyed by a host) while its
    /// identity is still bound: the member turns Retiring with its retirement
    /// session and its session ingress detach, and no runtime retire is
    /// requested, since no runtime is left to retire. The destroy then
    /// archives it through the Retired archive arm. Before, no admission arm
    /// matched such a member, and every destroy attempt stopped at it.
    #[test]
    fn the_destroy_admits_a_member_whose_runtime_ended_outside_the_mob() {
        for destroyed in [false, true] {
            let mut authority = MobMachineAuthority::new();
            let identity = AgentIdentity::from("ended-member");
            let runtime_id = AgentRuntimeId::from("ended-member:0");
            let session_id = seed_live_member(&mut authority, &identity, &runtime_id);
            let fence_token = live_fence(&authority, &runtime_id);
            let ended = if destroyed {
                MobMachineSignal::ObserveRuntimeDestroyed {
                    agent_runtime_id: runtime_id.clone(),
                    fence_token,
                }
            } else {
                MobMachineSignal::ObserveRuntimeRetired {
                    agent_runtime_id: runtime_id.clone(),
                    fence_token,
                }
            };
            authority
                .apply_signal(ended)
                .expect("the member runtime ends outside the mob");
            begin_completion_lifecycle_quiesce(
                &mut authority,
                PlacedCompletionLifecycleIntentKind::Destroy,
            );
            authority
                .apply_signal(MobMachineSignal::AdmitDestroyCleanup)
                .expect("the mob admits its destroy");

            let admitted = authority
                .apply_signal(MobMachineSignal::AdmitDestroyMemberRetire {
                    mob_id: MobId::from("test-mob"),
                    agent_identity: identity.clone(),
                    agent_runtime_id: runtime_id.clone(),
                    fence_token,
                    generation: Generation(0),
                    session_id: Some(session_id.clone()),
                })
                .unwrap_or_else(|error| {
                    panic!("the destroy admits the member (destroyed: {destroyed}): {error}")
                });
            let state = authority.state();
            assert_eq!(
                state.member_state_markers.get(&runtime_id),
                Some(&MobMemberState::Retiring)
            );
            assert_eq!(
                state.runtime_retire_pending_sessions.get(&runtime_id),
                Some(&session_id)
            );
            assert!(
                state
                    .pending_session_ingress_detach_runtime_ids
                    .contains(&runtime_id)
            );
            assert!(admitted.effects().iter().any(|effect| matches!(
                effect,
                MobMachineEffect::RequestSessionIngressDetachForMobDestroy { .. }
            )));
            assert!(
                !admitted
                    .effects()
                    .iter()
                    .any(|effect| matches!(effect, MobMachineEffect::RequestRuntimeRetire { .. })),
                "no runtime is left to retire"
            );

            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::SessionIngressDetachedForMobDestroy {
                    mob_id: MobId::from("test-mob"),
                    agent_runtime_id: runtime_id.clone(),
                },
            )
            .expect("the destroy closes the member's session ingress detach");
            authority
                .apply_signal(MobMachineSignal::ObserveDestroyMemberRetirementArchived {
                    agent_identity: identity.clone(),
                    agent_runtime_id: runtime_id.clone(),
                    fence_token,
                    generation: Generation(0),
                    session_id: Some(session_id.clone()),
                    disposal: MemberSessionDisposal::Archived,
                })
                .expect("the destroy archives the member");
            assert!(
                !authority
                    .state()
                    .identity_to_runtime
                    .contains_key(&identity)
            );
        }
    }

    /// A member's retirement archive, ordinary or in the mob's destroy, leaves
    /// the mob's active runs: another member's run stays counted, so the Stop
    /// quiesce is refused until the run finishes. Every per-member archive arm
    /// used to reset the mob-wide count.
    #[test]
    fn a_member_retirement_archive_keeps_the_mobs_active_runs() {
        for destroy in [false, true] {
            let mut authority = MobMachineAuthority::new();
            let identity = AgentIdentity::from("retired-member");
            let runtime_id = AgentRuntimeId::from("retired-member:0");
            let session_id = seed_live_member(&mut authority, &identity, &runtime_id);
            seed_live_member(
                &mut authority,
                &AgentIdentity::from("running-member"),
                &AgentRuntimeId::from("running-member:0"),
            );
            authority
                .apply_signal(MobMachineSignal::StartRun)
                .expect("the mob starts a run");
            let fence_token = live_fence(&authority, &runtime_id);
            let archived = if destroy {
                begin_completion_lifecycle_quiesce(
                    &mut authority,
                    PlacedCompletionLifecycleIntentKind::Destroy,
                );
                authority
                    .apply_signal(MobMachineSignal::AdmitDestroyCleanup)
                    .expect("the mob admits its destroy");
                authority
                    .apply_signal(MobMachineSignal::AdmitDestroyMemberRetire {
                        mob_id: MobId::from("test-mob"),
                        agent_identity: identity.clone(),
                        agent_runtime_id: runtime_id.clone(),
                        fence_token,
                        generation: Generation(0),
                        session_id: Some(session_id.clone()),
                    })
                    .expect("the destroy admits the member's retirement");
                MobMachineMutator::apply(
                    &mut authority,
                    MobMachineInput::SessionIngressDetachedForMobDestroy {
                        mob_id: MobId::from("test-mob"),
                        agent_runtime_id: runtime_id.clone(),
                    },
                )
                .expect("the destroy closes the member's session ingress detach");
                MobMachineSignal::ObserveDestroyMemberRetirementArchived {
                    agent_identity: identity.clone(),
                    agent_runtime_id: runtime_id.clone(),
                    fence_token,
                    generation: Generation(0),
                    session_id: Some(session_id.clone()),
                    disposal: MemberSessionDisposal::Archived,
                }
            } else {
                authority
                    .apply_signal(MobMachineSignal::RetireMember {
                        agent_identity: identity.clone(),
                        agent_runtime_id: runtime_id.clone(),
                        fence_token,
                        session_id: Some(session_id.clone()),
                    })
                    .expect("the member's retirement is admitted");
                MobMachineSignal::ObserveMemberRetirementArchived {
                    agent_identity: identity.clone(),
                    agent_runtime_id: runtime_id.clone(),
                    fence_token,
                    generation: Generation(0),
                    session_id: Some(session_id.clone()),
                    disposal: MemberSessionDisposal::Archived,
                    preserve_machine_topology: false,
                }
            };

            authority.apply_signal(archived).unwrap_or_else(|error| {
                panic!("the retirement archives (destroy: {destroy}): {error}")
            });

            assert!(
                !authority
                    .state()
                    .identity_to_runtime
                    .contains_key(&identity)
            );
            assert_eq!(
                authority.state().active_run_count,
                1,
                "the other member's run stays active (destroy: {destroy})"
            );
            if !destroy {
                assert!(
                    MobMachineMutator::apply(
                        &mut authority,
                        MobMachineInput::BeginPlacedCompletionLifecycleQuiesce {
                            intent: PlacedCompletionLifecycleIntentKind::Stop,
                        },
                    )
                    .is_err(),
                    "the Stop waits for the run"
                );
                authority
                    .apply_signal(MobMachineSignal::FinishRun)
                    .expect("the run finishes");
                begin_completion_lifecycle_quiesce(
                    &mut authority,
                    PlacedCompletionLifecycleIntentKind::Stop,
                );
            }
        }
    }

    /// A cancel of one member's work, by a force cancel of the member or by
    /// a cancel of all work of its runtime, leaves the mob's active runs:
    /// another member's run stays counted, so the Stop quiesce is refused
    /// until the run finishes. Both cancel arms used to reset the mob-wide
    /// count.
    #[test]
    fn a_member_force_cancel_keeps_the_mobs_active_runs() {
        a_member_work_cancel_keeps_the_mobs_active_runs(false);
    }

    /// The same for a cancel of all work of one member's runtime.
    #[test]
    fn a_member_cancel_of_all_work_keeps_the_mobs_active_runs() {
        a_member_work_cancel_keeps_the_mobs_active_runs(true);
    }

    fn a_member_work_cancel_keeps_the_mobs_active_runs(cancel_all_work: bool) {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("cancelled-member");
        let runtime_id = AgentRuntimeId::from("cancelled-member:0");
        seed_live_member(&mut authority, &identity, &runtime_id);
        seed_live_member(
            &mut authority,
            &AgentIdentity::from("running-member"),
            &AgentRuntimeId::from("running-member:0"),
        );
        authority
            .apply_signal(MobMachineSignal::StartRun)
            .expect("the mob starts a run");
        let cancel = if cancel_all_work {
            MobMachineInput::CancelAllWork {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id.clone(),
                fence_token: live_fence(&authority, &runtime_id),
            }
        } else {
            MobMachineInput::ForceCancel {
                agent_identity: identity.clone(),
            }
        };

        let cancelled = MobMachineMutator::apply(&mut authority, cancel).unwrap_or_else(|error| {
            panic!(
                "the member's work cancel is admitted (cancel all work: {cancel_all_work}): {error}"
            )
        });

        assert!(
            cancelled
                .effects
                .iter()
                .any(|effect| matches!(effect, MobMachineEffect::FlowTerminalized)),
            "the active cancel arm authorizes the member's interrupt (cancel all work: {cancel_all_work})"
        );
        assert_eq!(
            authority.state().active_run_count,
            1,
            "the other member's run stays active (cancel all work: {cancel_all_work})"
        );
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::BeginPlacedCompletionLifecycleQuiesce {
                    intent: PlacedCompletionLifecycleIntentKind::Stop,
                },
            )
            .is_err(),
            "the Stop waits for the run (cancel all work: {cancel_all_work})"
        );
        authority
            .apply_signal(MobMachineSignal::FinishRun)
            .expect("the run finishes");
        begin_completion_lifecycle_quiesce(
            &mut authority,
            PlacedCompletionLifecycleIntentKind::Stop,
        );
    }

    // -----------------------------------------------------------------
    // Archive-only retirement, destroy beats rotation,
    // Dormant external wiring, the endpoint at a wake's close and
    // the seat's kickoff refusal.
    // -----------------------------------------------------------------

    struct SeatedMember {
        identity: AgentIdentity,
        runtime_id: AgentRuntimeId,
        session_id: SessionId,
        fence_token: FenceToken,
    }

    fn seat_live_member_with_endpoint(
        authority: &mut MobMachineAuthority,
        name: &str,
        key_byte: u8,
    ) -> SeatedMember {
        seat_live_member_with_endpoint_wired(authority, name, key_byte, false)
    }

    /// `seat_live_member_with_endpoint` whose membership commit carries
    /// `definition_wiring_exempt`.
    fn seat_live_member_with_endpoint_wired(
        authority: &mut MobMachineAuthority,
        name: &str,
        key_byte: u8,
        definition_wiring_exempt: bool,
    ) -> SeatedMember {
        let identity = AgentIdentity(name.to_string());
        let runtime_id = AgentRuntimeId(format!("{name}:0"));
        let session_id =
            seed_live_member_wired(authority, &identity, &runtime_id, definition_wiring_exempt);
        register_test_member_peer(authority, &identity, name, [key_byte; 32]);
        let fence_token = live_fence(authority, &runtime_id);
        SeatedMember {
            identity,
            runtime_id,
            session_id,
            fence_token,
        }
    }

    /// A seated member as replay leaves it after a restart: Dormant, with its
    /// endpoint, and with no registration in this process.
    fn dormant_member_authority(name: &str) -> (MobMachineAuthority, SeatedMember) {
        let mut seeded = MobMachineAuthority::new();
        let member = seat_live_member_with_endpoint(&mut seeded, name, 31);
        let authority = MobMachineAuthority::recover_from_state(as_replayed_dormant(
            seeded.state().clone(),
            &member.identity,
            &member.runtime_id,
        ))
        .expect("a replay-shaped Dormant member recovers");
        (authority, member)
    }

    fn routes_runtime_retire(transition: &MobMachineTransition) -> bool {
        transition
            .effects()
            .iter()
            .any(|effect| matches!(effect, MobMachineEffect::RequestRuntimeRetire { .. }))
    }

    fn retire_input(member: &SeatedMember, releasing: Option<SessionId>) -> MobMachineInput {
        MobMachineInput::Retire {
            mob_id: MobId::from("archive-only-mob"),
            agent_runtime_id: member.runtime_id.clone(),
            agent_identity: member.identity.clone(),
            generation: Generation(0),
            releasing,
            session_id: Some(member.session_id.clone()),
        }
    }

    fn retry_runtime_retire(member: &SeatedMember) -> MobMachineInput {
        MobMachineInput::RetryRuntimeRetire {
            agent_identity: member.identity.clone(),
            agent_runtime_id: member.runtime_id.clone(),
        }
    }

    fn close_ingress_detach(authority: &mut MobMachineAuthority, member: &SeatedMember) {
        MobMachineMutator::apply(
            authority,
            MobMachineInput::SessionIngressDetachedForMobDestroy {
                mob_id: MobId::from("archive-only-mob"),
                agent_runtime_id: member.runtime_id.clone(),
            },
        )
        .expect("the retiring member's session ingress detach closes");
    }

    fn archived_signal(member: &SeatedMember) -> MobMachineSignal {
        MobMachineSignal::ObserveMemberRetirementArchived {
            agent_identity: member.identity.clone(),
            agent_runtime_id: member.runtime_id.clone(),
            fence_token: member.fence_token,
            generation: Generation(0),
            session_id: Some(member.session_id.clone()),
            disposal: MemberSessionDisposal::Archived,
            preserve_machine_topology: false,
        }
    }

    /// The reset commits only on an empty roster, and its preflight admits a
    /// mob with members: `AdmitReset` answers the reset's other guards and
    /// changes nothing, `ResetToRunning` is refused while a member holds an
    /// identity, and it commits once the member's retirement ended, as the
    /// reset's retirement batch ends every member's.
    #[test]
    fn the_reset_preflight_admits_a_mob_with_members_and_the_reset_needs_an_empty_roster() {
        let (mut authority, member) = dormant_member_authority("reset-member");
        begin_completion_lifecycle_quiesce(
            &mut authority,
            PlacedCompletionLifecycleIntentKind::Reset,
        );
        let before = authority.state().clone();
        MobMachineMutator::apply(&mut authority, MobMachineInput::AdmitReset)
            .expect("the preflight admits a reset of a mob with members");
        assert_eq!(authority.state(), &before, "the preflight changes nothing");
        assert!(
            MobMachineMutator::apply(&mut authority, MobMachineInput::Reset).is_err(),
            "the reset waits for its retirement batch to empty the roster"
        );
        assert_eq!(
            authority.state(),
            &before,
            "a refused reset changes nothing"
        );

        MobMachineMutator::apply(
            &mut authority,
            retire_input(&member, Some(member.session_id.clone())),
        )
        .expect("the member's retirement is admitted");
        close_ingress_detach(&mut authority, &member);
        authority
            .apply_signal(archived_signal(&member))
            .expect("the member's retirement ends");
        assert!(authority.state().identity_to_runtime.is_empty());
        MobMachineMutator::apply(&mut authority, MobMachineInput::Reset)
            .expect("the reset commits on the empty roster");
        assert_eq!(authority.state().lifecycle_phase, MobPhase::Running);
    }

    /// A mob reset ends every incarnation's retained history, as a restart
    /// after the reset does (the resume replays only the events after the
    /// last reset): it folds each identity's retained generation into the
    /// identity's high-water, so the next incarnation still mints above it,
    /// and drops the retained generation, fence, profile and runtime mode.
    ///
    /// RED (before the reset folds and drops them): the reset keeps the
    /// retired identity's generation, so a fresh life after the reset
    /// follows a pre-reset incarnation only until a restart.
    #[test]
    fn the_reset_folds_retained_generations_into_the_high_water() {
        let (mut authority, member) = dormant_member_authority("reset-fold");
        begin_completion_lifecycle_quiesce(
            &mut authority,
            PlacedCompletionLifecycleIntentKind::Reset,
        );
        MobMachineMutator::apply(
            &mut authority,
            retire_input(&member, Some(member.session_id.clone())),
        )
        .expect("the member's retirement is admitted");
        close_ingress_detach(&mut authority, &member);
        authority
            .apply_signal(archived_signal(&member))
            .expect("the member's retirement ends");
        assert_eq!(
            authority
                .state()
                .identity_runtime_generations
                .get(&member.identity),
            Some(&Generation(0)),
            "the retirement keeps the identity's generation"
        );
        MobMachineMutator::apply(&mut authority, MobMachineInput::Reset)
            .expect("the reset commits on the empty roster");
        let state = authority.state();
        assert!(
            !state
                .identity_runtime_generations
                .contains_key(&member.identity),
            "the reset drops the retained generation, as a restart after it does"
        );
        assert_eq!(
            state.identity_generation_highwater.get(&member.identity),
            Some(&Generation(0)),
            "the reset folds the retained generation into the high-water"
        );
        assert!(
            !state
                .identity_runtime_fence_tokens
                .contains_key(&member.identity)
                && !state.member_profile_names.contains_key(&member.identity)
                && !state.member_runtime_modes.contains_key(&member.identity),
            "the reset drops the rest of the retained history with it"
        );
    }

    fn wake_input(identity: &AgentIdentity) -> MobMachineInput {
        MobMachineInput::WakeMember {
            agent_identity: identity.clone(),
            cause: MemberWakeCause::Operator,
            observed_missing: false,
            input_class: PeerInputClass::Content,
            sender_waking: false,
        }
    }

    /// A Dormant member holds no runtime registration, so its retirement
    /// routes no runtime retire. It is archive-only: the retry refuses to route
    /// one, and the session archive alone terminates the member.
    #[test]
    fn a_dormant_member_retires_archive_only() {
        let (mut authority, member) = dormant_member_authority("dormant-retire");
        let retire = MobMachineMutator::apply(
            &mut authority,
            retire_input(&member, Some(member.session_id.clone())),
        )
        .expect("a Dormant member's retirement is admitted");
        assert!(
            !routes_runtime_retire(&retire),
            "a Dormant member has no registration to retire"
        );
        assert!(
            authority
                .state()
                .runtime_retire_archive_only
                .contains(&member.runtime_id)
        );
        assert!(
            !authority
                .state()
                .member_materialization
                .contains_key(&member.identity)
        );
        assert!(
            MobMachineMutator::apply(&mut authority, retry_runtime_retire(&member)).is_err(),
            "an archive-only retirement never routes a runtime retire"
        );
        close_ingress_detach(&mut authority, &member);
        authority
            .apply_signal(archived_signal(&member))
            .expect("the session archive terminates the archive-only retirement");
        assert!(
            !authority
                .state()
                .identity_to_runtime
                .contains_key(&member.identity)
        );
        assert!(authority.state().runtime_retire_archive_only.is_empty());
    }

    /// A live member's releasing retire unbinds it before its session is
    /// disposed of: the release verdict of its operator-instruction target
    /// names the session the retire moved to its runtime's pending
    /// retirement, and authorizes its release for a host that keeps the
    /// session, since the member's session recorded the mob's snapshot.
    #[test]
    fn a_live_members_releasing_retire_authorizes_its_sessions_release() {
        let mut authority = MobMachineAuthority::new();
        let member = seat_live_member_with_endpoint(&mut authority, "instruction-release", 47);
        authority
            .apply_signal(MobMachineSignal::SetOperatorInstruction {
                slot: "[\"app.example\",\"tone\"]".to_string(),
                revision: 1,
                digest: format!("sha256:{}", "1".repeat(64)),
                body_bytes: 10,
                target_kind: InstructionTargetKind::Mob,
                target_profile: String::new(),
                target_member: None,
            })
            .expect("the write commits");
        authority
            .apply_signal(MobMachineSignal::RecordMemberInstructionTarget {
                agent_identity: member.identity.clone(),
                session_id: member.session_id.clone(),
                generation: 1,
            })
            .expect("the member's session records the snapshot");
        assert_eq!(
            authority
                .state()
                .member_instruction_recorded
                .get(&member.identity),
            Some(&1)
        );
        let retire = MobMachineMutator::apply(
            &mut authority,
            retire_input(&member, Some(member.session_id.clone())),
        )
        .expect("the live member's releasing retire is admitted");
        assert!(
            routes_runtime_retire(&retire),
            "a live member's retire routes its runtime retire"
        );
        assert!(
            !authority
                .state()
                .member_session_bindings
                .contains_key(&member.identity),
            "the releasing retire unbound the member"
        );
        let release = authority
            .apply_signal(MobMachineSignal::ResolveMemberInstructionRelease {
                agent_identity: member.identity.clone(),
                session_id: member.session_id.clone(),
                disposal: MemberSessionDisposal::RuntimeReleasedOnlyHostOwned,
            })
            .expect("the release verdict resolves");
        assert_eq!(
            release.effects(),
            [MobMachineEffect::MemberInstructionReleaseAuthorized {
                agent_identity: member.identity.clone(),
                session_id: member.session_id.clone(),
            }]
            .as_slice()
        );
    }

    /// A Waking member's retirement closes its open attempt in
    /// the same step and is archive-only; the in-flight attempt's late
    /// feedback is a typed StaleAttempt no-op.
    #[test]
    fn a_waking_member_retires_archive_only_and_closes_its_attempt() {
        let (mut authority, member) = dormant_member_authority("waking-retire");
        MobMachineMutator::apply(&mut authority, wake_input(&member.identity))
            .expect("the Dormant member wakes");
        let attempt = *authority
            .state()
            .member_wake_attempts
            .get(&member.identity)
            .expect("the wake opened an attempt");
        let retire = MobMachineMutator::apply(&mut authority, retire_input(&member, None))
            .expect("a Waking member's retirement is admitted");
        assert!(!routes_runtime_retire(&retire));
        assert!(
            !authority
                .state()
                .member_wake_attempts
                .contains_key(&member.identity),
            "the retirement start closes the open attempt"
        );
        assert!(
            authority
                .state()
                .runtime_retire_archive_only
                .contains(&member.runtime_id)
        );
        let late = authority
            .apply_signal(MobMachineSignal::ResolveMemberRevivalBound {
                agent_identity: member.identity.clone(),
                attempt,
            })
            .expect("late wake feedback is a total machine verdict");
        assert!(late.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::MemberWakeFeedbackResolved {
                verdict: MemberWakeFeedbackVerdict::StaleAttempt,
                ..
            }
        )));
    }

    /// The control: a Live member holds its registration, so its retirement
    /// still routes the runtime retire and is not archive-only.
    #[test]
    fn a_live_member_retirement_still_routes_its_runtime_retire() {
        let mut authority = MobMachineAuthority::new();
        let member = seat_live_member_with_endpoint(&mut authority, "live-retire", 32);
        let retire = MobMachineMutator::apply(
            &mut authority,
            retire_input(&member, Some(member.session_id.clone())),
        )
        .expect("a Live member's retirement is admitted");
        assert!(routes_runtime_retire(&retire));
        assert!(authority.state().runtime_retire_archive_only.is_empty());
    }

    /// The mob's destroy retires a Dormant member archive-only and
    /// archives it with no runtime retire.
    #[test]
    fn the_destroy_retires_a_dormant_member_archive_only() {
        let (mut authority, member) = dormant_member_authority("dormant-destroy");
        begin_completion_lifecycle_quiesce(
            &mut authority,
            PlacedCompletionLifecycleIntentKind::Destroy,
        );
        authority
            .apply_signal(MobMachineSignal::AdmitDestroyCleanup)
            .expect("the mob admits its destroy");
        let admitted = authority
            .apply_signal(MobMachineSignal::AdmitDestroyMemberRetire {
                mob_id: MobId::from("archive-only-mob"),
                agent_identity: member.identity.clone(),
                agent_runtime_id: member.runtime_id.clone(),
                fence_token: member.fence_token,
                generation: Generation(0),
                session_id: Some(member.session_id.clone()),
            })
            .expect("the destroy admits the Dormant member's retirement");
        assert!(!routes_runtime_retire(&admitted));
        assert!(
            authority
                .state()
                .runtime_retire_archive_only
                .contains(&member.runtime_id)
        );
        assert!(
            MobMachineMutator::apply(&mut authority, retry_runtime_retire(&member)).is_err(),
            "the destroy's route retry refuses an archive-only retirement"
        );
        close_ingress_detach(&mut authority, &member);
        authority
            .apply_signal(MobMachineSignal::ObserveDestroyMemberRetirementArchived {
                agent_identity: member.identity.clone(),
                agent_runtime_id: member.runtime_id.clone(),
                fence_token: member.fence_token,
                generation: Generation(0),
                session_id: Some(member.session_id.clone()),
                disposal: MemberSessionDisposal::Archived,
            })
            .expect("the destroy archives the member");
        assert!(
            !authority
                .state()
                .identity_to_runtime
                .contains_key(&member.identity)
        );
        assert!(authority.state().runtime_retire_archive_only.is_empty());
    }

    /// The mob's destroy ends a removal's or an archive's mark with the
    /// entry: a destroy admitted after the change marked the seated
    /// store-owned entry, before its own retirement ran, archives the member
    /// and leaves no mark on an identity with no entry and no member.
    #[test]
    fn the_destroy_ends_a_removal_or_archive_mark_with_the_entry() {
        for kind in [
            IdentityEntryChangeKind::Remove,
            IdentityEntryChangeKind::Archive,
        ] {
            let (mut authority, member) = dormant_member_authority("destroy-marked");
            recover_created(
                &mut authority,
                &member.identity,
                RecoveredPresence::Present,
                None,
            );
            let change = match kind {
                IdentityEntryChangeKind::Remove => MobMachineInput::RemoveIdentityEntry {
                    agent_identity: member.identity.clone(),
                },
                _ => MobMachineInput::ArchiveIdentityEntry {
                    agent_identity: member.identity.clone(),
                },
            };
            let marked = MobMachineMutator::apply(&mut authority, change)
                .unwrap_or_else(|error| panic!("{kind:?}: the change answers: {error}"));
            assert!(
                marked.effects().iter().any(|effect| matches!(
                    effect,
                    MobMachineEffect::IdentityEntryChangeResolved {
                        verdict: IdentityEntryChangeVerdict::Retiring
                            | IdentityEntryChangeVerdict::Archiving,
                        ..
                    }
                )),
                "{kind:?}: the change marks the seated entry"
            );
            begin_completion_lifecycle_quiesce(
                &mut authority,
                PlacedCompletionLifecycleIntentKind::Destroy,
            );
            authority
                .apply_signal(MobMachineSignal::AdmitDestroyCleanup)
                .expect("the mob admits its destroy");
            authority
                .apply_signal(MobMachineSignal::AdmitDestroyMemberRetire {
                    mob_id: MobId::from("archive-only-mob"),
                    agent_identity: member.identity.clone(),
                    agent_runtime_id: member.runtime_id.clone(),
                    fence_token: member.fence_token,
                    generation: Generation(0),
                    session_id: Some(member.session_id.clone()),
                })
                .unwrap_or_else(|error| {
                    panic!("{kind:?}: the destroy admits the marked member: {error}")
                });
            close_ingress_detach(&mut authority, &member);
            authority
                .apply_signal(MobMachineSignal::ObserveDestroyMemberRetirementArchived {
                    agent_identity: member.identity.clone(),
                    agent_runtime_id: member.runtime_id.clone(),
                    fence_token: member.fence_token,
                    generation: Generation(0),
                    session_id: Some(member.session_id.clone()),
                    disposal: MemberSessionDisposal::Archived,
                })
                .unwrap_or_else(|error| {
                    panic!("{kind:?}: the destroy archives the marked member: {error}")
                });
            let state = authority.state();
            assert!(
                !state.identity_to_runtime.contains_key(&member.identity),
                "{kind:?}"
            );
            assert!(
                !state.identity_entry_origins.contains_key(&member.identity),
                "{kind:?}: the destroy ends the entry"
            );
            assert!(
                !state.identity_entry_removing.contains(&member.identity),
                "{kind:?}: no removal mark outlives its entry"
            );
            assert!(
                !state.identity_entry_archiving.contains(&member.identity),
                "{kind:?}: no archive mark outlives its entry"
            );
        }
    }

    /// No retiring member is woken after a restart, so a replayed
    /// retirement start is archive-only and its re-drive routes nothing.
    #[test]
    fn a_recovered_retirement_start_is_archive_only() {
        let mut authority = MobMachineAuthority::new();
        let member = seat_live_member_with_endpoint(&mut authority, "recovered-retire", 33);
        authority
            .apply_signal(MobMachineSignal::RecoverRosterMemberRetirementStarted {
                agent_identity: member.identity.clone(),
                agent_runtime_id: member.runtime_id.clone(),
                generation: Generation(0),
                releasing: Some(member.session_id.clone()),
                session_id: Some(member.session_id.clone()),
                retiring_peer_endpoint: None,
                preserve_machine_topology: false,
            })
            .expect("replay restores the retirement start");
        assert!(
            authority
                .state()
                .runtime_retire_archive_only
                .contains(&member.runtime_id)
        );
        assert!(MobMachineMutator::apply(&mut authority, retry_runtime_retire(&member)).is_err());
    }

    /// The destroy beats an in-flight rotation and a pending host
    /// carry-out. Once the destroy is admitted the rotation's terminal is
    /// refused, and the plain archive terminal archives the rotating,
    /// host-pending identity and drops its intent with no wait. DestroyMob
    /// leaves no pending host preparation behind.
    #[test]
    fn the_destroy_beats_an_in_flight_rotation_and_a_host_carry_out() {
        let mut authority = MobMachineAuthority::new();
        let member = seat_live_member_with_endpoint(&mut authority, "rotating-member", 34);
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::SeedMemberResidency {
                policy: MemberRestorePolicyKind::OnDemand,
                composition_authority: CompositionAuthorityKind::Authoritative,
                host_pending: std::collections::BTreeSet::from([member.identity.clone()]),
            },
        )
        .expect("the host marks the identity's preparation pending");
        MobMachineMutator::apply(
            &mut authority,
            retire_input(&member, Some(member.session_id.clone())),
        )
        .expect("the rotation's retirement starts");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::BeginMemberRotation {
                agent_identity: member.identity.clone(),
                agent_runtime_id: member.runtime_id.clone(),
                fence_token: member.fence_token,
                generation: Generation(0),
                session_id: SessionId::from("rotating-member-next"),
                peer_endpoint: None,
                session_archived: false,
                target: RotationTarget::FreshSession,
                profile_name: "test".to_string(),
            },
        )
        .expect("the rotation records its intent");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::AuthorizeSpawnProfile {
                agent_identity: member.identity.clone(),
                profile_name: "test".to_string(),
                model: "test-model".to_string(),
                profile_material_digest: "rotation-profile-digest".to_string(),
                tool_config_digest: "test-tool-config-digest".to_string(),
                skills_digest: "test-skills-digest".to_string(),
                provider_params_digest: None,
                output_schema_digest: None,
                external_addressable: false,
                resolved_spec_digest: None,
            },
        )
        .expect("the rotation authorizes its next incarnation's profile");
        close_ingress_detach(&mut authority, &member);
        assert!(
            authority.apply_signal(archived_signal(&member)).is_err(),
            "before the destroy, the rotating identity's terminal is the rotation's"
        );

        let commit = MobMachineInput::CommitMemberRotation {
            agent_identity: member.identity.clone(),
            agent_runtime_id: member.runtime_id.clone(),
            fence_token: member.fence_token,
            generation: Generation(0),
            session_id: Some(member.session_id.clone()),
            disposal: MemberSessionDisposal::Archived,
            next_agent_runtime_id: AgentRuntimeId::from("rotating-member:1"),
            next_fence_token: FenceToken(8),
            next_generation: Generation(1),
            runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
            external_addressable: false,
            kickoff_owed: false,
            kickoff_objective_id: String::new(),
            definition_wiring_exempt: false,
        };
        let mut undestroyed = MobMachineAuthority::recover_from_state(authority.state().clone())
            .expect("the in-flight rotation recovers");
        MobMachineMutator::apply(&mut undestroyed, commit.clone())
            .expect("without a destroy, the rotation's terminal re-seats the identity");

        begin_completion_lifecycle_quiesce(
            &mut authority,
            PlacedCompletionLifecycleIntentKind::Destroy,
        );
        authority
            .apply_signal(MobMachineSignal::AdmitDestroyCleanup)
            .expect("the mob admits its destroy");
        assert!(
            MobMachineMutator::apply(&mut authority, commit).is_err(),
            "the destroy refuses the rotation's re-seat"
        );
        authority
            .apply_signal(archived_signal(&member))
            .expect("the destroy archives the rotating, host-pending identity with no wait");
        assert!(
            !authority
                .state()
                .member_rotation_session_ids
                .contains_key(&member.identity)
        );
        assert!(
            !authority
                .state()
                .identity_to_runtime
                .contains_key(&member.identity)
        );
        authority
            .apply_signal(MobMachineSignal::DestroyMob {
                session_id: SessionId::from("rotation-destroy-session"),
            })
            .expect("the destroy completes");
        assert!(authority.state().member_host_preparation_causes.is_empty());
        assert!(authority.state().member_rotation_session_ids.is_empty());
    }

    /// A Dormant member holds no comms runtime, so its external edge
    /// commits, re-commits and is removed with no trust obligation (its wake
    /// realizes the trust). A Live member keeps the obligation.
    #[test]
    fn a_dormant_member_external_wiring_owes_no_trust_work() {
        let trust_effects = |transition: &MobMachineTransition| {
            transition
                .effects()
                .iter()
                .filter(|effect| {
                    matches!(
                        effect,
                        MobMachineEffect::ExternalPeerTrustWiringRequested { .. }
                            | MobMachineEffect::ExternalPeerTrustRepairRequested { .. }
                            | MobMachineEffect::ExternalPeerTrustUnwiringRequested { .. }
                    )
                })
                .count()
        };
        let (mut authority, _member) = dormant_member_authority("dormant-wired");
        let edge = external_peer_edge_for_test("dormant-wired", "outside-peer");
        let key = ExternalPeerKey::new(edge.local.clone(), edge.endpoint.name.clone());
        let wired = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::WireExternalPeer {
                key: key.clone(),
                edge: edge.clone(),
            },
        )
        .expect("a Dormant member's external edge commits");
        assert_eq!(trust_effects(&wired), 0);
        assert!(authority.state().external_peer_edges.contains(&edge));
        let again = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::WireExternalPeer {
                key: key.clone(),
                edge: edge.clone(),
            },
        )
        .expect("an idempotent re-wire");
        assert_eq!(trust_effects(&again), 0);
        let unwired = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::UnwireExternalPeer {
                key,
                edge: edge.clone(),
            },
        )
        .expect("a Dormant member's external edge is removed");
        assert_eq!(trust_effects(&unwired), 0);
        assert!(!authority.state().external_peer_edges.contains(&edge));

        let mut live_authority = MobMachineAuthority::new();
        seat_live_member_with_endpoint(&mut live_authority, "live-wired", 35);
        let live_edge = external_peer_edge_for_test("live-wired", "outside-peer");
        let live_key =
            ExternalPeerKey::new(live_edge.local.clone(), live_edge.endpoint.name.clone());
        let live_wired = MobMachineMutator::apply(
            &mut live_authority,
            MobMachineInput::WireExternalPeer {
                key: live_key,
                edge: live_edge,
            },
        )
        .expect("a Live member's external edge commits");
        assert_eq!(trust_effects(&live_wired), 1);
    }

    /// A wake owing EndpointPending (a member whose endpoint its first wake
    /// registers) closes Live only once the endpoint is registered, so a Live
    /// member is reachable.
    #[test]
    fn a_wake_owed_an_endpoint_closes_live_only_once_it_is_registered() {
        let identity = AgentIdentity::from("endpointless-wake");
        let runtime_id = AgentRuntimeId::from("endpointless-wake:0");
        let mut seeded = MobMachineAuthority::new();
        seed_live_member(&mut seeded, &identity, &runtime_id);
        let mut authority = MobMachineAuthority::recover_from_state(as_replayed_dormant(
            seeded.state().clone(),
            &identity,
            &runtime_id,
        ))
        .expect("a replay-shaped Dormant member recovers");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::PlanBootMaterialization {
                agent_identity: identity.clone(),
                obligation: MemberRecoveryObligationKind::None,
                host_required: false,
                orchestrator_notified: false,
            },
        )
        .expect("the boot plan wakes a member with no durable endpoint");
        assert_eq!(
            authority.state().member_boot_obligation_owed.get(&identity),
            Some(&MemberBootObligationCause::EndpointPending)
        );
        let attempt = *authority
            .state()
            .member_wake_attempts
            .get(&identity)
            .expect("the boot wake opened an attempt");
        authority
            .apply_signal(MobMachineSignal::ResolveMemberRevivalBound {
                agent_identity: identity.clone(),
                attempt,
            })
            .expect("the wake's Bound step applies");
        let succeeded = MobMachineSignal::ResolveMemberRevivalSucceeded {
            agent_identity: identity.clone(),
            attempt,
        };
        assert!(
            authority.apply_signal(succeeded.clone()).is_err(),
            "a wake owed an endpoint does not close Live without it"
        );
        assert_eq!(
            authority.state().member_materialization.get(&identity),
            Some(&MemberMaterializationPhase::Waking)
        );
        register_test_member_peer(&mut authority, &identity, "endpointless-wake", [36; 32]);
        authority
            .apply_signal(succeeded)
            .expect("with its endpoint registered the wake closes Live");
        assert_eq!(
            authority.state().member_materialization.get(&identity),
            Some(&MemberMaterializationPhase::Live)
        );
    }

    /// A member owing no endpoint cause (no EndpointPending) is not held
    /// Waking for an endpoint: its wake closes Live before one is registered.
    #[test]
    fn a_wake_owing_no_endpoint_cause_closes_live_without_waiting_for_one() {
        let identity = AgentIdentity::from("unowed-endpoint-wake");
        let runtime_id = AgentRuntimeId::from("unowed-endpoint-wake:0");
        let mut seeded = MobMachineAuthority::new();
        seed_live_member(&mut seeded, &identity, &runtime_id);
        let mut authority = MobMachineAuthority::recover_from_state(as_replayed_dormant(
            seeded.state().clone(),
            &identity,
            &runtime_id,
        ))
        .expect("a replay-shaped Dormant member recovers");
        MobMachineMutator::apply(&mut authority, wake_input(&identity))
            .expect("the Dormant member wakes");
        assert!(
            !authority
                .state()
                .member_boot_obligation_owed
                .contains_key(&identity),
            "an operator wake records no endpoint cause"
        );
        let attempt = *authority
            .state()
            .member_wake_attempts
            .get(&identity)
            .expect("the wake opened an attempt");
        authority
            .apply_signal(MobMachineSignal::ResolveMemberRevivalBound {
                agent_identity: identity.clone(),
                attempt,
            })
            .expect("the wake's Bound step applies");
        authority
            .apply_signal(MobMachineSignal::ResolveMemberRevivalSucceeded {
                agent_identity: identity.clone(),
                attempt,
            })
            .expect("a wake owing no endpoint cause closes Live");
        assert_eq!(
            authority.state().member_materialization.get(&identity),
            Some(&MemberMaterializationPhase::Live)
        );
        assert!(
            !authority
                .state()
                .member_peer_endpoints
                .contains_key(&identity)
        );
    }

    /// The boot plan owes EndpointPending to a member it leaves Dormant with no
    /// durable endpoint (here a pending host preparation holds it), so the seal
    /// admits the member instead of refusing the whole start.
    #[test]
    fn the_seal_admits_a_member_left_dormant_without_an_endpoint() {
        let identity = AgentIdentity::from("host-pending-member");
        let runtime_id = AgentRuntimeId::from("host-pending-member:0");
        let mut seeded = MobMachineAuthority::new();
        seed_live_member(&mut seeded, &identity, &runtime_id);
        let mut authority = MobMachineAuthority::recover_from_state(as_replayed_dormant(
            seeded.state().clone(),
            &identity,
            &runtime_id,
        ))
        .expect("a replay-shaped Dormant member recovers");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::SeedMemberResidency {
                policy: MemberRestorePolicyKind::OnDemand,
                composition_authority: CompositionAuthorityKind::Authoritative,
                host_pending: std::collections::BTreeSet::from([identity.clone()]),
            },
        )
        .expect("the host marks the identity's preparation pending");
        let planned = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::PlanBootMaterialization {
                agent_identity: identity.clone(),
                obligation: MemberRecoveryObligationKind::None,
                host_required: false,
                orchestrator_notified: false,
            },
        )
        .expect("the boot plan answers for a host-pending member");
        assert!(planned.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::BootMaterializationPlanned {
                verdict: BootMaterializationKind::StayDormant,
                ..
            }
        )));
        assert_eq!(
            authority.state().member_materialization.get(&identity),
            Some(&MemberMaterializationPhase::Dormant)
        );
        assert_eq!(
            authority.state().member_boot_obligation_owed.get(&identity),
            Some(&MemberBootObligationCause::EndpointPending)
        );
        MobMachineMutator::apply(&mut authority, MobMachineInput::SealBootMaterializationPlan)
            .expect("the seal admits a member left Dormant without an endpoint");
        assert!(authority.state().boot_plan_sealed);
    }

    /// The release verdict answers from the member's phase and from the facts
    /// the Released arm checks: a local Live member releases once its
    /// registration's epoch is recorded (before that it is not yet
    /// releasable), a Waking one has a wake in flight, a Dormant one has
    /// nothing materialized, and an identity that is not seated is not a
    /// member.
    #[test]
    fn the_release_verdict_answers_from_the_member_phase() {
        let verdict = |authority: &mut MobMachineAuthority, identity: &AgentIdentity| {
            let transition = MobMachineMutator::apply(
                authority,
                MobMachineInput::ClassifyMemberRelease {
                    agent_identity: identity.clone(),
                    scope_agent_runtime_id: None,
                    scope_fence_token: None,
                    scope_session_id: None,
                    has_dependents_for_edit: false,
                },
            )
            .expect("the release verdict answers in every phase");
            transition
                .effects()
                .iter()
                .find_map(|effect| match effect {
                    MobMachineEffect::MemberReleaseClassified {
                        agent_identity,
                        verdict,
                    } if agent_identity == identity => Some(*verdict),
                    _ => None,
                })
                .expect("the verdict is emitted")
        };
        let identity = AgentIdentity::from("release-verdict");
        let runtime_id = AgentRuntimeId::from("release-verdict:0");
        let mut live = MobMachineAuthority::new();
        seed_live_member(&mut live, &identity, &runtime_id);
        assert_eq!(
            verdict(&mut live, &identity),
            MemberReleaseVerdict::NotYetReleasable,
            "before the routed binding lands, the release would be Stale"
        );
        let fence_token = live_fence(&live, &runtime_id);
        live.apply_signal(MobMachineSignal::ObserveRuntimeReady {
            agent_runtime_id: runtime_id.clone(),
            fence_token,
            runtime_epoch_id: Some(RuntimeEpochId("release-verdict-epoch".to_string())),
        })
        .expect("the routed binding records the registration's epoch");
        assert_eq!(verdict(&mut live, &identity), MemberReleaseVerdict::Release);
        assert_eq!(
            verdict(&mut live, &AgentIdentity::from("never-seated")),
            MemberReleaseVerdict::NotAMember
        );
        let mut dormant = MobMachineAuthority::recover_from_state(as_replayed_dormant(
            live.state().clone(),
            &identity,
            &runtime_id,
        ))
        .expect("a replay-shaped Dormant member recovers");
        assert_eq!(
            verdict(&mut dormant, &identity),
            MemberReleaseVerdict::NothingMaterialized
        );
        MobMachineMutator::apply(&mut dormant, wake_input(&identity))
            .expect("the Dormant member wakes");
        assert_eq!(
            verdict(&mut dormant, &identity),
            MemberReleaseVerdict::WakeInFlight
        );
    }

    /// A drift reopens a Live member's wake, and the wake can find the
    /// member's registration kept (a false miss): its bind is then an exact
    /// repeat, which routes no new binding. The drift keeps the registration's
    /// epoch, so once the wake closes Live the member is releasable again and
    /// the release of that registration returns it to Dormant.
    #[test]
    fn a_kept_registration_is_released_after_a_drift() {
        let mut authority = MobMachineAuthority::new();
        let member = seat_live_member_with_endpoint(&mut authority, "drift-kept", 41);
        let epoch = RuntimeEpochId("drift-kept-epoch".to_string());
        authority
            .apply_signal(MobMachineSignal::ObserveRuntimeReady {
                agent_runtime_id: member.runtime_id.clone(),
                fence_token: member.fence_token,
                runtime_epoch_id: Some(epoch.clone()),
            })
            .expect("the routed binding records the registration's epoch");
        authority
            .apply_signal(MobMachineSignal::ClassifyMemberLiveMaterialization {
                agent_identity: member.identity.clone(),
                observation: MemberLiveMaterializationObservationKind::DurableSnapshotPresent,
                reason: "a routing miss observed the member missing".to_string(),
            })
            .expect("the drift arm reopens the Live member's wake");
        let attempt = *authority
            .state()
            .member_wake_attempts
            .get(&member.identity)
            .expect("the drift opened an attempt");
        authority
            .apply_signal(MobMachineSignal::ResolveMemberRevivalBound {
                agent_identity: member.identity.clone(),
                attempt,
            })
            .expect("the wake's Bound step applies");
        // The kept registration re-binds idempotently: no routed binding
        // (ObserveRuntimeReady) arrives before the wake closes Live.
        authority
            .apply_signal(MobMachineSignal::ResolveMemberRevivalSucceeded {
                agent_identity: member.identity.clone(),
                attempt,
            })
            .expect("the wake closes Live");
        assert_eq!(
            authority
                .state()
                .member_materialization
                .get(&member.identity),
            Some(&MemberMaterializationPhase::Live)
        );
        let verdict = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ClassifyMemberRelease {
                agent_identity: member.identity.clone(),
                scope_agent_runtime_id: None,
                scope_fence_token: None,
                scope_session_id: None,
                has_dependents_for_edit: false,
            },
        )
        .expect("the release verdict answers")
        .effects()
        .iter()
        .find_map(|effect| match effect {
            MobMachineEffect::MemberReleaseClassified { verdict, .. } => Some(*verdict),
            _ => None,
        });
        assert_eq!(verdict, Some(MemberReleaseVerdict::Release));
        let released = authority
            .apply_signal(MobMachineSignal::ReleaseMemberMaterialization {
                agent_runtime_id: Some(member.runtime_id.clone()),
                fence_token: Some(member.fence_token),
                runtime_epoch_id: Some(epoch),
                cause: MemberMaterializationLossCause::RegistrationReleased,
            })
            .expect("the kept registration's release is answered");
        assert!(released.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::MemberMaterializationReleased {
                outcome: MemberMaterializationReleaseOutcome::Released,
                ..
            }
        )));
        assert_eq!(
            authority
                .state()
                .member_materialization
                .get(&member.identity),
            Some(&MemberMaterializationPhase::Dormant)
        );
    }

    // -----------------------------------------------------------------
    // The close of a member's release: its mark, its two ends, and the
    // runtime retire the mark refuses.
    // -----------------------------------------------------------------

    /// A Live member whose routed binding recorded its registration's epoch:
    /// the member a release closes.
    fn releasable_member(
        name: &str,
        key_byte: u8,
    ) -> (MobMachineAuthority, SeatedMember, RuntimeEpochId) {
        let mut authority = MobMachineAuthority::new();
        let member = seat_live_member_with_endpoint(&mut authority, name, key_byte);
        let epoch = RuntimeEpochId(format!("{name}-epoch"));
        authority
            .apply_signal(MobMachineSignal::ObserveRuntimeReady {
                agent_runtime_id: member.runtime_id.clone(),
                fence_token: member.fence_token,
                runtime_epoch_id: Some(epoch.clone()),
            })
            .expect("the routed binding records the registration's epoch");
        (authority, member, epoch)
    }

    fn begin_release_close(member: &SeatedMember) -> MobMachineInput {
        MobMachineInput::BeginMemberReleaseClose {
            agent_identity: member.identity.clone(),
            agent_runtime_id: member.runtime_id.clone(),
            fence_token: member.fence_token,
        }
    }

    fn release_closed(member: &SeatedMember) -> MobMachineInput {
        MobMachineInput::ResolveMemberReleaseClosed {
            agent_identity: member.identity.clone(),
            agent_runtime_id: member.runtime_id.clone(),
        }
    }

    fn release_closed_nothing(member: &SeatedMember) -> MobMachineInput {
        MobMachineInput::EndMemberReleaseClose {
            agent_identity: member.identity.clone(),
            agent_runtime_id: member.runtime_id.clone(),
        }
    }

    fn release_closing(authority: &MobMachineAuthority, member: &SeatedMember) -> bool {
        authority
            .state()
            .member_release_closing
            .get(&member.identity)
            == Some(&member.runtime_id)
    }

    fn residency(
        authority: &MobMachineAuthority,
        member: &SeatedMember,
    ) -> Option<MemberMaterializationPhase> {
        authority
            .state()
            .member_materialization
            .get(&member.identity)
            .copied()
    }

    /// One close of a member's registration runs at a time, and only for the
    /// member's current, Live incarnation. The begin marks it; a second begin
    /// is refused while the mark stands and changes nothing; a close that
    /// closed nothing ends the mark and leaves the member Live; a begin that
    /// names another fence or another runtime id is refused.
    ///
    /// RED: drop the begin's `member_release_not_closing` guard. The second
    /// begin is admitted.
    #[test]
    fn a_release_close_is_marked_once_for_the_current_live_incarnation() {
        let (mut authority, member, _epoch) = releasable_member("close-marked", 51);
        MobMachineMutator::apply(&mut authority, begin_release_close(&member))
            .expect("the close of a Live member's registration begins");
        assert!(release_closing(&authority, &member));
        assert_eq!(
            residency(&authority, &member),
            Some(MemberMaterializationPhase::Live),
            "a member whose registration is closing stays Live"
        );

        let marked = authority.state().clone();
        let second = MobMachineMutator::apply(&mut authority, begin_release_close(&member));
        assert!(
            second.is_err(),
            "a second close of a marked member's registration is refused"
        );
        assert_eq!(
            authority.state(),
            &marked,
            "a refused begin changes nothing"
        );

        MobMachineMutator::apply(&mut authority, release_closed_nothing(&member))
            .expect("a close that closed nothing ends");
        assert!(!release_closing(&authority, &member));
        assert_eq!(
            residency(&authority, &member),
            Some(MemberMaterializationPhase::Live),
            "a close that closed nothing leaves the member as it is"
        );

        let stale_fence = MobMachineInput::BeginMemberReleaseClose {
            agent_identity: member.identity.clone(),
            agent_runtime_id: member.runtime_id.clone(),
            fence_token: FenceToken(member.fence_token.0 + 1),
        };
        assert!(
            MobMachineMutator::apply(&mut authority, stale_fence).is_err(),
            "a begin under another fence is refused"
        );
        let other_runtime = MobMachineInput::BeginMemberReleaseClose {
            agent_identity: member.identity.clone(),
            agent_runtime_id: AgentRuntimeId("close-marked:1".to_string()),
            fence_token: member.fence_token,
        };
        assert!(
            MobMachineMutator::apply(&mut authority, other_runtime).is_err(),
            "a begin for an incarnation that is not the current one is refused"
        );
        assert!(!release_closing(&authority, &member));
    }

    /// No runtime retire is routed to a registration that is closing. A
    /// retire of a marked member has no arm, whether it releases the member's
    /// session or keeps its binding; once the close ended with nothing
    /// closed, the same retire is admitted and routes the runtime retire.
    ///
    /// RED: drop `member_release_not_closing` from `RetireRunningReleasing`.
    /// The retire of the marked member is admitted and routes a runtime
    /// retire to the registration that is closing.
    #[test]
    fn a_member_whose_release_is_closing_takes_no_routed_retire() {
        let (mut authority, member, _epoch) = releasable_member("close-not-retired", 52);
        MobMachineMutator::apply(&mut authority, begin_release_close(&member))
            .expect("the close begins");
        let marked = authority.state().clone();

        let releasing = MobMachineMutator::apply(
            &mut authority,
            retire_input(&member, Some(member.session_id.clone())),
        );
        assert!(
            releasing.is_err(),
            "a retire that releases the session of a marked member is refused"
        );
        let preserving = MobMachineMutator::apply(&mut authority, retire_input(&member, None));
        assert!(
            preserving.is_err(),
            "a retire that keeps the binding of a marked member is refused"
        );
        assert_eq!(
            authority.state(),
            &marked,
            "a refused retire changes nothing"
        );

        MobMachineMutator::apply(&mut authority, release_closed_nothing(&member))
            .expect("the close ends with nothing closed");
        let retired = MobMachineMutator::apply(
            &mut authority,
            retire_input(&member, Some(member.session_id.clone())),
        )
        .expect("the retire of a Live member whose close ended is admitted");
        assert!(
            routes_runtime_retire(&retired),
            "its registration stands, so the runtime is asked to retire it"
        );
    }

    /// A closed registration makes the marked member Dormant whatever a
    /// release of that registration would be answered. A release that names
    /// another epoch of the member's registration is Stale and leaves the
    /// member Live with its mark; the close's own report then makes it
    /// Dormant, clears its epoch and ends the mark, and says so with the
    /// release effect; the registration's routed release afterwards is the
    /// Stale no-op, and a retire of the Dormant member routes no runtime
    /// retire.
    ///
    /// RED: drop the write of Dormant from `ResolveMemberReleaseClosed`. The
    /// close's report ends the mark and leaves the member Live.
    #[test]
    fn a_closed_registration_makes_the_marked_member_dormant() {
        let (mut authority, member, epoch) = releasable_member("close-demotes", 53);
        MobMachineMutator::apply(&mut authority, begin_release_close(&member))
            .expect("the close begins");

        let stale = authority
            .apply_signal(MobMachineSignal::ReleaseMemberMaterialization {
                agent_runtime_id: Some(member.runtime_id.clone()),
                fence_token: Some(member.fence_token),
                runtime_epoch_id: Some(RuntimeEpochId("another-epoch".to_string())),
                cause: MemberMaterializationLossCause::RegistrationReleased,
            })
            .expect("a release of another epoch is answered");
        assert!(stale.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::MemberMaterializationReleased {
                outcome: MemberMaterializationReleaseOutcome::Stale,
                ..
            }
        )));
        assert!(
            release_closing(&authority, &member),
            "a Stale release ends no mark"
        );
        assert_eq!(
            residency(&authority, &member),
            Some(MemberMaterializationPhase::Live)
        );

        let closed = MobMachineMutator::apply(&mut authority, release_closed(&member))
            .expect("the close reports the registration closed");
        assert!(closed.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::MemberMaterializationReleased {
                agent_runtime_id: Some(agent_runtime_id),
                outcome: MemberMaterializationReleaseOutcome::Released,
                ..
            } if agent_runtime_id == &member.runtime_id
        )));
        assert_eq!(
            residency(&authority, &member),
            Some(MemberMaterializationPhase::Dormant)
        );
        assert!(!release_closing(&authority, &member));
        assert!(
            !authority
                .state()
                .member_materialization_epoch
                .contains_key(&member.identity),
            "the closed registration's epoch is cleared"
        );

        let routed = authority
            .apply_signal(MobMachineSignal::ReleaseMemberMaterialization {
                agent_runtime_id: Some(member.runtime_id.clone()),
                fence_token: Some(member.fence_token),
                runtime_epoch_id: Some(epoch),
                cause: MemberMaterializationLossCause::RegistrationReleased,
            })
            .expect("the routed release of the closed registration is answered");
        assert!(routed.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::MemberMaterializationReleased {
                outcome: MemberMaterializationReleaseOutcome::Stale,
                ..
            }
        )));
        let retired = MobMachineMutator::apply(
            &mut authority,
            retire_input(&member, Some(member.session_id.clone())),
        )
        .expect("the Dormant member's retire is admitted");
        assert!(
            !routes_runtime_retire(&retired),
            "a Dormant member's retirement asks no runtime"
        );
    }

    /// A closed registration under a sealed boot plan leaves a marked member
    /// that has no durable endpoint Dormant and owed one (`EndpointPending`,
    /// the seal's typed exception). A release of that registration is
    /// answered Stale for the missing endpoint, and the close's report
    /// cannot refuse a registration that is closed.
    ///
    /// RED: leave the owed endpoint out of `ResolveMemberReleaseClosed`. The
    /// member ends Dormant under a sealed plan with no endpoint and none
    /// owed.
    #[test]
    fn a_closed_registration_after_the_seal_owes_a_member_without_an_endpoint_one() {
        let identity = AgentIdentity("close-no-endpoint".to_string());
        let runtime_id = AgentRuntimeId("close-no-endpoint:0".to_string());
        let mut authority = MobMachineAuthority::new();
        let session_id = seed_live_member(&mut authority, &identity, &runtime_id);
        let fence_token = live_fence(&authority, &runtime_id);
        let member = SeatedMember {
            identity,
            runtime_id,
            session_id,
            fence_token,
        };
        let epoch = RuntimeEpochId("close-no-endpoint-epoch".to_string());
        authority
            .apply_signal(MobMachineSignal::ObserveRuntimeReady {
                agent_runtime_id: member.runtime_id.clone(),
                fence_token: member.fence_token,
                runtime_epoch_id: Some(epoch.clone()),
            })
            .expect("the routed binding records the registration's epoch");
        MobMachineMutator::apply(&mut authority, MobMachineInput::SealBootMaterializationPlan)
            .expect("the seal admits a Live member without an endpoint");
        assert!(
            !authority
                .state()
                .member_peer_endpoints
                .contains_key(&member.identity),
            "the member has no durable endpoint"
        );

        MobMachineMutator::apply(&mut authority, begin_release_close(&member))
            .expect("the close begins");
        let routed = authority
            .apply_signal(MobMachineSignal::ReleaseMemberMaterialization {
                agent_runtime_id: Some(member.runtime_id.clone()),
                fence_token: Some(member.fence_token),
                runtime_epoch_id: Some(epoch),
                cause: MemberMaterializationLossCause::RegistrationReleased,
            })
            .expect("the routed release is answered");
        assert!(
            routed.effects().iter().any(|effect| matches!(
                effect,
                MobMachineEffect::MemberMaterializationReleased {
                    outcome: MemberMaterializationReleaseOutcome::Stale,
                    ..
                }
            )),
            "the release route refuses a sealed member without an endpoint"
        );
        assert_eq!(
            residency(&authority, &member),
            Some(MemberMaterializationPhase::Live)
        );

        let closed = MobMachineMutator::apply(&mut authority, release_closed(&member))
            .expect("the close reports the registration closed");
        assert_eq!(
            residency(&authority, &member),
            Some(MemberMaterializationPhase::Dormant)
        );
        assert!(!release_closing(&authority, &member));
        assert_eq!(
            authority
                .state()
                .member_boot_obligation_owed
                .get(&member.identity),
            Some(&MemberBootObligationCause::EndpointPending),
            "a Dormant member without an endpoint is owed one once the plan is sealed"
        );
        assert!(
            closed
                .effects()
                .iter()
                .any(|effect| matches!(effect, MobMachineEffect::OwedMemberWakesRecorded)),
            "the report tells the owner a wake was recorded owed: {:?}",
            closed.effects()
        );
    }

    /// A placed member, Live on a bound host: the owner bridge and the
    /// host's binding are recovered, then the member's committed placed
    /// spawn.
    fn seat_placed_member(authority: &mut MobMachineAuthority, name: &str) -> SeatedMember {
        let host = HostId(format!("{name}-host"));
        let owner_session = SessionId(format!("{name}-owner-session"));
        authority
            .apply_signal(MobMachineSignal::RecoverOwnerBridgeSession {
                bridge_session_id: owner_session.clone(),
                destroy_on_owner_archive: false,
                implicit_delegation_mob: false,
            })
            .expect("the owner bridge session is recovered");
        authority
            .apply_signal(MobMachineSignal::RecoverHostBinding {
                host_id: host.clone(),
                pubkey: PeerSigningKey([8; 32]),
                endpoint: PeerAddress(format!("tcp://{name}-host.test:4100")),
                epoch: 1,
                binding_generation: 1,
                protocol_min: 4,
                protocol_max: 4,
                engine_version: "placed-test-engine".to_string(),
                durable_sessions: true,
                autonomous_members: true,
                hard_cancel_member: true,
                tracked_input_cancel: true,
                memory_store: true,
                mcp: true,
                resolvable_providers: std::collections::BTreeSet::from(["anthropic".to_string()]),
                approval_forwarding: false,
                member_work_orders: false,
                live_endpoint: None,
            })
            .expect("the host's binding is recovered");
        let member = SeatedMember {
            identity: AgentIdentity(name.to_string()),
            runtime_id: AgentRuntimeId(format!("{name}:0")),
            session_id: SessionId(format!("{name}-session")),
            fence_token: FenceToken(7),
        };
        authority
            .apply_signal(MobMachineSignal::RecoverCommittedPlacedSpawn {
                spawn_id: PlacedSpawnId(format!("{name}-spawn")),
                agent_identity: member.identity.clone(),
                agent_runtime_id: member.runtime_id.clone(),
                generation: Generation(0),
                fence_token: member.fence_token,
                host_id: host,
                host_binding_generation: 1,
                member_session_id: member.session_id.clone(),
                member_peer_endpoint: MemberPeerEndpoint::new(
                    PeerName(format!("mob/worker/{name}")),
                    PeerId(format!("{name}-peer")),
                    PeerAddress(format!("tcp://{name}-member.test:4200")),
                    PeerSigningKey([3; 32]),
                ),
                profile_name: "worker".to_string(),
                runtime_mode: SpawnPolicyRuntimeMode::TurnDriven,
                external_addressable: true,
                provision_operation_id: format!("{name}-operation"),
                operation_owner_session_id: owner_session,
                member_work_orders: false,
            })
            .expect("the committed placed member is recovered");
        assert!(
            authority
                .state()
                .member_placement
                .contains_key(&member.identity),
            "the member is placed"
        );
        member
    }

    /// The unscoped release verdict for `member`.
    fn release_verdict(
        authority: &mut MobMachineAuthority,
        member: &SeatedMember,
    ) -> Option<MemberReleaseVerdict> {
        MobMachineMutator::apply(
            authority,
            MobMachineInput::ClassifyMemberRelease {
                agent_identity: member.identity.clone(),
                scope_agent_runtime_id: None,
                scope_fence_token: None,
                scope_session_id: None,
                has_dependents_for_edit: false,
            },
        )
        .expect("the release verdict answers")
        .effects()
        .iter()
        .find_map(|effect| match effect {
            MobMachineEffect::MemberReleaseClassified { verdict, .. } => Some(*verdict),
            _ => None,
        })
    }

    /// A placed member takes no close of a release: its member host owns
    /// its materialization, and it holds no registration here. The begin
    /// of a close that names a placed member's current, Live incarnation
    /// under its fence is refused and changes nothing, so no report of a
    /// closed registration finds a mark to record the placed member Dormant
    /// by.
    ///
    /// RED: drop the begin's `member_is_local` guard. The begin marks the
    /// placed member, and the closed report then records it Dormant.
    #[test]
    fn a_placed_member_takes_no_release_close() {
        let mut authority = MobMachineAuthority::new();
        let placed = seat_placed_member(&mut authority, "close-placed");
        assert_eq!(
            residency(&authority, &placed),
            Some(MemberMaterializationPhase::Live)
        );
        assert_eq!(
            release_verdict(&mut authority, &placed),
            Some(MemberReleaseVerdict::HostOwned)
        );
        let seated = authority.state().clone();

        let begun = MobMachineMutator::apply(&mut authority, begin_release_close(&placed));
        assert!(
            begun.is_err(),
            "the close of a placed member's release is refused"
        );
        assert_eq!(
            authority.state(),
            &seated,
            "a refused begin changes nothing"
        );

        let closed = MobMachineMutator::apply(&mut authority, release_closed(&placed))
            .expect("a closed report without a mark is accepted");
        assert!(
            closed.effects().is_empty(),
            "a closed report without a mark says nothing"
        );
        assert_eq!(
            residency(&authority, &placed),
            Some(MemberMaterializationPhase::Live),
            "a placed member is never Dormant"
        );
        assert_eq!(authority.state(), &seated);
    }

    /// A closed registration leaves a marked member that a wiring edge
    /// joins to a placed member Dormant and owed a wake (`PlacedPeerWired`),
    /// which the owner's retry timer realizes: a placed member cannot wake
    /// it through an inproc route. The edge here is recorded after the
    /// close began, so the release's verdict saw no pin. The release route
    /// then answers that registration's release Stale for the pin, and the
    /// close's report cannot refuse a registration that is closed.
    ///
    /// RED: leave the owed wake out of `ResolveMemberReleaseClosed`. The
    /// member ends Dormant, joined to a placed member, with nothing owed.
    #[test]
    fn a_closed_registration_joined_to_a_placed_member_owes_its_wake() {
        let (mut authority, member, epoch) = releasable_member("close-pinned", 56);
        let placed = seat_placed_member(&mut authority, "close-pinning-peer");
        assert_eq!(
            release_verdict(&mut authority, &member),
            Some(MemberReleaseVerdict::Release),
            "no edge joins the member to a placed one when its release is classified"
        );
        MobMachineMutator::apply(&mut authority, begin_release_close(&member))
            .expect("the close begins");

        let edge = WiringEdge::new(member.identity.clone(), placed.identity.clone());
        MobMachineMutator::apply(&mut authority, MobMachineInput::WireMembers { edge })
            .expect("a wiring of the marked member to a placed member is admitted");
        assert!(
            release_closing(&authority, &member),
            "a wiring ends no mark"
        );
        assert_eq!(
            release_verdict(&mut authority, &member),
            Some(MemberReleaseVerdict::PinnedByPlacedPeer)
        );
        let routed = authority
            .apply_signal(MobMachineSignal::ReleaseMemberMaterialization {
                agent_runtime_id: Some(member.runtime_id.clone()),
                fence_token: Some(member.fence_token),
                runtime_epoch_id: Some(epoch),
                cause: MemberMaterializationLossCause::RegistrationReleased,
            })
            .expect("the routed release is answered");
        assert!(
            routed.effects().iter().any(|effect| matches!(
                effect,
                MobMachineEffect::MemberMaterializationReleased {
                    outcome: MemberMaterializationReleaseOutcome::Stale,
                    ..
                }
            )),
            "the release route refuses a member pinned by a placed peer"
        );
        assert_eq!(
            residency(&authority, &member),
            Some(MemberMaterializationPhase::Live)
        );
        assert!(
            !authority
                .state()
                .member_boot_obligation_owed
                .contains_key(&member.identity),
            "a Live member owes no wake"
        );

        MobMachineMutator::apply(&mut authority, release_closed(&member))
            .expect("the close reports the registration closed");
        assert_eq!(
            residency(&authority, &member),
            Some(MemberMaterializationPhase::Dormant)
        );
        assert!(!release_closing(&authority, &member));
        assert_eq!(
            authority
                .state()
                .member_boot_obligation_owed
                .get(&member.identity),
            Some(&MemberBootObligationCause::PlacedPeerWired),
            "a Dormant member joined to a placed member is owed its wake"
        );
        assert_eq!(
            residency(&authority, &placed),
            Some(MemberMaterializationPhase::Live),
            "the placed member is as it was"
        );
    }

    /// The report of a closed registration that leaves its member owed a
    /// wake says so to the owner (`OwedMemberWakesRecorded`). No attempt is
    /// open for the member, so only the owner's retry timer wakes it, and
    /// the owner arms that timer when the machine says a wake was recorded
    /// owed.
    ///
    /// RED: leave `OwedMemberWakesRecorded` out of
    /// `ResolveMemberReleaseClosed`. The member is Dormant and owed, and the
    /// report says only that the registration was released.
    #[test]
    fn a_closed_registration_that_owes_a_wake_tells_the_owner() {
        let (mut authority, member, _epoch) = releasable_member("close-owed-told", 57);
        let placed = seat_placed_member(&mut authority, "close-owed-told-peer");
        MobMachineMutator::apply(&mut authority, begin_release_close(&member))
            .expect("the close begins");
        let edge = WiringEdge::new(member.identity.clone(), placed.identity.clone());
        MobMachineMutator::apply(&mut authority, MobMachineInput::WireMembers { edge })
            .expect("a wiring of the marked member to a placed member is admitted");

        let closed = MobMachineMutator::apply(&mut authority, release_closed(&member))
            .expect("the close reports the registration closed");
        assert_eq!(
            residency(&authority, &member),
            Some(MemberMaterializationPhase::Dormant)
        );
        assert_eq!(
            authority
                .state()
                .member_boot_obligation_owed
                .get(&member.identity),
            Some(&MemberBootObligationCause::PlacedPeerWired)
        );
        assert!(
            closed.effects().iter().any(|effect| matches!(
                effect,
                MobMachineEffect::MemberMaterializationReleased {
                    outcome: MemberMaterializationReleaseOutcome::Released,
                    ..
                }
            )),
            "the report says the registration was released"
        );
        assert!(
            closed
                .effects()
                .iter()
                .any(|effect| matches!(effect, MobMachineEffect::OwedMemberWakesRecorded)),
            "the report tells the owner a wake was recorded owed: {:?}",
            closed.effects()
        );
    }

    /// The two ends of a close are total: without a mark of the incarnation
    /// they name, each is accepted and changes nothing, and neither ends the
    /// mark of another incarnation.
    ///
    /// RED: let `EndMemberReleaseClose` end the member's mark whatever
    /// incarnation it names. An end for another incarnation ends the mark of
    /// the close that runs.
    #[test]
    fn the_ends_of_a_release_close_touch_only_their_own_mark() {
        let (mut authority, member, _epoch) = releasable_member("close-ends", 54);
        let unmarked = authority.state().clone();
        let closed = MobMachineMutator::apply(&mut authority, release_closed(&member))
            .expect("a closed report without a mark is accepted");
        assert!(
            closed.effects().is_empty(),
            "a closed report without a mark says nothing"
        );
        MobMachineMutator::apply(&mut authority, release_closed_nothing(&member))
            .expect("an end without a mark is accepted");
        assert_eq!(authority.state(), &unmarked);

        MobMachineMutator::apply(&mut authority, begin_release_close(&member))
            .expect("the close begins");
        let marked = authority.state().clone();
        let other = SeatedMember {
            identity: member.identity.clone(),
            runtime_id: AgentRuntimeId("close-ends:1".to_string()),
            session_id: member.session_id.clone(),
            fence_token: member.fence_token,
        };
        MobMachineMutator::apply(&mut authority, release_closed(&other))
            .expect("a closed report for another incarnation is accepted");
        MobMachineMutator::apply(&mut authority, release_closed_nothing(&other))
            .expect("an end for another incarnation is accepted");
        assert_eq!(
            authority.state(),
            &marked,
            "an end that names another incarnation leaves the mark and the member"
        );
    }

    /// The mark follows the phase. A drift takes the marked member from Live
    /// to Waking and ends the mark; the close's report of a closed
    /// registration then finds no mark and changes nothing, so the wake the
    /// drift opened goes on.
    ///
    /// RED: leave the drop of the mark out of the drift arm
    /// (`ClassifyMemberLiveMaterializationRevivable`). The mark outlives the
    /// Live phase, and the close's report makes the Waking member Dormant
    /// under its open wake attempt.
    #[test]
    fn a_drift_ends_the_mark_and_the_closed_report_then_changes_nothing() {
        let (mut authority, member, _epoch) = releasable_member("close-drift", 55);
        MobMachineMutator::apply(&mut authority, begin_release_close(&member))
            .expect("the close begins");
        authority
            .apply_signal(MobMachineSignal::ClassifyMemberLiveMaterialization {
                agent_identity: member.identity.clone(),
                observation: MemberLiveMaterializationObservationKind::DurableSnapshotPresent,
                reason: "a delivery observed the member missing".to_string(),
            })
            .expect("the drift arm reopens the Live member's wake");
        assert_eq!(
            residency(&authority, &member),
            Some(MemberMaterializationPhase::Waking)
        );
        assert!(
            !release_closing(&authority, &member),
            "the mark ends with the Live phase"
        );

        let waking = authority.state().clone();
        let closed = MobMachineMutator::apply(&mut authority, release_closed(&member))
            .expect("the closed report is accepted");
        assert!(closed.effects().is_empty());
        assert_eq!(
            authority.state(),
            &waking,
            "the closed report of a close whose mark ended changes nothing"
        );
    }

    /// A held identity (a respawn's preserved topology) respawned PLACED joins
    /// a Dormant local neighbour to a placed member through its kept edge.
    /// The placed begin records the neighbour owed (PlacedPeerWired) for the
    /// owner's retry timer and tells the owner so (OwedMemberWakesRecorded);
    /// the neighbour stays Dormant until that wake.
    #[test]
    fn a_held_identity_respawned_placed_owes_its_dormant_neighbour_a_wake() {
        let (mut held, identity, runtime_id, fence_token, session_id, member_edge, _, _) =
            seed_preserving_retirement_with_topology();
        held.apply_signal(MobMachineSignal::ObserveRuntimeRetired {
            agent_runtime_id: runtime_id.clone(),
            fence_token,
        })
        .expect("retire the old runtime while preserving topology");
        held.apply_signal(MobMachineSignal::ObserveMemberRetirementArchived {
            agent_identity: identity.clone(),
            agent_runtime_id: runtime_id,
            fence_token,
            generation: Generation(0),
            session_id: Some(session_id),
            disposal: MemberSessionDisposal::Archived,
            preserve_machine_topology: true,
        })
        .expect("the retirement keeps the topology for a successor");
        assert!(held.state().pending_respawn_topology.contains(&identity));
        assert!(held.state().wiring_edges.contains(&member_edge));

        let peer = AgentIdentity::from("surviving-peer");
        let peer_runtime = AgentRuntimeId::from("surviving-peer:0");
        let mut authority = MobMachineAuthority::recover_from_state(as_replayed_dormant(
            held.state().clone(),
            &peer,
            &peer_runtime,
        ))
        .expect("a replay-shaped Dormant neighbour recovers");
        let host = HostId("respawn-placed-host".to_string());
        authorize_remote_placed_spawn(&mut authority, &identity, &host, "spec-digest");
        let begin = MobMachineMutator::apply(
            &mut authority,
            begin_remote_placed_spawn_at(
                &identity,
                &host,
                &PlacedSpawnId("respawn-placed-spawn".to_string()),
                1,
            ),
        )
        .expect("the held identity's placed respawn begins");
        assert!(
            begin
                .effects()
                .iter()
                .any(|effect| matches!(effect, MobMachineEffect::OwedMemberWakesRecorded))
        );
        assert_eq!(
            authority.state().member_boot_obligation_owed.get(&peer),
            Some(&MemberBootObligationCause::PlacedPeerWired),
            "the Dormant neighbour of a placed member is owed a wake"
        );
        assert_eq!(
            authority.state().member_materialization.get(&peer),
            Some(&MemberMaterializationPhase::Dormant),
            "the owner's retry timer wakes it, not the begin"
        );
    }

    /// An edge whose trust realization failed is owed a repair while its
    /// members stay as they are. A later realization of the edge clears it,
    /// and so do unwiring the edge and an end's retirement. An unrealized
    /// outcome for an edge that is not repairable (not wired, or an end
    /// retiring) is a no-op.
    #[test]
    fn an_unrealized_edge_owes_a_repair_until_realized_unwired_or_retired() {
        let (mut authority, dormant) = dormant_member_authority("repair-dormant");
        let live = seat_live_member_with_endpoint(&mut authority, "repair-live", 52);
        let edge = WiringEdge::new(dormant.identity.clone(), live.identity.clone());
        let outcome = |authority: &mut MobMachineAuthority, realized: bool| {
            authority
                .apply_signal(MobMachineSignal::ResolveWiringEdgeRealization {
                    edge: edge.clone(),
                    realized,
                })
                .expect("an edge realization outcome is answered")
        };
        let records = |transition: &MobMachineTransition| {
            transition
                .effects()
                .iter()
                .any(|effect| matches!(effect, MobMachineEffect::OwedEdgeRepairsRecorded))
        };
        let wire = |authority: &mut MobMachineAuthority| {
            MobMachineMutator::apply(
                authority,
                MobMachineInput::WireMembers { edge: edge.clone() },
            )
            .expect("wire accepted");
        };

        assert!(
            !records(&outcome(&mut authority, false)),
            "an unwired edge owes no repair"
        );
        wire(&mut authority);
        assert!(records(&outcome(&mut authority, false)));
        assert!(authority.state().owed_edge_repairs.contains(&edge));
        outcome(&mut authority, true);
        assert!(
            !authority.state().owed_edge_repairs.contains(&edge),
            "a realization of the edge clears its repair"
        );

        outcome(&mut authority, false);
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::UnwireMembers { edge: edge.clone() },
        )
        .expect("unwire accepted");
        assert!(
            !authority.state().owed_edge_repairs.contains(&edge),
            "unwiring the edge clears its repair"
        );

        wire(&mut authority);
        outcome(&mut authority, false);
        MobMachineMutator::apply(
            &mut authority,
            retire_input(&dormant, Some(dormant.session_id.clone())),
        )
        .expect("the Dormant end's retirement is admitted");
        assert!(
            !records(&outcome(&mut authority, false)),
            "a retiring end is owed no new repair"
        );
        close_ingress_detach(&mut authority, &dormant);
        authority
            .apply_signal(archived_signal(&dormant))
            .expect("the archive terminates the retirement");
        assert!(
            authority.state().owed_edge_repairs.is_empty(),
            "the retired end's repairs go with it"
        );
    }

    /// The same for an external peer edge of a local member: owed while
    /// unrealized, cleared by a realization and by unwiring the edge.
    #[test]
    fn an_unrealized_external_edge_owes_a_repair_until_realized_or_unwired() {
        let mut authority = MobMachineAuthority::new();
        let member = seat_live_member_with_endpoint(&mut authority, "external-repair", 53);
        let edge = external_peer_edge_for_test("external-repair", "repair-peer");
        let key = ExternalPeerKey::new(member.identity.clone(), edge.endpoint.name.clone());
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::WireExternalPeer {
                key: key.clone(),
                edge: edge.clone(),
            },
        )
        .expect("the external edge is wired");
        let outcome = |authority: &mut MobMachineAuthority, realized: bool| {
            authority
                .apply_signal(MobMachineSignal::ResolveExternalEdgeRealization {
                    edge: edge.clone(),
                    realized,
                })
                .expect("an external edge realization outcome is answered")
        };
        let owed = outcome(&mut authority, false);
        assert!(
            owed.effects()
                .iter()
                .any(|effect| matches!(effect, MobMachineEffect::OwedEdgeRepairsRecorded))
        );
        assert!(authority.state().owed_external_edge_repairs.contains(&edge));
        outcome(&mut authority, true);
        assert!(authority.state().owed_external_edge_repairs.is_empty());
        outcome(&mut authority, false);
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::UnwireExternalPeer {
                key,
                edge: edge.clone(),
            },
        )
        .expect("the external edge is unwired");
        assert!(
            authority.state().owed_external_edge_repairs.is_empty(),
            "unwiring the external edge clears its repair"
        );
    }

    /// The routed binding refusal is fenced by the wake its request belongs
    /// to: a late refusal of an earlier attempt's request, or a spawn-era one
    /// (no attempt) while a wake is open, is a typed stale no-op that never
    /// ends the newer wake, and the refusal of the open attempt's request
    /// records the member Broken.
    #[test]
    fn a_stale_binding_refusal_never_ends_a_newer_wake() {
        let (mut authority, member) = dormant_member_authority("fenced-refusal");
        MobMachineMutator::apply(&mut authority, wake_input(&member.identity))
            .expect("the Dormant member wakes");
        let first = *authority
            .state()
            .member_wake_attempts
            .get(&member.identity)
            .expect("the wake opened an attempt");
        let bound = authority
            .apply_signal(MobMachineSignal::ResolveMemberRevivalBound {
                agent_identity: member.identity.clone(),
                attempt: first,
            })
            .expect("the wake's Bound step applies");
        assert!(bound.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::RequestRuntimeBinding { attempt, .. } if *attempt == Some(first)
        )));
        authority
            .apply_signal(MobMachineSignal::AbandonMemberWake {
                agent_identity: member.identity.clone(),
                attempt: first,
                kind: MemberWakeAbandonKind::Unsettled,
                reason: "the first wake timed out".to_string(),
            })
            .expect("the first wake is abandoned");
        MobMachineMutator::apply(&mut authority, wake_input(&member.identity))
            .expect("a newer wake opens");
        let second = *authority
            .state()
            .member_wake_attempts
            .get(&member.identity)
            .expect("the newer wake opened an attempt");
        let refusal = |attempt| MobMachineInput::ResolveRuntimeBindingRefusal {
            agent_identity: member.identity.clone(),
            agent_runtime_id: member.runtime_id.clone(),
            session_id: member.session_id.clone(),
            refusal_code: "binding_refused".to_string(),
            reason: "the runtime refused the binding".to_string(),
            attempt,
        };
        let is_stale = |transition: &MobMachineTransition| {
            transition
                .effects()
                .iter()
                .any(|effect| matches!(effect, MobMachineEffect::RuntimeBindingRefusalStale { .. }))
        };
        for late in [Some(first), None] {
            let stale = MobMachineMutator::apply(&mut authority, refusal(late))
                .expect("a refusal that belongs to no open wake is answered");
            assert!(is_stale(&stale), "{late:?} is answered stale");
            assert_eq!(
                authority.state().member_wake_attempts.get(&member.identity),
                Some(&second),
                "the late {late:?} refusal leaves the newer wake open"
            );
        }
        assert!(
            !authority
                .state()
                .member_restore_failures
                .contains_key(&member.identity)
        );
        MobMachineMutator::apply(&mut authority, refusal(Some(second)))
            .expect("the refusal of the open attempt's request applies");
        assert!(
            authority
                .state()
                .member_restore_failures
                .contains_key(&member.identity),
            "the open wake's refused binding records the member Broken"
        );
        assert!(
            !authority
                .state()
                .member_wake_attempts
                .contains_key(&member.identity)
        );
    }

    /// The forced destroy drops every spawn ladder with the members it
    /// drops: a ladder whose membership committed, its activation still
    /// owed, does not outlive its member, so
    /// `spawn_exec_membership_commit_requires_runtime` holds in Destroyed,
    /// and the late activation takes its Destroyed arm.
    ///
    /// RED: drop `spawn_exec_phase` from `DestroyFromAny`'s update: the
    /// destroyed mob keeps a ladder at MembershipCommitted for a member it no
    /// longer holds, and the invariant refuses the destroy (a debug build
    /// panics in it).
    #[test]
    fn the_forced_destroy_drops_a_committed_spawn_ladder() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity("forced-destroy-ladder".to_string());
        let runtime_id = AgentRuntimeId("forced-destroy-ladder:0".to_string());
        seed_membership_committed_member(&mut authority, &identity, &runtime_id);
        assert_eq!(
            authority.state().spawn_exec_phase.get(&identity),
            Some(&SpawnExecPhase::MembershipCommitted)
        );
        begin_completion_lifecycle_quiesce(
            &mut authority,
            PlacedCompletionLifecycleIntentKind::Destroy,
        );
        MobMachineMutator::apply(&mut authority, MobMachineInput::Destroy)
            .expect("the forced destroy completes");
        assert_eq!(authority.state().lifecycle_phase, MobPhase::Destroyed);
        assert!(authority.state().identity_to_runtime.is_empty());
        assert!(
            authority.state().spawn_exec_phase.is_empty(),
            "no spawn ladder outlives the destroy"
        );
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::CommitSpawnActivation {
                agent_identity: identity,
            },
        )
        .expect("the late activation takes its Destroyed arm");
        assert_eq!(authority.state().lifecycle_phase, MobPhase::Destroyed);
    }

    /// The two destroys leave the same state: from one pre-state, the forced
    /// destroy (`Destroy`) and the mob destroy (`DestroyMob`) clear the same
    /// member facts, so a live member's startup ladder and state marker
    /// outlive it in neither.
    ///
    /// RED: drop one of the aligned clears from `DestroyFromAny`'s update
    /// (the startup ladder sets, the member state markers, the restore
    /// failures or the remote retirement checkpoints): the forced destroy
    /// keeps that fact, and its state differs from the mob destroy's.
    #[test]
    fn the_forced_destroy_leaves_what_the_mob_destroy_leaves() {
        let mut authority = MobMachineAuthority::new();
        let member = seat_live_member_with_endpoint(&mut authority, "destroy-alignment", 41);
        begin_completion_lifecycle_quiesce(
            &mut authority,
            PlacedCompletionLifecycleIntentKind::Destroy,
        );
        assert!(
            !authority.state().member_state_markers.is_empty()
                || !authority
                    .state()
                    .member_startup_binding_requested
                    .is_empty()
                || !authority.state().member_startup_ready.is_empty(),
            "the live member holds facts both destroys clear"
        );
        let mut forced = authority.fork();
        MobMachineMutator::apply(&mut forced, MobMachineInput::Destroy)
            .expect("the forced destroy completes");
        authority
            .apply_signal(MobMachineSignal::DestroyMob {
                session_id: member.session_id.clone(),
            })
            .expect("the mob destroy completes");
        assert_eq!(
            forced.state(),
            authority.state(),
            "both destroys leave the same state"
        );
    }

    /// A forced destroy that drops in-flight rotation intents follows the
    /// destroy's admission, whose RotationSessionsAbandoned names each
    /// rotation's next session for the shell to archive.
    #[test]
    fn the_forced_destroy_follows_the_admission_that_abandons_rotation_sessions() {
        let mut authority = MobMachineAuthority::new();
        let member = seat_live_member_with_endpoint(&mut authority, "forced-destroy-rotation", 37);
        MobMachineMutator::apply(
            &mut authority,
            retire_input(&member, Some(member.session_id.clone())),
        )
        .expect("the rotation's retirement starts");
        let next_session = SessionId::from("forced-destroy-rotation-next");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::BeginMemberRotation {
                agent_identity: member.identity.clone(),
                agent_runtime_id: member.runtime_id.clone(),
                fence_token: member.fence_token,
                generation: Generation(0),
                session_id: next_session.clone(),
                peer_endpoint: None,
                session_archived: false,
                target: RotationTarget::FreshSession,
                profile_name: "test".to_string(),
            },
        )
        .expect("the rotation records its intent");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::AuthorizeSpawnProfile {
                agent_identity: member.identity.clone(),
                profile_name: "test".to_string(),
                model: "test-model".to_string(),
                profile_material_digest: "forced-destroy-profile-digest".to_string(),
                tool_config_digest: "test-tool-config-digest".to_string(),
                skills_digest: "test-skills-digest".to_string(),
                provider_params_digest: None,
                output_schema_digest: None,
                external_addressable: false,
                resolved_spec_digest: None,
            },
        )
        .expect("the rotation authorizes its next incarnation's profile");
        close_ingress_detach(&mut authority, &member);
        begin_completion_lifecycle_quiesce(
            &mut authority,
            PlacedCompletionLifecycleIntentKind::Destroy,
        );
        assert!(
            MobMachineMutator::apply(&mut authority, MobMachineInput::Destroy).is_err(),
            "a forced destroy never drops a rotation intent its admission did not abandon"
        );
        let admitted = authority
            .apply_signal(MobMachineSignal::AdmitDestroyCleanup)
            .expect("the mob admits its destroy");
        assert!(admitted.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::RotationSessionsAbandoned { rotations }
                if rotations.get(&member.identity) == Some(&next_session)
        )));
        MobMachineMutator::apply(&mut authority, MobMachineInput::Destroy)
            .expect("the admitted forced destroy completes");
        assert!(authority.state().member_rotation_session_ids.is_empty());
    }

    /// A rotation whose spec owes a kickoff re-seats the next incarnation with
    /// the kickoff recorded pending, so the kickoff is not lost across the
    /// rotation (a fresh seat still refuses one).
    #[test]
    fn a_rotation_that_owes_a_kickoff_records_it_pending() {
        let mut authority = MobMachineAuthority::new();
        let member = seat_live_member_with_endpoint(&mut authority, "kickoff-rotation", 35);
        MobMachineMutator::apply(
            &mut authority,
            retire_input(&member, Some(member.session_id.clone())),
        )
        .expect("the rotation's retirement starts");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::BeginMemberRotation {
                agent_identity: member.identity.clone(),
                agent_runtime_id: member.runtime_id.clone(),
                fence_token: member.fence_token,
                generation: Generation(0),
                session_id: SessionId::from("kickoff-rotation-next"),
                peer_endpoint: None,
                session_archived: false,
                target: RotationTarget::FreshSession,
                profile_name: "test".to_string(),
            },
        )
        .expect("the rotation records its intent");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::AuthorizeSpawnProfile {
                agent_identity: member.identity.clone(),
                profile_name: "test".to_string(),
                model: "test-model".to_string(),
                profile_material_digest: "kickoff-rotation-profile-digest".to_string(),
                tool_config_digest: "test-tool-config-digest".to_string(),
                skills_digest: "test-skills-digest".to_string(),
                provider_params_digest: None,
                output_schema_digest: None,
                external_addressable: false,
                resolved_spec_digest: None,
            },
        )
        .expect("the rotation authorizes its next incarnation's profile");
        close_ingress_detach(&mut authority, &member);
        let committed = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::CommitMemberRotation {
                agent_identity: member.identity.clone(),
                agent_runtime_id: member.runtime_id.clone(),
                fence_token: member.fence_token,
                generation: Generation(0),
                session_id: Some(member.session_id.clone()),
                disposal: MemberSessionDisposal::Archived,
                next_agent_runtime_id: AgentRuntimeId::from("kickoff-rotation:1"),
                next_fence_token: FenceToken(8),
                next_generation: Generation(1),
                runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                external_addressable: false,
                kickoff_owed: true,
                kickoff_objective_id: "rotation-objective".to_string(),
                definition_wiring_exempt: false,
            },
        )
        .expect("a rotation that owes a kickoff re-seats with the kickoff pending");
        let state = authority.state();
        assert_eq!(
            state.member_materialization.get(&member.identity),
            Some(&MemberMaterializationPhase::Dormant)
        );
        assert!(state.member_kickoff_pending.contains(&member.identity));
        assert_eq!(
            state
                .member_kickoff_objective_ids
                .get(&member.identity)
                .map(String::as_str),
            Some("rotation-objective")
        );
        assert!(committed.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::PersistKickoffUpdate {
                member_id,
                phase: KickoffPhase::Pending,
            } if member_id == &member.identity
        )));
    }

    /// The next incarnation's profile grant under a pending rotation.
    fn authorize_rotation_profile(authority: &mut MobMachineAuthority, member: &SeatedMember) {
        MobMachineMutator::apply(
            authority,
            MobMachineInput::AuthorizeSpawnProfile {
                agent_identity: member.identity.clone(),
                profile_name: "test".to_string(),
                model: "test-model".to_string(),
                profile_material_digest: "same-session-profile-digest".to_string(),
                tool_config_digest: "test-tool-config-digest".to_string(),
                skills_digest: "test-skills-digest".to_string(),
                provider_params_digest: None,
                output_schema_digest: None,
                external_addressable: false,
                resolved_spec_digest: None,
            },
        )
        .expect("the rotation authorizes its next incarnation's profile");
    }

    /// The terminal of `member`'s rotation, seating `next` at generation 1 on
    /// the member's session, with the retirement's `disposal`.
    fn same_session_commit(
        member: &SeatedMember,
        next: &AgentRuntimeId,
        disposal: MemberSessionDisposal,
    ) -> MobMachineInput {
        MobMachineInput::CommitMemberRotation {
            agent_identity: member.identity.clone(),
            agent_runtime_id: member.runtime_id.clone(),
            fence_token: member.fence_token,
            generation: Generation(0),
            session_id: Some(member.session_id.clone()),
            disposal,
            next_agent_runtime_id: next.clone(),
            next_fence_token: FenceToken(9),
            next_generation: Generation(1),
            runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
            external_addressable: false,
            kickoff_owed: false,
            kickoff_objective_id: String::new(),
            definition_wiring_exempt: false,
        }
    }

    /// A same-session rotation (a respawn) starts the incarnation's
    /// retirement on its kept binding in its own step and records itself with
    /// its target. While it stands, a releasing retirement and a plain
    /// archive are refused, and so is a terminal over a disposed session. Its
    /// terminal retires the incarnation and seats the next one Dormant on the
    /// same session in one step: the identity stays seated, bound, an entry
    /// and reachable at its endpoint, and both journal rows name the session.
    #[test]
    fn a_same_session_rotation_seats_the_next_incarnation_on_the_kept_session() {
        let mut authority = MobMachineAuthority::new();
        let member = seat_live_entry_member(&mut authority, "same-session-entry", 36);
        let endpoint = authority
            .state()
            .member_peer_endpoints
            .get(&member.identity)
            .cloned();
        assert!(endpoint.is_some(), "the member has its endpoint");
        let begun = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::BeginMemberRotation {
                agent_identity: member.identity.clone(),
                agent_runtime_id: member.runtime_id.clone(),
                fence_token: member.fence_token,
                generation: Generation(0),
                session_id: member.session_id.clone(),
                peer_endpoint: None,
                session_archived: false,
                target: RotationTarget::SameSession,
                profile_name: "test".to_string(),
            },
        )
        .expect("the same-session rotation starts the retirement and records itself");
        assert!(begun.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::AppendLifecycleJournal {
                kind: MobLifecycleJournalKind::MemberRetirementStartedPreservingBinding,
                ..
            }
        )));
        {
            let state = authority.state();
            assert_eq!(
                state.member_state_markers.get(&member.runtime_id),
                Some(&MobMemberState::Retiring)
            );
            assert!(
                state
                    .runtime_retire_archive_only
                    .contains(&member.runtime_id)
            );
            assert_eq!(
                state.member_session_bindings.get(&member.identity),
                Some(&member.session_id)
            );
            assert_eq!(
                state.member_rotation_session_ids.get(&member.identity),
                Some(&member.session_id)
            );
            assert_eq!(
                state.member_rotation_targets.get(&member.identity),
                Some(&RotationTarget::SameSession)
            );
        }
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                retire_input(&member, Some(member.session_id.clone())),
            )
            .is_err(),
            "a releasing re-drive never releases the kept binding"
        );
        assert!(
            authority.apply_signal(archived_signal(&member)).is_err(),
            "the plain archive waits for the rotation's own terminal"
        );
        authorize_rotation_profile(&mut authority, &member);
        let next = AgentRuntimeId::from("same-session-entry:1");
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                same_session_commit(&member, &next, MemberSessionDisposal::Archived),
            )
            .is_err(),
            "the terminal never seats the next incarnation on a disposed session"
        );
        let committed = MobMachineMutator::apply(
            &mut authority,
            same_session_commit(&member, &next, MemberSessionDisposal::KeptForSuccessor),
        )
        .expect("the terminal seats the next incarnation on the kept session");
        let state = authority.state();
        assert_eq!(state.identity_to_runtime.get(&member.identity), Some(&next));
        assert!(!state.live_runtime_ids.contains(&member.runtime_id));
        assert_eq!(
            state.member_session_bindings.get(&member.identity),
            Some(&member.session_id)
        );
        assert_eq!(
            state.member_peer_endpoints.get(&member.identity).cloned(),
            endpoint
        );
        assert_eq!(
            state.member_materialization.get(&member.identity),
            Some(&MemberMaterializationPhase::Dormant)
        );
        assert_eq!(
            state.identity_entry_origins.get(&member.identity),
            Some(&IdentityEntryOrigin::Declared),
            "the identity stays an entry"
        );
        assert!(
            !state
                .member_rotation_session_ids
                .contains_key(&member.identity)
        );
        assert!(!state.member_rotation_targets.contains_key(&member.identity));
        let journaled = committed
            .effects()
            .iter()
            .filter_map(|effect| match effect {
                MobMachineEffect::AppendLifecycleJournal {
                    kind, session_id, ..
                } => Some((*kind, session_id.clone())),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            journaled,
            vec![
                (
                    MobLifecycleJournalKind::MemberRetired,
                    Some(member.session_id.clone())
                ),
                (
                    MobLifecycleJournalKind::MemberSpawned,
                    Some(member.session_id.clone())
                ),
            ]
        );
    }

    /// A same-session successor under another role keeps the member's
    /// session and key but runs under the new role's comms name. Its start
    /// records the member's own peer id under that name, and refuses an
    /// endpoint for a successor under the member's own role or under another
    /// key. Its terminal ends the member's edges, installs that endpoint and
    /// records the new role; a successor under the member's own role keeps
    /// the member's endpoint and edges
    /// (`a_same_session_rotation_seats_the_next_incarnation_on_the_kept_session`).
    ///
    /// RED: keep the member's endpoint and edges in the same-session
    /// terminal whatever the role (drop its role-change branch): the
    /// successor's durable endpoint keeps the old role's name, which its
    /// wake under the new role refuses, and the edge stays.
    #[test]
    fn a_same_session_successor_under_another_role_takes_its_key_under_the_new_name() {
        let mut authority = MobMachineAuthority::new();
        let member = seat_live_entry_member(&mut authority, "role-move-entry", 38);
        let peer = seat_live_entry_member(&mut authority, "role-move-peer", 39);
        let edge = WiringEdge::new(member.identity.clone(), peer.identity.clone());
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::WireMembers { edge: edge.clone() },
        )
        .expect("the members are wired");
        let moved = test_member_peer_endpoint("role-move-entry-lead", [38; 32]);
        let begin = |peer_endpoint: Option<MemberPeerEndpoint>, profile: &str| {
            MobMachineInput::BeginMemberRotation {
                agent_identity: member.identity.clone(),
                agent_runtime_id: member.runtime_id.clone(),
                fence_token: member.fence_token,
                generation: Generation(0),
                session_id: member.session_id.clone(),
                peer_endpoint,
                session_archived: false,
                target: RotationTarget::SameSession,
                profile_name: profile.to_string(),
            }
        };
        assert!(
            MobMachineMutator::apply(&mut authority.fork(), begin(Some(moved.clone()), "test"))
                .is_err(),
            "a successor under the member's own role names no endpoint"
        );
        assert!(
            MobMachineMutator::apply(
                &mut authority.fork(),
                begin(
                    Some(test_member_peer_endpoint("role-move-entry-lead", [7; 32])),
                    "lead"
                ),
            )
            .is_err(),
            "a successor under another role keeps the member's key"
        );
        MobMachineMutator::apply(&mut authority, begin(Some(moved.clone()), "lead"))
            .expect("the start records the member's key under the new role's name");
        assert_eq!(
            authority
                .state()
                .member_rotation_peer_endpoints
                .get(&member.identity),
            Some(&moved)
        );
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::AuthorizeSpawnProfile {
                agent_identity: member.identity.clone(),
                profile_name: "lead".to_string(),
                model: "test-model".to_string(),
                profile_material_digest: "role-move-profile-digest".to_string(),
                tool_config_digest: "test-tool-config-digest".to_string(),
                skills_digest: "test-skills-digest".to_string(),
                provider_params_digest: None,
                output_schema_digest: None,
                external_addressable: false,
                resolved_spec_digest: None,
            },
        )
        .expect("the rotation authorizes its next incarnation's role");
        let next = AgentRuntimeId::from("role-move-entry:1");
        MobMachineMutator::apply(
            &mut authority,
            same_session_commit(&member, &next, MemberSessionDisposal::KeptForSuccessor),
        )
        .expect("the terminal seats the successor under its role on the kept session");
        let state = authority.state();
        assert_eq!(state.identity_to_runtime.get(&member.identity), Some(&next));
        assert_eq!(
            state.member_session_bindings.get(&member.identity),
            Some(&member.session_id),
            "the successor keeps the member's session"
        );
        assert_eq!(
            state.member_peer_endpoints.get(&member.identity),
            Some(&moved),
            "the successor's endpoint is the member's key under the new name"
        );
        assert_eq!(
            state.member_peer_ids.get(&member.identity),
            Some(&moved.peer_id)
        );
        assert!(
            !state.wiring_edges.contains(&edge),
            "the member's edges end with the role it ran under"
        );
        assert_eq!(
            state
                .member_profile_names
                .get(&member.identity)
                .map(String::as_str),
            Some("lead")
        );
        assert_ne!(
            state.member_boot_obligation_owed.get(&member.identity),
            Some(&MemberBootObligationCause::EndpointPending),
            "the successor has its endpoint"
        );
    }

    /// `member`'s same-session rotation started under `profile`, recording
    /// `peer_endpoint`.
    fn same_session_begin(
        member: &SeatedMember,
        peer_endpoint: Option<MemberPeerEndpoint>,
        profile: &str,
    ) -> MobMachineInput {
        MobMachineInput::BeginMemberRotation {
            agent_identity: member.identity.clone(),
            agent_runtime_id: member.runtime_id.clone(),
            fence_token: member.fence_token,
            generation: Generation(0),
            session_id: member.session_id.clone(),
            peer_endpoint,
            session_archived: false,
            target: RotationTarget::SameSession,
            profile_name: profile.to_string(),
        }
    }

    /// The profile grant of `member`'s next incarnation under `role`.
    fn authorize_rotation_role(
        authority: &mut MobMachineAuthority,
        member: &SeatedMember,
        role: &str,
    ) {
        MobMachineMutator::apply(
            authority,
            MobMachineInput::AuthorizeSpawnProfile {
                agent_identity: member.identity.clone(),
                profile_name: role.to_string(),
                model: "test-model".to_string(),
                profile_material_digest: "started-role-profile-digest".to_string(),
                tool_config_digest: "test-tool-config-digest".to_string(),
                skills_digest: "test-skills-digest".to_string(),
                provider_params_digest: None,
                output_schema_digest: None,
                external_addressable: false,
                resolved_spec_digest: None,
            },
        )
        .expect("the rotation authorizes its next incarnation's role");
    }

    /// The role `member`'s rotation started with, as MobMachine holds it.
    fn started_role(authority: &MobMachineAuthority, member: &SeatedMember) -> Option<String> {
        authority
            .state()
            .member_rotation_profile_names
            .get(&member.identity)
            .cloned()
    }

    /// A same-session successor under another role whose rotation recorded
    /// no endpoint (a member on network comms, whose successor's first wake
    /// registers one): the start records the role it starts with, and its
    /// terminal takes the role change from that role. The member's edges
    /// end, its endpoint and peer id go, the successor owes its endpoint,
    /// and the rotation's facts, the started role among them, end.
    ///
    /// RED: drop the terminal's removal of the member's endpoint when the
    /// rotation recorded none: the successor keeps the old role's endpoint
    /// and owes nothing.
    #[test]
    fn a_same_session_role_change_with_no_recorded_endpoint_owes_its_endpoint() {
        let mut authority = MobMachineAuthority::new();
        let member = seat_live_entry_member(&mut authority, "network-role-move", 40);
        let peer = seat_live_entry_member(&mut authority, "network-role-peer", 41);
        let edge = WiringEdge::new(member.identity.clone(), peer.identity.clone());
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::WireMembers { edge: edge.clone() },
        )
        .expect("the members are wired");
        MobMachineMutator::apply(&mut authority, same_session_begin(&member, None, "lead"))
            .expect("a role change starts with no endpoint of its own");
        assert_eq!(
            started_role(&authority, &member).as_deref(),
            Some("lead"),
            "the start records the role it starts with"
        );
        assert!(
            !authority
                .state()
                .member_rotation_peer_endpoints
                .contains_key(&member.identity)
        );
        authorize_rotation_role(&mut authority, &member, "lead");
        let next = AgentRuntimeId::from("network-role-move:1");
        MobMachineMutator::apply(
            &mut authority,
            same_session_commit(&member, &next, MemberSessionDisposal::KeptForSuccessor),
        )
        .expect("the terminal seats the successor under the started role");
        let state = authority.state();
        assert_eq!(state.identity_to_runtime.get(&member.identity), Some(&next));
        assert_eq!(
            state.member_session_bindings.get(&member.identity),
            Some(&member.session_id),
            "the successor keeps the member's session"
        );
        assert_eq!(
            state
                .member_profile_names
                .get(&member.identity)
                .map(String::as_str),
            Some("lead")
        );
        assert!(
            !state.wiring_edges.contains(&edge),
            "the member's edges end with the role it ran under"
        );
        assert!(
            !state.member_peer_endpoints.contains_key(&member.identity)
                && !state.member_peer_ids.contains_key(&member.identity),
            "the old role's endpoint goes"
        );
        assert_eq!(
            state.member_boot_obligation_owed.get(&member.identity),
            Some(&MemberBootObligationCause::EndpointPending),
            "the successor owes its endpoint until its first wake registers one"
        );
        assert!(
            !state.member_rotation_targets.contains_key(&member.identity)
                && !state
                    .member_rotation_profile_names
                    .contains_key(&member.identity),
            "the terminal ends the rotation's facts, its started role among them"
        );
    }

    /// Every terminal of a same-session rotation seats the role the rotation
    /// started with: a grant of any other role is refused, whether it
    /// returns to the member's own role after a start under another (with
    /// the member's key recorded under the new name, or with no endpoint),
    /// takes another role after a start under the member's own, or names a
    /// third role. The start's retirement prepared the member's topology for
    /// the started role (unwired its peers' trust for another role, kept it
    /// for its own), so a grant of the started role then commits it.
    ///
    /// RED: drop `grant_takes_the_started_role` from the same-session
    /// terminals: each refused grant commits, seating a role the rotation
    /// did not start with.
    #[test]
    fn a_same_session_terminal_seats_only_the_role_its_rotation_started_with() {
        for (label, started, records_key, granted) in [
            (
                "the own role after a start under another, key recorded",
                "lead",
                true,
                "test",
            ),
            (
                "the own role after a start under another, no endpoint",
                "lead",
                false,
                "test",
            ),
            (
                "another role after a start under the own role",
                "test",
                false,
                "lead",
            ),
            ("a third role", "lead", true, "reviewer"),
        ] {
            let mut authority = MobMachineAuthority::new();
            let member = seat_live_entry_member(&mut authority, "started-role-entry", 42);
            let endpoint =
                records_key.then(|| test_member_peer_endpoint("started-role-entry-lead", [42; 32]));
            MobMachineMutator::apply(
                &mut authority,
                same_session_begin(&member, endpoint, started),
            )
            .unwrap_or_else(|error| panic!("{label}: the rotation starts: {error:?}"));
            assert_eq!(
                started_role(&authority, &member).as_deref(),
                Some(started),
                "{label}: the start records the role it starts with"
            );
            authorize_rotation_role(&mut authority, &member, granted);
            let next = AgentRuntimeId::from("started-role-entry:1");
            assert!(
                MobMachineMutator::apply(
                    &mut authority,
                    same_session_commit(&member, &next, MemberSessionDisposal::KeptForSuccessor),
                )
                .is_err(),
                "{label}: the terminal refuses a grant of another role than the started one"
            );
            assert_eq!(
                authority.state().identity_to_runtime.get(&member.identity),
                Some(&member.runtime_id),
                "{label}: the refused terminal leaves the member as it was"
            );
            authorize_rotation_role(&mut authority, &member, started);
            MobMachineMutator::apply(
                &mut authority,
                same_session_commit(&member, &next, MemberSessionDisposal::KeptForSuccessor),
            )
            .unwrap_or_else(|error| panic!("{label}: the started role commits: {error:?}"));
            let state = authority.state();
            assert_eq!(
                state
                    .member_profile_names
                    .get(&member.identity)
                    .map(String::as_str),
                Some(started),
                "{label}: the successor runs under the started role"
            );
            assert_eq!(started_role(&authority, &member), None, "{label}");
        }
    }

    /// The replay of a same-session rotation's start row records the role
    /// the rotation started with, under the start's own guards: an endpoint
    /// only for a successor under another role, and only under the member's
    /// own peer id. The recovered rotation's terminal then seats that role
    /// only: a grant of the member's own role is refused, and the started
    /// role's commits with the endpoint the row recorded.
    ///
    /// RED: drop the replay arm's record of the started role: the recovered
    /// rotation holds none, so its terminal refuses the started role's grant
    /// too.
    #[test]
    fn a_recovered_same_session_rotation_keeps_the_starts_guards_and_its_role() {
        let mut authority = MobMachineAuthority::new();
        let member = seat_live_member_with_endpoint(&mut authority, "recovered-role-move", 43);
        authority
            .apply_signal(MobMachineSignal::RecoverRosterMemberRetirementStarted {
                agent_identity: member.identity.clone(),
                agent_runtime_id: member.runtime_id.clone(),
                generation: Generation(0),
                releasing: None,
                session_id: Some(member.session_id.clone()),
                retiring_peer_endpoint: None,
                preserve_machine_topology: false,
            })
            .expect("replay restores the retirement start");
        let moved = test_member_peer_endpoint("recovered-role-move-lead", [43; 32]);
        let recover = |peer_endpoint: Option<MemberPeerEndpoint>, profile: &str| {
            MobMachineSignal::RecoverMemberRotationIntent {
                agent_identity: member.identity.clone(),
                agent_runtime_id: member.runtime_id.clone(),
                target: RotationTarget::SameSession,
                session_id: member.session_id.clone(),
                peer_endpoint,
                profile_name: profile.to_string(),
            }
        };
        assert!(
            authority
                .fork()
                .apply_signal(recover(Some(moved.clone()), "test"))
                .is_err(),
            "a replayed successor under the member's own role names no endpoint"
        );
        assert!(
            authority
                .fork()
                .apply_signal(recover(
                    Some(test_member_peer_endpoint(
                        "recovered-role-move-lead",
                        [7; 32]
                    )),
                    "lead"
                ))
                .is_err(),
            "a replayed successor under another role keeps the member's key"
        );
        authority
            .apply_signal(recover(Some(moved.clone()), "lead"))
            .expect("the replay records the role move");
        assert_eq!(
            started_role(&authority, &member).as_deref(),
            Some("lead"),
            "the replay records the role the rotation started with"
        );
        authorize_rotation_role(&mut authority, &member, "test");
        let next = AgentRuntimeId::from("recovered-role-move:1");
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                same_session_commit(&member, &next, MemberSessionDisposal::KeptForSuccessor),
            )
            .is_err(),
            "the recovered rotation's terminal refuses the member's own role"
        );
        authorize_rotation_role(&mut authority, &member, "lead");
        MobMachineMutator::apply(
            &mut authority,
            same_session_commit(&member, &next, MemberSessionDisposal::KeptForSuccessor),
        )
        .expect("the recovered rotation's terminal seats the started role");
        let state = authority.state();
        assert_eq!(
            state.member_peer_endpoints.get(&member.identity),
            Some(&moved),
            "the successor takes the endpoint the row recorded"
        );
        assert_eq!(
            state
                .member_profile_names
                .get(&member.identity)
                .map(String::as_str),
            Some("lead")
        );
    }

    /// The replay of a rotation's start row records the rotation again, on
    /// the Retiring incarnation the row's replay restored and only there, so
    /// the rotation's own terminal finishes it with no host record while the
    /// plain archive waits.
    #[test]
    fn a_recovered_rotation_is_finished_by_its_own_terminal() {
        let mut authority = MobMachineAuthority::new();
        let member = seat_live_member_with_endpoint(&mut authority, "recovered-rotation", 37);
        let recover = |target: RotationTarget, session_id: &SessionId| {
            MobMachineSignal::RecoverMemberRotationIntent {
                agent_identity: member.identity.clone(),
                agent_runtime_id: member.runtime_id.clone(),
                target,
                session_id: session_id.clone(),
                peer_endpoint: None,
                profile_name: "test".to_string(),
            }
        };
        assert!(
            authority
                .apply_signal(recover(RotationTarget::SameSession, &member.session_id))
                .is_err(),
            "no rotation is recorded for an incarnation that is not Retiring"
        );
        authority
            .apply_signal(MobMachineSignal::RecoverRosterMemberRetirementStarted {
                agent_identity: member.identity.clone(),
                agent_runtime_id: member.runtime_id.clone(),
                generation: Generation(0),
                releasing: None,
                session_id: Some(member.session_id.clone()),
                retiring_peer_endpoint: None,
                preserve_machine_topology: false,
            })
            .expect("replay restores the retirement start");
        assert!(
            authority
                .apply_signal(recover(RotationTarget::FreshSession, &member.session_id))
                .is_err(),
            "a FreshSession rotation names a new session"
        );
        authority
            .apply_signal(recover(RotationTarget::SameSession, &member.session_id))
            .expect("replay records the same-session rotation again");
        assert_eq!(
            authority
                .state()
                .member_rotation_targets
                .get(&member.identity),
            Some(&RotationTarget::SameSession)
        );
        assert!(
            authority.apply_signal(archived_signal(&member)).is_err(),
            "the plain archive waits for the recovered rotation's terminal"
        );
        authorize_rotation_profile(&mut authority, &member);
        let next = AgentRuntimeId::from("recovered-rotation:1");
        MobMachineMutator::apply(
            &mut authority,
            same_session_commit(&member, &next, MemberSessionDisposal::KeptForSuccessor),
        )
        .expect("the recovered rotation's own terminal finishes it");
        assert_eq!(
            authority.state().identity_to_runtime.get(&member.identity),
            Some(&next)
        );
    }

    #[test]
    fn only_the_live_registration_named_by_a_build_edit_fences_delivery() {
        let mut authority = MobMachineAuthority::new();
        let member = seat_live_member_with_endpoint(&mut authority, "build-delivery", 39);
        let before = authority.state().clone();
        for build_release_owed in [false, true] {
            for registered in [false, true] {
                let verdict = MobMachineMutator::apply(
                    &mut authority,
                    MobMachineInput::ClassifyMemberBuildDelivery {
                        agent_identity: member.identity.clone(),
                        build_release_owed,
                        registered,
                    },
                )
                .expect("build delivery answers every registration observation");
                assert!(matches!(
                    verdict.effects(),
                    [MobMachineEffect::MemberBuildDeliveryClassified {
                        agent_identity,
                        release_pending,
                    }] if agent_identity == &member.identity
                        && *release_pending == (build_release_owed && registered)
                ));
                assert_eq!(authority.state(), &before);
            }
        }
    }

    /// A scoped release names the incarnation it means: a scope that is the
    /// member's current incarnation on its current session gets the member's
    /// release verdict, and any other (a retired incarnation's, a stale
    /// fence, another session) answers Stale.
    #[test]
    fn a_scoped_release_of_another_incarnation_is_stale() {
        let mut authority = MobMachineAuthority::new();
        let member = seat_live_member_with_endpoint(&mut authority, "scoped-release", 38);
        let verdict = |authority: &mut MobMachineAuthority,
                       scope: Option<(AgentRuntimeId, FenceToken, SessionId)>,
                       has_dependents_for_edit| {
            let (runtime_id, fence_token, session_id) = match scope {
                Some((runtime_id, fence_token, session_id)) => {
                    (Some(runtime_id), Some(fence_token), Some(session_id))
                }
                None => (None, None, None),
            };
            MobMachineMutator::apply(
                authority,
                MobMachineInput::ClassifyMemberRelease {
                    agent_identity: member.identity.clone(),
                    scope_agent_runtime_id: runtime_id,
                    scope_fence_token: fence_token,
                    scope_session_id: session_id,
                    has_dependents_for_edit,
                },
            )
            .expect("the release verdict answers every scope")
            .effects()
            .iter()
            .find_map(|effect| match effect {
                MobMachineEffect::MemberReleaseClassified { verdict, .. } => Some(*verdict),
                _ => None,
            })
            .expect("the verdict is emitted")
        };
        let unscoped = verdict(&mut authority, None, false);
        assert_ne!(unscoped, MemberReleaseVerdict::Stale);
        let current = (
            member.runtime_id.clone(),
            member.fence_token,
            member.session_id.clone(),
        );
        let before = authority.state().clone();
        assert_eq!(
            verdict(&mut authority, Some(current.clone()), true),
            MemberReleaseVerdict::OperationOwnerInUse,
            "a live edit cannot end other members' operation owner"
        );
        assert_eq!(authority.state(), &before);
        assert_eq!(
            verdict(&mut authority, Some(current), false),
            unscoped,
            "the current incarnation's scope gets the member's own verdict"
        );
        for (runtime_id, fence_token, session_id) in [
            (
                AgentRuntimeId::from("scoped-release:7"),
                member.fence_token,
                member.session_id.clone(),
            ),
            (
                member.runtime_id.clone(),
                FenceToken(member.fence_token.0 + 1),
                member.session_id.clone(),
            ),
            (
                member.runtime_id.clone(),
                member.fence_token,
                SessionId::from("scoped-release-other-session"),
            ),
        ] {
            for dependents in [false, true] {
                let scope = (runtime_id.clone(), fence_token, session_id.clone());
                assert_eq!(
                    verdict(&mut authority, Some(scope), dependents),
                    MemberReleaseVerdict::Stale
                );
            }
        }
    }

    /// A seat owes no kickoff. A spec that owes one spawns
    /// embodied, so the machine refuses a seat that would owe one.
    #[test]
    fn a_seat_that_owes_a_kickoff_is_refused() {
        let identity = AgentIdentity::from("kickoff-seat");
        let runtime_id = AgentRuntimeId::from("kickoff-seat:0");
        let session_id = SessionId::from("kickoff-seat-session");
        let profile_material_digest = "kickoff-seat-profile-digest".to_string();
        let mut authority = MobMachineAuthority::new();
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::AuthorizeSpawnProfile {
                agent_identity: identity.clone(),
                profile_name: "test".to_string(),
                model: "test-model".to_string(),
                profile_material_digest: profile_material_digest.clone(),
                tool_config_digest: "test-tool-config-digest".to_string(),
                skills_digest: "test-skills-digest".to_string(),
                provider_params_digest: None,
                output_schema_digest: None,
                external_addressable: true,
                resolved_spec_digest: None,
            },
        )
        .expect("the seat's profile is authorized");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::BeginSpawnExec {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id.clone(),
                fence_token: FenceToken(7),
                generation: Generation(0),
                profile_material_digest,
                external_addressable: true,
                runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                bridge_session_id: Some(session_id.clone()),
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
            },
        )
        .expect("the seat opens the spawn ladder");
        let seat = |kickoff_owed| MobMachineInput::CommitDormantSeat {
            agent_identity: identity.clone(),
            agent_runtime_id: runtime_id.clone(),
            fence_token: FenceToken(7),
            generation: Generation(0),
            external_addressable: true,
            runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
            bridge_session_id: session_id.clone(),
            member_peer_endpoint: None,
            session_archived: false,
            kickoff_owed,
            session_unborn: true,
            fresh_launch: true,
            definition_wiring_exempt: false,
        };
        assert!(
            MobMachineMutator::apply(&mut authority, seat(true)).is_err(),
            "a seat that owes a kickoff is refused"
        );
        MobMachineMutator::apply(&mut authority, seat(false))
            .expect("a seat that owes no kickoff commits");
        assert_eq!(
            authority.state().member_materialization.get(&identity),
            Some(&MemberMaterializationPhase::Dormant)
        );
        assert!(
            authority
                .state()
                .member_seat_session_unborn
                .contains(&identity),
            "a fresh launch's seat builds nothing: its session is unborn"
        );
    }

    fn replay_seat_session(member: &SeatedMember, unborn: bool) -> MobMachineSignal {
        MobMachineSignal::RecoverMemberSeatSession {
            agent_identity: member.identity.clone(),
            agent_runtime_id: member.runtime_id.clone(),
            unborn,
        }
    }

    /// A replay-shaped Dormant member whose seat row marks its session
    /// unborn: a fresh launch's seat that never woke before the restart.
    fn unborn_member_authority(name: &str) -> (MobMachineAuthority, SeatedMember) {
        let (mut authority, member) = dormant_member_authority(name);
        authority
            .apply_signal(replay_seat_session(&member, true))
            .expect("the seat's row marks its session unborn");
        assert!(
            authority
                .state()
                .member_seat_session_unborn
                .contains(&member.identity)
        );
        assert!(
            authority
                .state()
                .unborn_seat_sessions
                .contains(&member.session_id),
            "the seat's row records its session as never created"
        );
        (authority, member)
    }

    fn open_wake_attempt(authority: &mut MobMachineAuthority, identity: &AgentIdentity) -> u64 {
        MobMachineMutator::apply(authority, wake_input(identity)).expect("the member wakes");
        *authority
            .state()
            .member_wake_attempts
            .get(identity)
            .expect("the wake opened an attempt")
    }

    /// An unborn seat has no session to restore: the plain Bound step is
    /// refused and only the fresh create binds it. That step requests the
    /// runtime binding for the wake's attempt, clears the fact and asks the
    /// owner to journal the birth; the wake then closes Live as any other.
    #[test]
    fn an_unborn_seat_binds_only_through_the_fresh_create() {
        let (mut authority, member) = unborn_member_authority("unborn-seat");
        let attempt = open_wake_attempt(&mut authority, &member.identity);
        assert!(
            authority
                .apply_signal(MobMachineSignal::ResolveMemberRevivalBound {
                    agent_identity: member.identity.clone(),
                    attempt,
                })
                .is_err(),
            "a session that was never created is never restored"
        );
        let created = authority
            .apply_signal(MobMachineSignal::ResolveMemberRevivalSessionCreated {
                agent_identity: member.identity.clone(),
                attempt,
            })
            .expect("the fresh create binds the unborn seat");
        assert!(created.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::RequestRuntimeBinding {
                agent_runtime_id,
                session_id,
                attempt: Some(bound_attempt),
                ..
            } if agent_runtime_id == &member.runtime_id
                && session_id == &member.session_id
                && *bound_attempt == attempt
        )));
        assert!(created.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::PersistMemberSeatSessionBorn {
                agent_identity,
                agent_runtime_id,
                session_id,
            } if agent_identity == &member.identity
                && agent_runtime_id == &member.runtime_id
                && session_id == &member.session_id
        )));
        assert!(
            !authority
                .state()
                .member_seat_session_unborn
                .contains(&member.identity)
        );
        assert!(
            !authority
                .state()
                .unborn_seat_sessions
                .contains(&member.session_id)
        );
        assert!(
            authority
                .state()
                .member_wake_bound
                .contains(&member.identity)
        );
        authority
            .apply_signal(MobMachineSignal::ResolveMemberRevivalSucceeded {
                agent_identity: member.identity.clone(),
                attempt,
            })
            .expect("the created session's wake closes Live");
        assert_eq!(
            authority
                .state()
                .member_materialization
                .get(&member.identity),
            Some(&MemberMaterializationPhase::Live)
        );
    }

    /// A member whose session was created before (here a recovered member)
    /// never takes the fresh create: a missing session of its takes the
    /// successor search, else Broken. Its wake restores its session through
    /// the plain Bound step.
    #[test]
    fn a_born_member_never_takes_the_fresh_create() {
        let (mut authority, member) = dormant_member_authority("born-member");
        let attempt = open_wake_attempt(&mut authority, &member.identity);
        assert!(
            authority
                .apply_signal(MobMachineSignal::ResolveMemberRevivalSessionCreated {
                    agent_identity: member.identity.clone(),
                    attempt,
                })
                .is_err(),
            "only an unborn seat's session is created afresh"
        );
        authority
            .apply_signal(MobMachineSignal::ResolveMemberRevivalBound {
                agent_identity: member.identity.clone(),
                attempt,
            })
            .expect("the born member's wake restores its session");
    }

    /// Replay restores the fact from the seat's rows before the boot plan is
    /// sealed: the seat's row marks the session unborn, the row of its
    /// creation marks it born. While it is unborn a missing durable session is
    /// no restore failure; once born the member is classified Broken for it.
    /// After the seal no replay row applies.
    #[test]
    fn replay_restores_the_seat_session_fact_before_the_seal() {
        let (mut authority, member) = unborn_member_authority("unborn-replay");
        let missing = MobMachineSignal::ClassifyMemberLiveMaterialization {
            agent_identity: member.identity.clone(),
            observation: MemberLiveMaterializationObservationKind::DurableSnapshotMissing,
            reason: "the durable session is missing".to_string(),
        };
        assert!(
            authority.apply_signal(missing.clone()).is_err(),
            "an unborn seat's missing session is no restore failure"
        );
        authority
            .apply_signal(replay_seat_session(&member, false))
            .expect("the creation row marks the session born");
        assert!(
            !authority
                .state()
                .member_seat_session_unborn
                .contains(&member.identity)
        );
        assert!(
            !authority
                .state()
                .unborn_seat_sessions
                .contains(&member.session_id)
        );
        MobMachineMutator::apply(&mut authority, MobMachineInput::SealBootMaterializationPlan)
            .expect("the seal admits the Dormant member");
        assert!(
            authority
                .apply_signal(replay_seat_session(&member, true))
                .is_err(),
            "no replay row applies after the seal"
        );
        authority
            .apply_signal(missing)
            .expect("a born member's missing session is classified");
        assert!(
            !authority
                .state()
                .member_materialization
                .contains_key(&member.identity),
            "the born member is Broken"
        );
    }

    /// Under the verified restore policy the boot plan verifies a Dormant
    /// member's durable session; an unborn seat has none yet, so it stays
    /// Dormant unverified until its first wake creates the session.
    #[test]
    fn an_unborn_seat_is_not_verified_at_boot() {
        let planned = |name: &str, unborn: bool, verdict: BootMaterializationKind| {
            let (mut authority, member) = dormant_member_authority(name);
            authority
                .apply_signal(replay_seat_session(&member, unborn))
                .expect("the seat's rows replay");
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::SeedMemberResidency {
                    policy: MemberRestorePolicyKind::OnDemandVerified,
                    composition_authority: CompositionAuthorityKind::Authoritative,
                    host_pending: std::collections::BTreeSet::new(),
                },
            )
            .expect("the build seeds the verified restore policy");
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::PlanBootMaterialization {
                    agent_identity: member.identity.clone(),
                    obligation: MemberRecoveryObligationKind::None,
                    host_required: false,
                    orchestrator_notified: false,
                },
            )
            .expect("the boot plan answers")
            .effects()
            .iter()
            .any(|effect| {
                matches!(
                    effect,
                    MobMachineEffect::BootMaterializationPlanned { verdict: answered, .. }
                        if *answered == verdict
                )
            })
        };
        assert!(planned(
            "verified-born",
            false,
            BootMaterializationKind::VerifyThenDormant
        ));
        assert!(planned(
            "verified-unborn",
            true,
            BootMaterializationKind::StayDormant
        ));
    }

    /// An unborn seat that leaves before its first wake takes the fact with
    /// it: the archive unseats the member and clears it.
    #[test]
    fn an_unborn_seat_archived_before_its_first_wake_clears_the_fact() {
        let (mut authority, member) = unborn_member_authority("unborn-archived");
        MobMachineMutator::apply(
            &mut authority,
            retire_input(&member, Some(member.session_id.clone())),
        )
        .expect("the unborn seat's retirement is admitted");
        close_ingress_detach(&mut authority, &member);
        authority
            .apply_signal(archived_signal(&member))
            .expect("the session archive terminates the retirement");
        assert!(
            !authority
                .state()
                .identity_to_runtime
                .contains_key(&member.identity)
        );
        assert!(authority.state().member_seat_session_unborn.is_empty());
        assert!(
            authority
                .state()
                .unborn_seat_sessions
                .contains(&member.session_id),
            "the never-created session's record outlives the member"
        );
    }

    /// A rotation seats its next incarnation on a new session that does not
    /// exist yet: the next incarnation is unborn, and its first wake binds
    /// only through the fresh create of that session.
    #[test]
    fn a_rotation_seats_its_next_incarnation_unborn() {
        let mut authority = MobMachineAuthority::new();
        let member = seat_live_member_with_endpoint(&mut authority, "unborn-rotation", 37);
        let next_session = SessionId::from("unborn-rotation-next");
        let next_runtime = AgentRuntimeId::from("unborn-rotation:1");
        MobMachineMutator::apply(
            &mut authority,
            retire_input(&member, Some(member.session_id.clone())),
        )
        .expect("the rotation's retirement starts");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::BeginMemberRotation {
                agent_identity: member.identity.clone(),
                agent_runtime_id: member.runtime_id.clone(),
                fence_token: member.fence_token,
                generation: Generation(0),
                session_id: next_session.clone(),
                peer_endpoint: None,
                session_archived: false,
                target: RotationTarget::FreshSession,
                profile_name: "test".to_string(),
            },
        )
        .expect("the rotation records its intent");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::AuthorizeSpawnProfile {
                agent_identity: member.identity.clone(),
                profile_name: "test".to_string(),
                model: "test-model".to_string(),
                profile_material_digest: "unborn-rotation-profile-digest".to_string(),
                tool_config_digest: "test-tool-config-digest".to_string(),
                skills_digest: "test-skills-digest".to_string(),
                provider_params_digest: None,
                output_schema_digest: None,
                external_addressable: false,
                resolved_spec_digest: None,
            },
        )
        .expect("the rotation authorizes its next incarnation's profile");
        close_ingress_detach(&mut authority, &member);
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::CommitMemberRotation {
                agent_identity: member.identity.clone(),
                agent_runtime_id: member.runtime_id.clone(),
                fence_token: member.fence_token,
                generation: Generation(0),
                session_id: Some(member.session_id.clone()),
                disposal: MemberSessionDisposal::Archived,
                next_agent_runtime_id: next_runtime.clone(),
                next_fence_token: FenceToken(8),
                next_generation: Generation(1),
                runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                external_addressable: false,
                kickoff_owed: false,
                kickoff_objective_id: String::new(),
                definition_wiring_exempt: false,
            },
        )
        .expect("the rotation re-seats the next incarnation");
        assert!(
            authority
                .state()
                .member_seat_session_unborn
                .contains(&member.identity)
        );
        let attempt = open_wake_attempt(&mut authority, &member.identity);
        assert!(
            authority
                .apply_signal(MobMachineSignal::ResolveMemberRevivalBound {
                    agent_identity: member.identity.clone(),
                    attempt,
                })
                .is_err(),
            "the next incarnation's session was never created"
        );
        let created = authority
            .apply_signal(MobMachineSignal::ResolveMemberRevivalSessionCreated {
                agent_identity: member.identity.clone(),
                attempt,
            })
            .expect("the fresh create binds the next incarnation");
        assert!(created.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::PersistMemberSeatSessionBorn {
                agent_runtime_id,
                session_id,
                ..
            } if agent_runtime_id == &next_runtime && session_id == &next_session
        )));
        assert!(authority.state().member_seat_session_unborn.is_empty());
    }

    /// Open a seat's spawn ladder (profile authorization and BeginSpawnExec)
    /// for `member` at `generation`, naming its session.
    fn open_seat_ladder(
        authority: &mut MobMachineAuthority,
        member: &SeatedMember,
        generation: Generation,
    ) {
        let profile_material_digest = "reseat-profile-digest".to_string();
        MobMachineMutator::apply(
            authority,
            MobMachineInput::AuthorizeSpawnProfile {
                agent_identity: member.identity.clone(),
                profile_name: "test".to_string(),
                model: "test-model".to_string(),
                profile_material_digest: profile_material_digest.clone(),
                tool_config_digest: "test-tool-config-digest".to_string(),
                skills_digest: "test-skills-digest".to_string(),
                provider_params_digest: None,
                output_schema_digest: None,
                external_addressable: false,
                resolved_spec_digest: None,
            },
        )
        .expect("the seat's profile is authorized");
        MobMachineMutator::apply(
            authority,
            MobMachineInput::BeginSpawnExec {
                agent_identity: member.identity.clone(),
                agent_runtime_id: member.runtime_id.clone(),
                fence_token: member.fence_token,
                generation,
                profile_material_digest,
                external_addressable: false,
                runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                bridge_session_id: Some(member.session_id.clone()),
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
            },
        )
        .expect("the seat opens the spawn ladder");
    }

    fn seat_input(
        member: &SeatedMember,
        generation: Generation,
        session_unborn: bool,
        fresh_launch: bool,
    ) -> MobMachineInput {
        MobMachineInput::CommitDormantSeat {
            agent_identity: member.identity.clone(),
            agent_runtime_id: member.runtime_id.clone(),
            fence_token: member.fence_token,
            generation,
            external_addressable: false,
            runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
            bridge_session_id: member.session_id.clone(),
            member_peer_endpoint: None,
            session_archived: false,
            kickoff_owed: false,
            session_unborn,
            fresh_launch,
            definition_wiring_exempt: false,
        }
    }

    /// Retire `member` (Dormant, so archive-only) and archive it: the identity
    /// is no longer seated.
    fn retire_and_archive(authority: &mut MobMachineAuthority, member: &SeatedMember) {
        MobMachineMutator::apply(
            authority,
            retire_input(member, Some(member.session_id.clone())),
        )
        .expect("the Dormant member's retirement is admitted");
        close_ingress_detach(authority, member);
        authority
            .apply_signal(archived_signal(member))
            .expect("the session archive terminates the retirement");
        assert!(
            !authority
                .state()
                .identity_to_runtime
                .contains_key(&member.identity)
        );
    }

    /// A member retired before its first wake leaves a session no build
    /// created. Seated again on that session (a resume seat), it is unborn:
    /// a born seat of it is refused, and its first wake creates the session,
    /// once.
    #[test]
    fn a_member_retired_before_its_first_wake_is_seated_again_unborn() {
        let identity = AgentIdentity::from("never-born-reseat");
        let session_id = SessionId::from("never-born-reseat-session");
        let first = SeatedMember {
            identity: identity.clone(),
            runtime_id: AgentRuntimeId::from("never-born-reseat:0"),
            session_id: session_id.clone(),
            fence_token: FenceToken(7),
        };
        let mut authority = MobMachineAuthority::new();
        open_seat_ladder(&mut authority, &first, Generation(0));
        MobMachineMutator::apply(
            &mut authority,
            seat_input(&first, Generation(0), true, true),
        )
        .expect("a fresh launch's seat commits unborn");
        assert!(authority.state().unborn_seat_sessions.contains(&session_id));
        retire_and_archive(&mut authority, &first);
        assert!(authority.state().member_seat_session_unborn.is_empty());
        assert!(
            authority.state().unborn_seat_sessions.contains(&session_id),
            "the never-created session's record outlives the member"
        );

        let second = SeatedMember {
            identity: identity.clone(),
            runtime_id: AgentRuntimeId::from("never-born-reseat:1"),
            session_id: session_id.clone(),
            fence_token: FenceToken(8),
        };
        open_seat_ladder(&mut authority, &second, Generation(1));
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                seat_input(&second, Generation(1), false, false)
            )
            .is_err(),
            "a session no build created is never seated born"
        );
        MobMachineMutator::apply(
            &mut authority,
            seat_input(&second, Generation(1), true, false),
        )
        .expect("the resume seat of a never-created session is unborn");
        assert!(
            authority
                .state()
                .member_seat_session_unborn
                .contains(&identity)
        );

        let attempt = open_wake_attempt(&mut authority, &identity);
        let created = MobMachineSignal::ResolveMemberRevivalSessionCreated {
            agent_identity: identity.clone(),
            attempt,
        };
        let transition = authority
            .apply_signal(created.clone())
            .expect("the first wake creates the session");
        assert!(transition.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::PersistMemberSeatSessionBorn {
                agent_runtime_id,
                session_id: born,
                ..
            } if agent_runtime_id == &second.runtime_id && born == &session_id
        )));
        assert!(!authority.state().unborn_seat_sessions.contains(&session_id));
        assert!(
            authority.apply_signal(created).is_err(),
            "a created session is never created again"
        );
    }

    /// A session that was created and is gone is lost. A resume seat of it is
    /// never unborn (its first wake would create an empty session under the
    /// lost id); seated born, its missing session takes the successor
    /// search, else Broken.
    #[test]
    fn a_lost_session_is_never_seated_unborn() {
        let (mut authority, member) = dormant_member_authority("lost-session");
        retire_and_archive(&mut authority, &member);
        assert!(
            !authority
                .state()
                .unborn_seat_sessions
                .contains(&member.session_id)
        );
        let reseat = SeatedMember {
            identity: member.identity.clone(),
            runtime_id: AgentRuntimeId::from("lost-session:1"),
            session_id: member.session_id.clone(),
            fence_token: FenceToken(9),
        };
        open_seat_ladder(&mut authority, &reseat, Generation(1));
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                seat_input(&reseat, Generation(1), true, false)
            )
            .is_err(),
            "a lost session is never seated unborn"
        );
        MobMachineMutator::apply(
            &mut authority,
            seat_input(&reseat, Generation(1), false, false),
        )
        .expect("the resume seat of a created session is born");
        assert!(authority.state().member_seat_session_unborn.is_empty());
    }

    fn profile_check(
        identity: &AgentIdentity,
        profile_name: &str,
        external_addressable: bool,
    ) -> MobMachineInput {
        MobMachineInput::AuthorizeSpawnProfile {
            agent_identity: identity.clone(),
            profile_name: profile_name.to_string(),
            model: "test-model".to_string(),
            profile_material_digest: format!("{profile_name}-profile-digest"),
            tool_config_digest: "test-tool-config-digest".to_string(),
            skills_digest: "test-skills-digest".to_string(),
            provider_params_digest: None,
            output_schema_digest: None,
            external_addressable,
            resolved_spec_digest: None,
        }
    }

    /// A seated member's own profile check (a wake's restore, a warm revival,
    /// an explicit resume's rebuild) authorizes the material and records no
    /// grant. A rotation after the wake records its own grant under its
    /// intent: the next incarnation's role is the rotation's at once, and the
    /// commit holds when that role flips external addressability.
    #[test]
    fn a_seated_members_profile_check_grants_nothing_and_a_rotation_takes_its_own_role() {
        let (mut authority, member) = dormant_member_authority("profile-check");
        let attempt = open_wake_attempt(&mut authority, &member.identity);
        let checked = MobMachineMutator::apply(
            &mut authority,
            profile_check(&member.identity, "worker", false),
        )
        .expect("the wake's restore checks its profile");
        assert!(checked.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::SpawnProfileAuthorized { profile_name, .. } if profile_name == "worker"
        )));
        assert!(
            !authority
                .state()
                .spawn_profile_authority_profile_names
                .contains_key(&member.identity),
            "a seated member's profile check records no grant"
        );
        authority
            .apply_signal(MobMachineSignal::ResolveMemberRevivalBound {
                agent_identity: member.identity.clone(),
                attempt,
            })
            .expect("the wake's Bound step applies");
        authority
            .apply_signal(MobMachineSignal::ResolveMemberRevivalSucceeded {
                agent_identity: member.identity.clone(),
                attempt,
            })
            .expect("the wake closes Live");

        MobMachineMutator::apply(
            &mut authority,
            retire_input(&member, Some(member.session_id.clone())),
        )
        .expect("the rotation's retirement starts");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::BeginMemberRotation {
                agent_identity: member.identity.clone(),
                agent_runtime_id: member.runtime_id.clone(),
                fence_token: member.fence_token,
                generation: Generation(0),
                session_id: SessionId::from("profile-check-next"),
                peer_endpoint: None,
                session_archived: false,
                target: RotationTarget::FreshSession,
                profile_name: "test".to_string(),
            },
        )
        .expect("the rotation records its intent");
        MobMachineMutator::apply(
            &mut authority,
            profile_check(&member.identity, "lead", true),
        )
        .expect("the rotation records its grant under its intent");
        assert_eq!(
            authority
                .state()
                .spawn_profile_authority_profile_names
                .get(&member.identity)
                .map(String::as_str),
            Some("lead")
        );
        close_ingress_detach(&mut authority, &member);
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::CommitMemberRotation {
                agent_identity: member.identity.clone(),
                agent_runtime_id: member.runtime_id.clone(),
                fence_token: member.fence_token,
                generation: Generation(0),
                session_id: Some(member.session_id.clone()),
                disposal: MemberSessionDisposal::Archived,
                next_agent_runtime_id: AgentRuntimeId::from("profile-check:1"),
                next_fence_token: FenceToken(8),
                next_generation: Generation(1),
                runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                external_addressable: true,
                kickoff_owed: false,
                kickoff_objective_id: String::new(),
                definition_wiring_exempt: false,
            },
        )
        .expect("the rotation commits under its own grant");
        assert_eq!(
            authority
                .state()
                .member_profile_names
                .get(&member.identity)
                .map(String::as_str),
            Some("lead"),
            "the next incarnation's role is the rotation's at once"
        );
        assert!(
            authority
                .state()
                .spawn_profile_authority_profile_names
                .is_empty(),
            "the rotation's commit consumes its grant"
        );
    }

    /// A grant is recorded only for the operation that consumes it: a seated
    /// member outside a rotation gets the profile check alone, and a replayed
    /// seat drops a grant recorded before it.
    #[test]
    fn a_grant_is_recorded_only_for_a_spawn_a_seat_or_a_rotation() {
        let identity = AgentIdentity::from("grant-holder");
        let mut authority = MobMachineAuthority::new();
        MobMachineMutator::apply(&mut authority, profile_check(&identity, "worker", false))
            .expect("an identity that is not seated is granted");
        assert!(
            authority
                .state()
                .spawn_profile_authority_profile_names
                .contains_key(&identity)
        );
        authority
            .apply_signal(MobMachineSignal::RecoverRosterMember {
                agent_identity: identity.clone(),
                agent_runtime_id: AgentRuntimeId::from("grant-holder:0"),
                fence_token: FenceToken(1),
                generation: Generation(0),
                profile_name: "worker".to_string(),
                runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                external_addressable: false,
            })
            .expect("replay seats the identity");
        assert!(
            authority
                .state()
                .spawn_profile_authority_profile_names
                .is_empty(),
            "a replayed seat drops a grant recorded before it"
        );
        MobMachineMutator::apply(&mut authority, profile_check(&identity, "lead", true))
            .expect("a seated member's profile check answers");
        assert!(
            authority
                .state()
                .spawn_profile_authority_profile_names
                .is_empty(),
            "a seated member outside a rotation records no grant"
        );
    }

    // -----------------------------------------------------------------
    // Members exempt from the definition's wiring rules
    // (DefinitionWiring::Exempt).
    // -----------------------------------------------------------------

    fn exempt_signal(identity: &AgentIdentity, runtime_id: &AgentRuntimeId) -> MobMachineSignal {
        MobMachineSignal::ExemptMemberFromDefinitionWiring {
            agent_identity: identity.clone(),
            agent_runtime_id: runtime_id.clone(),
        }
    }

    /// `seat_input` (a fresh launch's unborn seat) whose spec takes the
    /// member out of the definition's wiring rules.
    fn exempt_seat_input(member: &SeatedMember, generation: Generation) -> MobMachineInput {
        let mut seat = seat_input(member, generation, true, true);
        if let MobMachineInput::CommitDormantSeat {
            definition_wiring_exempt,
            ..
        } = &mut seat
        {
            *definition_wiring_exempt = true;
        }
        seat
    }

    /// A spawn records its incarnation's exemption from the definition's
    /// wiring rules in its own membership commit, so the member is exempt
    /// from the transition that seats it; a spawn bound by the rules records
    /// none.
    #[test]
    fn a_spawn_records_its_exemption_in_its_membership_commit() {
        let mut authority = MobMachineAuthority::new();
        let exempt = AgentIdentity::from("exempt-spawn");
        let bound = AgentIdentity::from("bound-spawn");
        seed_membership_committed_member_wired(
            &mut authority,
            &exempt,
            &AgentRuntimeId::from("exempt-spawn:0"),
            true,
        );
        assert!(
            authority
                .state()
                .member_definition_wiring_exempt
                .contains(&exempt),
            "the exempt spawn's membership commit records the exemption"
        );
        seed_membership_committed_member_wired(
            &mut authority,
            &bound,
            &AgentRuntimeId::from("bound-spawn:0"),
            false,
        );
        assert!(
            !authority
                .state()
                .member_definition_wiring_exempt
                .contains(&bound),
            "a spawn bound by the rules records no exemption"
        );
        assert_eq!(authority.state().member_definition_wiring_exempt.len(), 1);
    }

    /// A dormant seat records its incarnation's exemption in its own
    /// transition (`CommitDormantSeat`), and the member's unseat (its
    /// retirement's archive) clears it.
    #[test]
    fn a_seat_records_its_exemption_and_its_unseat_clears_it() {
        let exempt = SeatedMember {
            identity: AgentIdentity::from("exempt-seat"),
            runtime_id: AgentRuntimeId::from("exempt-seat:0"),
            session_id: SessionId::from("exempt-seat-session"),
            fence_token: FenceToken(7),
        };
        let bound = SeatedMember {
            identity: AgentIdentity::from("bound-seat"),
            runtime_id: AgentRuntimeId::from("bound-seat:0"),
            session_id: SessionId::from("bound-seat-session"),
            fence_token: FenceToken(8),
        };
        let mut authority = MobMachineAuthority::new();
        open_seat_ladder(&mut authority, &bound, Generation(0));
        MobMachineMutator::apply(
            &mut authority,
            seat_input(&bound, Generation(0), true, true),
        )
        .expect("a seat bound by the rules commits");
        open_seat_ladder(&mut authority, &exempt, Generation(0));
        MobMachineMutator::apply(&mut authority, exempt_seat_input(&exempt, Generation(0)))
            .expect("an exempt seat commits");
        assert!(
            authority
                .state()
                .member_definition_wiring_exempt
                .contains(&exempt.identity),
            "the exempt seat records its exemption"
        );
        assert!(
            !authority
                .state()
                .member_definition_wiring_exempt
                .contains(&bound.identity),
            "a seat bound by the rules records none"
        );
        retire_and_archive(&mut authority, &exempt);
        assert!(
            authority.state().member_definition_wiring_exempt.is_empty(),
            "the unseat clears the exemption"
        );
    }

    /// A rotation decides its next incarnation's exemption anew, in its own
    /// transition: an exempt incarnation rotated by a spec bound by the
    /// rules leaves the next incarnation bound, and a bound incarnation
    /// rotated by an exempt spec records the next one exempt. An exemption
    /// never names the retired incarnation's runtime.
    #[test]
    fn a_rotation_decides_its_next_incarnation_exemption_anew() {
        for exempt_before in [true, false] {
            let exempt_after = !exempt_before;
            let mut authority = MobMachineAuthority::new();
            let member = seat_live_member_with_endpoint_wired(
                &mut authority,
                "exempt-rotation",
                43,
                exempt_before,
            );
            assert_eq!(
                authority
                    .state()
                    .member_definition_wiring_exempt
                    .contains(&member.identity),
                exempt_before,
                "the spawn records its own exemption"
            );
            let next_session = SessionId::from("exempt-rotation-next");
            let next_runtime = AgentRuntimeId::from("exempt-rotation:1");
            MobMachineMutator::apply(
                &mut authority,
                retire_input(&member, Some(member.session_id.clone())),
            )
            .expect("the rotation's retirement starts");
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::BeginMemberRotation {
                    agent_identity: member.identity.clone(),
                    agent_runtime_id: member.runtime_id.clone(),
                    fence_token: member.fence_token,
                    generation: Generation(0),
                    session_id: next_session,
                    peer_endpoint: None,
                    session_archived: false,
                    target: RotationTarget::FreshSession,
                    profile_name: "test".to_string(),
                },
            )
            .expect("the rotation records its intent");
            MobMachineMutator::apply(
                &mut authority,
                profile_check(&member.identity, "test", false),
            )
            .expect("the rotation authorizes its next incarnation's profile");
            close_ingress_detach(&mut authority, &member);
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::CommitMemberRotation {
                    agent_identity: member.identity.clone(),
                    agent_runtime_id: member.runtime_id.clone(),
                    fence_token: member.fence_token,
                    generation: Generation(0),
                    session_id: Some(member.session_id.clone()),
                    disposal: MemberSessionDisposal::Archived,
                    next_agent_runtime_id: next_runtime.clone(),
                    next_fence_token: FenceToken(8),
                    next_generation: Generation(1),
                    runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                    external_addressable: false,
                    kickoff_owed: false,
                    kickoff_objective_id: String::new(),
                    definition_wiring_exempt: exempt_after,
                },
            )
            .expect("the rotation re-seats the next incarnation");
            assert_eq!(
                authority
                    .state()
                    .member_definition_wiring_exempt
                    .contains(&member.identity),
                exempt_after,
                "the rotation's own transition decides the next incarnation's exemption \
                 (exempt before: {exempt_before})"
            );
            assert!(
                authority
                    .apply_signal(exempt_signal(&member.identity, &member.runtime_id))
                    .is_err(),
                "the retired incarnation is not exempted again"
            );
        }
    }

    /// The replay of an exempt row exempts its incarnation, before the boot
    /// plan is sealed: only the identity's current incarnation, and only a
    /// seated one. After the seal no exemption is recorded apart from a
    /// seat (`replay_not_sealed`).
    #[test]
    fn the_replay_of_an_exempt_row_exempts_its_incarnation_before_the_seal() {
        let identity = AgentIdentity::from("exempt-replay");
        let runtime_v0 = AgentRuntimeId::from("exempt-replay:0");
        let mut authority = MobMachineAuthority::new();
        assert!(
            authority
                .apply_signal(exempt_signal(&identity, &runtime_v0))
                .is_err(),
            "an identity that is not seated is not exempted"
        );
        authority
            .apply_signal(MobMachineSignal::RecoverRosterMember {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_v0.clone(),
                fence_token: FenceToken(1),
                generation: Generation(0),
                profile_name: "worker".to_string(),
                runtime_mode: SpawnPolicyRuntimeMode::TurnDriven,
                external_addressable: false,
            })
            .expect("replay seats the row's member");
        assert!(authority.state().member_definition_wiring_exempt.is_empty());
        assert!(
            authority
                .apply_signal(exempt_signal(
                    &identity,
                    &AgentRuntimeId::from("exempt-replay:9"),
                ))
                .is_err(),
            "only the identity's current incarnation is exempted"
        );
        authority
            .apply_signal(exempt_signal(&identity, &runtime_v0))
            .expect("the exempt row's replay exempts its incarnation");
        assert!(
            authority
                .state()
                .member_definition_wiring_exempt
                .contains(&identity)
        );

        let (mut sealed, member) = dormant_member_authority("exempt-sealed");
        MobMachineMutator::apply(&mut sealed, MobMachineInput::SealBootMaterializationPlan)
            .expect("the seal admits the Dormant member");
        assert!(
            sealed
                .apply_signal(exempt_signal(&member.identity, &member.runtime_id))
                .is_err(),
            "no exemption is recorded apart from a seat after the seal"
        );
        assert!(sealed.state().member_definition_wiring_exempt.is_empty());
    }

    /// A member placed on a member host is never exempted from the
    /// definition's wiring rules: the replay of an exempt row refuses it
    /// (`member_local`), and the invariant holds the exemption to local
    /// seats.
    #[test]
    fn a_placed_member_is_never_exempted() {
        let identity = AgentIdentity::from("exempt-placed");
        let runtime_id = AgentRuntimeId("exempt-placed:0".to_string());
        let host_id = HostId("exempt-placed-host".to_string());
        let owner_session_id = SessionId("exempt-placed-owner".to_string());
        let mut authority = MobMachineAuthority::new();
        authority
            .apply_signal(MobMachineSignal::RecoverOwnerBridgeSession {
                bridge_session_id: owner_session_id.clone(),
                destroy_on_owner_archive: false,
                implicit_delegation_mob: false,
            })
            .expect("recover the placed member's owner");
        authority
            .apply_signal(MobMachineSignal::RecoverHostBinding {
                host_id: host_id.clone(),
                pubkey: PeerSigningKey([8; 32]),
                endpoint: PeerAddress("tcp://exempt-placed-host.test:4100".to_string()),
                epoch: 1,
                binding_generation: 1,
                protocol_min: 4,
                protocol_max: 4,
                engine_version: "exempt-placed-engine".to_string(),
                durable_sessions: true,
                autonomous_members: true,
                hard_cancel_member: true,
                tracked_input_cancel: true,
                memory_store: true,
                mcp: true,
                resolvable_providers: std::collections::BTreeSet::from(["anthropic".to_string()]),
                approval_forwarding: false,
                member_work_orders: false,
                live_endpoint: None,
            })
            .expect("recover the placed member's host");
        authority
            .apply_signal(MobMachineSignal::RecoverCommittedPlacedSpawn {
                spawn_id: PlacedSpawnId("exempt-placed-spawn".to_string()),
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id.clone(),
                generation: Generation(0),
                fence_token: FenceToken(52),
                host_id,
                host_binding_generation: 1,
                member_session_id: SessionId("exempt-placed-session".to_string()),
                member_peer_endpoint: MemberPeerEndpoint::new(
                    PeerName("mob/worker/exempt-placed".to_string()),
                    PeerId("exempt-placed-peer".to_string()),
                    PeerAddress("tcp://exempt-placed-member.test:4200".to_string()),
                    PeerSigningKey([3; 32]),
                ),
                profile_name: "worker".to_string(),
                runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                external_addressable: true,
                provision_operation_id: "exempt-placed-operation".to_string(),
                operation_owner_session_id: owner_session_id,
                member_work_orders: false,
            })
            .expect("recover the placed member");
        assert!(
            authority
                .apply_signal(exempt_signal(&identity, &runtime_id))
                .is_err(),
            "a placed member is not exempted"
        );
        assert!(authority.state().member_definition_wiring_exempt.is_empty());
        let mut stale = authority.state().clone();
        stale.member_definition_wiring_exempt.insert(identity);
        assert!(
            MobMachineAuthority::recover_from_state(stale).is_err(),
            "an exemption of a placed member is refused at recovery"
        );
    }

    /// The subset invariant: an exemption names a seated member. A state
    /// whose exemption names an identity that is not seated is refused at
    /// recovery (`definition_wiring_exempt_member_is_seated`).
    #[test]
    fn an_exemption_of_an_unseated_identity_is_refused_at_recovery() {
        let (mut authority, member) = dormant_member_authority("exempt-recovery");
        authority
            .apply_signal(exempt_signal(&member.identity, &member.runtime_id))
            .expect("the seated incarnation is exempted");
        assert!(
            MobMachineAuthority::recover_from_state(authority.state().clone()).is_ok(),
            "a seated member's exemption recovers"
        );
        let mut stale = authority.state().clone();
        stale
            .member_definition_wiring_exempt
            .insert(AgentIdentity::from("never-seated"));
        assert!(
            MobMachineAuthority::recover_from_state(stale).is_err(),
            "an exemption of an identity that is not seated is refused"
        );
    }

    // ---------------------------------------------------------------------
    // Identity entries
    // ---------------------------------------------------------------------

    /// A live member whose spawn ladder opened with entry custody: an
    /// identity entry, with its endpoint registered.
    fn seat_live_entry_member(
        authority: &mut MobMachineAuthority,
        name: &str,
        key_byte: u8,
    ) -> SeatedMember {
        let identity = AgentIdentity(name.to_string());
        let runtime_id = AgentRuntimeId(format!("{name}:0"));
        let session_id =
            seed_membership_committed_member_with(authority, &identity, &runtime_id, false, true);
        MobMachineMutator::apply(
            authority,
            MobMachineInput::CommitSpawnActivation {
                agent_identity: identity.clone(),
            },
        )
        .expect("CommitSpawnActivation settles the seeded entry member");
        register_test_member_peer(authority, &identity, name, [key_byte; 32]);
        let fence_token = live_fence(authority, &runtime_id);
        SeatedMember {
            identity,
            runtime_id,
            session_id,
            fence_token,
        }
    }

    fn probe_admission(
        authority: &mut MobMachineAuthority,
        identity: &AgentIdentity,
        entry_custody: bool,
    ) -> MemberAdmissionVerdictKind {
        let transition = MobMachineMutator::apply(
            authority,
            MobMachineInput::ProbeMemberAdmission {
                agent_identity: identity.clone(),
                entry_custody,
                created_custody: false,
            },
        )
        .expect("the admission probe answers");
        transition
            .effects()
            .iter()
            .find_map(|effect| match effect {
                MobMachineEffect::MemberAdmissionProbed { verdict, .. } => Some(*verdict),
                _ => None,
            })
            .expect("the probe emits its verdict")
    }

    /// The shell's raw observations of one legacy adoption
    /// (`AdoptLegacyIdentityEntry`): the spawn row's durable-identity marker
    /// and own-identity label, whether the roster lists the identity, and
    /// whether a host's intent row names it.
    #[derive(Debug, Clone, Copy)]
    struct Observed {
        marker: bool,
        label: bool,
        listed: bool,
        intent_row: bool,
    }

    impl Observed {
        /// A listed member whose spawn row carries both legacy marks.
        const LISTED_LEGACY: Self = Self {
            marker: true,
            label: true,
            listed: true,
            intent_row: false,
        };
        /// A listed member whose spawn row carries neither mark: a worker.
        const LISTED_WORKER: Self = Self {
            marker: false,
            label: false,
            listed: true,
            intent_row: false,
        };

        /// All sixteen observations.
        fn all() -> impl Iterator<Item = Self> {
            (0u8..16).map(|bits| Self {
                marker: bits & 1 != 0,
                label: bits & 2 != 0,
                listed: bits & 4 != 0,
                intent_row: bits & 8 != 0,
            })
        }
    }

    fn adopt_legacy(
        authority: &mut MobMachineAuthority,
        identity: &AgentIdentity,
        generation: Generation,
        observed: Observed,
    ) -> LegacyIdentityEntryAdoptionKind {
        let transition = MobMachineMutator::apply(
            authority,
            MobMachineInput::AdoptLegacyIdentityEntry {
                agent_identity: identity.clone(),
                generation,
                durable_identity_marker: observed.marker,
                own_identity_label: observed.label,
                listed: observed.listed,
                intent_row: observed.intent_row,
            },
        )
        .expect("the adoption answers");
        transition
            .effects()
            .iter()
            .find_map(|effect| match effect {
                MobMachineEffect::LegacyIdentityEntryAdoptionResolved {
                    agent_identity,
                    verdict,
                } if agent_identity == identity => Some(*verdict),
                _ => None,
            })
            .expect("the adoption emits its verdict")
    }

    fn agent_lane_admission(
        authority: &mut MobMachineAuthority,
        identity: &AgentIdentity,
    ) -> AgentLaneMemberAdmissionKind {
        let transition = MobMachineMutator::apply(
            authority,
            MobMachineInput::ResolveAgentLaneMemberAdmission {
                agent_identity: identity.clone(),
            },
        )
        .expect("the agent lane's admission answers");
        transition
            .effects()
            .iter()
            .find_map(|effect| match effect {
                MobMachineEffect::AgentLaneMemberAdmissionResolved {
                    agent_identity,
                    admission,
                } if agent_identity == identity => Some(*admission),
                _ => None,
            })
            .expect("the admission emits its verdict")
    }

    fn recover_entry_signal(
        identity: &AgentIdentity,
        runtime_id: &AgentRuntimeId,
    ) -> MobMachineSignal {
        MobMachineSignal::RecoverIdentityEntry {
            agent_identity: identity.clone(),
            agent_runtime_id: runtime_id.clone(),
            origin: IdentityEntryOrigin::Declared,
        }
    }

    /// The replay of an identity entry's retirement whose incarnation was
    /// hosted elsewhere (its row's `hosted_incarnation`: a placed or
    /// externally bound member, which the generic replay seats with no
    /// placement) keeps the entry hosted on its first use and records no
    /// archived session, as the live end did; a local incarnation's replay
    /// leaves the entry owed its seat, with the session the retirement
    /// archived.
    #[test]
    fn the_replay_of_a_hosted_incarnations_retirement_keeps_its_entry_hosted() {
        for hosted_incarnation in [true, false] {
            let (mut authority, member) = dormant_member_authority("hosted-replay");
            authority
                .apply_signal(recover_entry_signal(&member.identity, &member.runtime_id))
                .expect("the replay records the entry");
            authority
                .apply_signal(MobMachineSignal::RecoverRosterMemberRetired {
                    agent_identity: member.identity.clone(),
                    agent_runtime_id: member.runtime_id.clone(),
                    generation: Generation(0),
                    preserve_machine_topology: false,
                    preservation_started: false,
                    session_archived: true,
                    hosted_incarnation,
                })
                .expect("the retirement replays");
            let state = authority.state();
            let (cause, record) = if hosted_incarnation {
                (UnseatedEntryCause::HostedOnFirstUse, None)
            } else {
                (UnseatedEntryCause::SeatOwed, Some(&member.session_id))
            };
            assert_eq!(
                state.identity_entry_unseated.get(&member.identity),
                Some(&cause),
                "hosted: {hosted_incarnation}"
            );
            assert_eq!(
                state.identity_entry_archived_sessions.get(&member.identity),
                record,
                "hosted: {hosted_incarnation}"
            );
        }
    }

    /// A spawn whose ladder opened with entry custody records its member an
    /// identity entry in its own membership commit, and the commit consumes
    /// the ladder's custody; a spawn without it seats a worker.
    #[test]
    fn a_spawn_with_entry_custody_records_the_entry_in_its_membership_commit() {
        let mut authority = MobMachineAuthority::new();
        let entry = seat_live_entry_member(&mut authority, "declared-entry", 51);
        let worker = seat_live_member_with_endpoint(&mut authority, "plain-worker", 52);
        assert_eq!(
            authority
                .state()
                .identity_entry_origins
                .get(&entry.identity),
            Some(&IdentityEntryOrigin::Declared)
        );
        assert!(
            !authority
                .state()
                .identity_entry_origins
                .contains_key(&worker.identity)
        );
        assert!(
            authority.state().spawn_exec_entry_custody.is_empty(),
            "the membership commit consumed the ladder's custody"
        );
        assert!(
            MobMachineAuthority::recover_from_state(authority.state().clone()).is_ok(),
            "a seated local entry recovers"
        );
    }

    /// The admission probe refuses an identity entry's name to a spawn
    /// without entry custody, typed, whether or not anything else holds the
    /// name; with custody, and for any other name, it answers as before.
    #[test]
    fn the_admission_probe_refuses_an_entry_name_without_custody() {
        let mut authority = MobMachineAuthority::new();
        let entry = seat_live_entry_member(&mut authority, "reserved-entry", 53);
        let worker = seat_live_member_with_endpoint(&mut authority, "probe-worker", 54);
        let fresh = AgentIdentity::from("fresh-name");
        assert_eq!(
            probe_admission(&mut authority, &entry.identity, false),
            MemberAdmissionVerdictKind::IdentityMemberRejected
        );
        assert_eq!(
            probe_admission(&mut authority, &entry.identity, true),
            MemberAdmissionVerdictKind::DuplicateRejected,
            "the entry's member is seated: a spawn with custody is a duplicate"
        );
        assert_eq!(
            probe_admission(&mut authority, &worker.identity, false),
            MemberAdmissionVerdictKind::DuplicateRejected
        );
        assert_eq!(
            probe_admission(&mut authority, &fresh, false),
            MemberAdmissionVerdictKind::Admitted
        );
        assert_eq!(
            probe_admission(&mut authority, &fresh, true),
            MemberAdmissionVerdictKind::Admitted
        );
    }

    /// A worker reconcile ranges over workers only: an identity entry is
    /// never in the spawn or the retire set, desired or not.
    #[test]
    fn a_worker_reconcile_never_retires_or_spawns_an_entry() {
        let mut authority = MobMachineAuthority::new();
        let entry = seat_live_entry_member(&mut authority, "kept-entry", 55);
        let worker = seat_live_member_with_endpoint(&mut authority, "stale-worker", 56);
        let fresh = AgentIdentity::from("desired-worker");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::Reconcile {
                desired: std::collections::BTreeSet::from([fresh.clone()]),
                retire_stale: true,
            },
        )
        .expect("a reconcile without the entry");
        assert_eq!(
            authority.state().members_to_retire,
            std::collections::BTreeSet::from([worker.identity.clone()]),
            "the stale worker is retired, the entry is not"
        );
        assert_eq!(
            authority.state().members_to_spawn,
            std::collections::BTreeSet::from([fresh.clone()])
        );
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::Reconcile {
                desired: std::collections::BTreeSet::from([entry.identity.clone(), fresh.clone()]),
                retire_stale: true,
            },
        )
        .expect("a reconcile naming the entry");
        assert_eq!(
            authority.state().members_to_spawn,
            std::collections::BTreeSet::from([fresh])
        );
        assert!(
            !authority
                .state()
                .members_to_retire
                .contains(&entry.identity)
        );
    }

    /// The agent lane's member admission refuses an identity entry and
    /// admits any other member, or an identity no member holds.
    #[test]
    fn the_agent_lane_member_admission_refuses_only_entries() {
        let mut authority = MobMachineAuthority::new();
        let entry = seat_live_entry_member(&mut authority, "lane-entry", 57);
        let worker = seat_live_member_with_endpoint(&mut authority, "lane-worker", 58);
        assert_eq!(
            agent_lane_admission(&mut authority, &entry.identity),
            AgentLaneMemberAdmissionKind::IdentityMember
        );
        assert_eq!(
            agent_lane_admission(&mut authority, &worker.identity),
            AgentLaneMemberAdmissionKind::Admitted
        );
        assert_eq!(
            agent_lane_admission(&mut authority, &AgentIdentity::from("nobody")),
            AgentLaneMemberAdmissionKind::Admitted
        );
    }

    /// The legacy adoption decides from the shell's observation, once: the
    /// observed current incarnation of a legacy member is adopted, a second
    /// adoption changes nothing, a worker keeps the name, a stale
    /// observation or a name no member holds adopts nothing, and a mob that
    /// is not running adopts nothing.
    #[test]
    fn a_legacy_member_is_adopted_once_from_the_shell_observation() {
        let mut authority = MobMachineAuthority::new();
        let legacy = seat_live_member_with_endpoint(&mut authority, "legacy-member", 59);
        let worker = seat_live_member_with_endpoint(&mut authority, "named-worker", 60);
        assert_eq!(
            adopt_legacy(
                &mut authority,
                &legacy.identity,
                Generation(0),
                Observed::LISTED_LEGACY
            ),
            LegacyIdentityEntryAdoptionKind::Adopted
        );
        assert_eq!(
            authority
                .state()
                .identity_entry_origins
                .get(&legacy.identity),
            Some(&IdentityEntryOrigin::Declared)
        );
        assert_eq!(
            adopt_legacy(
                &mut authority,
                &legacy.identity,
                Generation(0),
                Observed::LISTED_LEGACY
            ),
            LegacyIdentityEntryAdoptionKind::AlreadyAnEntry
        );
        assert_eq!(
            adopt_legacy(
                &mut authority,
                &worker.identity,
                Generation(0),
                Observed::LISTED_WORKER
            ),
            LegacyIdentityEntryAdoptionKind::NameHeldByWorker
        );
        assert_eq!(
            adopt_legacy(
                &mut authority,
                &worker.identity,
                Generation(3),
                Observed::LISTED_LEGACY
            ),
            LegacyIdentityEntryAdoptionKind::StaleObservation
        );
        assert_eq!(
            adopt_legacy(
                &mut authority,
                &AgentIdentity::from("never-seated"),
                Generation(0),
                Observed::LISTED_LEGACY
            ),
            LegacyIdentityEntryAdoptionKind::NotSeated
        );
        assert!(
            !authority
                .state()
                .identity_entry_origins
                .contains_key(&worker.identity),
            "no refused adoption records an entry"
        );
        begin_completion_lifecycle_quiesce(
            &mut authority,
            PlacedCompletionLifecycleIntentKind::Stop,
        );
        MobMachineMutator::apply(&mut authority, MobMachineInput::Stop).expect("stop");
        assert_eq!(
            adopt_legacy(
                &mut authority,
                &worker.identity,
                Generation(0),
                Observed::LISTED_LEGACY
            ),
            LegacyIdentityEntryAdoptionKind::MobNotRunning
        );
    }

    /// The member shapes the legacy adoption tells apart.
    #[derive(Debug, Clone, Copy)]
    enum AdoptionShape {
        /// Local, bound to a session, not retiring.
        Local,
        /// Seated by replay with no session binding yet.
        BoundToNoSession,
        /// Placed on a member host.
        Placed,
        /// Local, its retirement started.
        Retiring,
    }

    /// An authority holding one member of `shape` under `name`.
    fn adoption_member(shape: AdoptionShape, name: &str) -> (MobMachineAuthority, AgentIdentity) {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from(name);
        let runtime_id = AgentRuntimeId(format!("{name}:0"));
        match shape {
            AdoptionShape::Local => {
                seat_live_member_with_endpoint(&mut authority, name, 62);
            }
            AdoptionShape::BoundToNoSession => {
                authority
                    .apply_signal(MobMachineSignal::RecoverRosterMember {
                        agent_identity: identity.clone(),
                        agent_runtime_id: runtime_id,
                        fence_token: FenceToken(1),
                        generation: Generation(0),
                        profile_name: "worker".to_string(),
                        runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                        external_addressable: false,
                    })
                    .expect("replay seats the member before its binding");
            }
            AdoptionShape::Placed => {
                let host_id = HostId(format!("{name}-host"));
                let owner_session_id = SessionId(format!("{name}-owner"));
                authority
                    .apply_signal(MobMachineSignal::RecoverOwnerBridgeSession {
                        bridge_session_id: owner_session_id.clone(),
                        destroy_on_owner_archive: false,
                        implicit_delegation_mob: false,
                    })
                    .expect("recover the placed member's owner");
                authority
                    .apply_signal(MobMachineSignal::RecoverHostBinding {
                        host_id: host_id.clone(),
                        pubkey: PeerSigningKey([8; 32]),
                        endpoint: PeerAddress(format!("tcp://{name}-host.test:4100")),
                        epoch: 1,
                        binding_generation: 1,
                        protocol_min: 4,
                        protocol_max: 4,
                        engine_version: format!("{name}-engine"),
                        durable_sessions: true,
                        autonomous_members: true,
                        hard_cancel_member: true,
                        tracked_input_cancel: true,
                        memory_store: true,
                        mcp: true,
                        resolvable_providers: std::collections::BTreeSet::from([
                            "anthropic".to_string()
                        ]),
                        approval_forwarding: false,
                        member_work_orders: false,
                        live_endpoint: None,
                    })
                    .expect("recover the placed member's host");
                authority
                    .apply_signal(MobMachineSignal::RecoverCommittedPlacedSpawn {
                        spawn_id: PlacedSpawnId(format!("{name}-spawn")),
                        agent_identity: identity.clone(),
                        agent_runtime_id: runtime_id,
                        generation: Generation(0),
                        fence_token: FenceToken(1),
                        host_id,
                        host_binding_generation: 1,
                        member_session_id: SessionId(format!("{name}-session")),
                        member_peer_endpoint: MemberPeerEndpoint::new(
                            PeerName(format!("mob/worker/{name}")),
                            PeerId(format!("{name}-peer")),
                            PeerAddress(format!("tcp://{name}.test:4200")),
                            PeerSigningKey([3; 32]),
                        ),
                        profile_name: "worker".to_string(),
                        runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                        external_addressable: true,
                        provision_operation_id: format!("{name}-operation"),
                        operation_owner_session_id: owner_session_id,
                        member_work_orders: false,
                    })
                    .expect("recover the placed member");
            }
            AdoptionShape::Retiring => {
                let member = seat_live_member_with_endpoint(&mut authority, name, 63);
                authority
                    .apply_signal(MobMachineSignal::RetireMember {
                        agent_identity: member.identity.clone(),
                        agent_runtime_id: member.runtime_id.clone(),
                        fence_token: member.fence_token,
                        session_id: Some(member.session_id.clone()),
                    })
                    .expect("the member's retirement starts");
            }
        }
        (authority, identity)
    }

    /// The legacy adoption answers every one of the sixteen observations of
    /// every member shape by one rule. A listed member is a legacy member
    /// with either mark: adopted when it is local, bound to a session and
    /// not retiring, not adoptable otherwise, and a worker holds the name
    /// when it carries neither mark. An unlisted member is a legacy member
    /// only with both marks and no host's intent row: adopted when it is
    /// local and bound to a session (so the seal unlists and retires it),
    /// retired without its adoption when it is placed or bound to no
    /// session, and not adoptable while it retires; any other unlisted
    /// member is left as it is. Only an adoption records an entry.
    #[test]
    fn the_legacy_adoption_answers_every_observation_by_one_rule() {
        use AdoptionShape::{BoundToNoSession, Local, Placed, Retiring};
        use LegacyIdentityEntryAdoptionKind::{
            Adopted, NameHeldByWorker, NotAdoptable, RetireUnadopted,
        };
        for shape in [Local, BoundToNoSession, Placed, Retiring] {
            for observed in Observed::all() {
                let (mut authority, identity) = adoption_member(shape, "adoption-rule");
                let expected = if observed.listed {
                    match shape {
                        Local if observed.marker || observed.label => Adopted,
                        Local => NameHeldByWorker,
                        BoundToNoSession | Placed | Retiring => NotAdoptable,
                    }
                } else if observed.marker && observed.label && !observed.intent_row {
                    match shape {
                        Local => Adopted,
                        BoundToNoSession | Placed => RetireUnadopted,
                        Retiring => NotAdoptable,
                    }
                } else {
                    NameHeldByWorker
                };
                assert_eq!(
                    adopt_legacy(&mut authority, &identity, Generation(0), observed),
                    expected,
                    "{shape:?} {observed:?}"
                );
                assert_eq!(
                    authority
                        .state()
                        .identity_entry_origins
                        .contains_key(&identity),
                    expected == Adopted,
                    "{shape:?} {observed:?}"
                );
            }
        }
    }

    /// The replay of an entry's row records the entry on the identity's
    /// seated incarnation only, and only while the boot plan is not sealed.
    #[test]
    fn the_replay_of_an_entry_row_records_only_a_seated_incarnation() {
        let mut authority = MobMachineAuthority::new();
        let member = seat_live_member_with_endpoint(&mut authority, "replayed-entry", 61);
        assert!(
            authority
                .apply_signal(recover_entry_signal(
                    &member.identity,
                    &AgentRuntimeId::from("replayed-entry:9"),
                ))
                .is_err(),
            "another incarnation's row is refused"
        );
        assert!(
            authority
                .apply_signal(recover_entry_signal(
                    &AgentIdentity::from("never-seated"),
                    &AgentRuntimeId::from("never-seated:0"),
                ))
                .is_err(),
            "an unseated identity's row is refused"
        );
        authority
            .apply_signal(recover_entry_signal(&member.identity, &member.runtime_id))
            .expect("the seated incarnation's row records the entry");
        assert_eq!(
            authority
                .state()
                .identity_entry_origins
                .get(&member.identity),
            Some(&IdentityEntryOrigin::Declared)
        );

        let mut sealed = MobMachineAuthority::new();
        let late = seat_live_member_with_endpoint(&mut sealed, "late-row", 62);
        MobMachineMutator::apply(&mut sealed, MobMachineInput::SealBootMaterializationPlan)
            .expect("seal the boot plan");
        assert!(
            sealed
                .apply_signal(recover_entry_signal(&late.identity, &late.runtime_id))
                .is_err(),
            "a sealed boot plan takes no replay row"
        );
    }

    /// The end of a retirement the declared apply did not start keeps the
    /// identity entry, unseated and owed its seat, and records the session its
    /// member was bound to; the end of an unlisted retirement (the seal's
    /// mark) ends the entry, and records the session too. Recovery refuses an
    /// entry that is neither seated nor unseated with a cause
    /// (`entry_is_seated_or_has_an_unseated_cause`).
    #[test]
    fn a_retirement_keeps_an_entry_unless_the_seal_unlisted_it() {
        let (mut authority, member) = dormant_member_authority("kept-entry");
        authority
            .apply_signal(recover_entry_signal(&member.identity, &member.runtime_id))
            .expect("the replay records the entry");
        retire_and_archive(&mut authority, &member);
        let state = authority.state();
        assert_eq!(
            state.identity_entry_origins.get(&member.identity),
            Some(&IdentityEntryOrigin::Declared),
            "the entry outlives a retirement the seal did not start"
        );
        assert_eq!(
            state.identity_entry_unseated.get(&member.identity),
            Some(&UnseatedEntryCause::SeatOwed)
        );
        assert_eq!(
            state.identity_entry_archived_sessions.get(&member.identity),
            Some(&member.session_id),
            "the retirement records the session its member was bound to"
        );
        let mut stale = authority.state().clone();
        stale.identity_entry_unseated.remove(&member.identity);
        assert!(
            MobMachineAuthority::recover_from_state(stale).is_err(),
            "an entry neither seated nor unseated with a cause is refused at recovery"
        );

        let (mut authority, member) = dormant_member_authority("unlisted-entry");
        authority
            .apply_signal(recover_entry_signal(&member.identity, &member.runtime_id))
            .expect("the replay records the entry");
        assert_eq!(
            seal(&mut authority, std::collections::BTreeSet::new()),
            DeclaredRosterSealVerdict::Sealed
        );
        assert!(
            authority
                .state()
                .identity_entry_retiring
                .contains(&member.identity),
            "the seal marks the unlisted entry"
        );
        retire_and_archive(&mut authority, &member);
        let state = authority.state();
        assert!(
            !state.identity_entry_origins.contains_key(&member.identity),
            "the end of the unlisted retirement ends the entry"
        );
        assert!(state.identity_entry_retiring.is_empty());
        assert!(!state.identity_entry_unseated.contains_key(&member.identity));
        assert_eq!(
            state.identity_entry_archived_sessions.get(&member.identity),
            Some(&member.session_id),
            "the session record outlives the entry"
        );
    }

    /// A placed spawn holds an identity entry's custody only for an entry the
    /// host declared hosted on its first use
    /// (`placed_custody_hosted_on_first_use`): the remote ladder refuses
    /// custody of any other name, and opens it, custody recorded, for such an
    /// entry; the same placed spawn without custody cannot take the entry's
    /// name (`entry_name_free`).
    #[test]
    fn a_placed_spawn_holds_entry_custody_only_for_an_entry_hosted_on_its_first_use() {
        let identity = AgentIdentity::from("placed-entry");
        let host = HostId("entry-placed-host".to_string());
        let spawn_id = PlacedSpawnId("entry-placed-spawn".to_string());
        let mut authority = MobMachineAuthority::new();
        authorize_remote_placed_spawn(&mut authority, &identity, &host, "spec-digest");
        let with_custody = || {
            let mut input = begin_remote_placed_spawn(&identity, &host, &spawn_id);
            if let MobMachineInput::BeginSpawnExec { entry_custody, .. } = &mut input {
                *entry_custody = true;
            }
            input
        };
        assert!(
            MobMachineMutator::apply(&mut authority, with_custody()).is_err(),
            "the remote ladder refuses custody of a name no entry declared hosted"
        );
        assert!(authority.state().spawn_exec_entry_custody.is_empty());
        assert_eq!(
            declare(
                &mut authority,
                &identity,
                Declaration {
                    placement: EntryPlacementKind::Placed,
                    ..Declaration::default()
                }
            ),
            IdentityEntryVerdict::HostedOnFirstUse
        );
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                begin_remote_placed_spawn(&identity, &host, &spawn_id)
            )
            .is_err(),
            "a placed spawn without custody cannot take the entry's name"
        );
        MobMachineMutator::apply(&mut authority, with_custody())
            .expect("the host's first use of the hosted entry opens its placed ladder");
        let state = authority.state();
        assert!(state.spawn_exec_entry_custody.contains(&identity));
        assert_eq!(
            state.spawn_exec_phase.get(&identity),
            Some(&SpawnExecPhase::MaterializePending)
        );
        assert!(
            MobMachineAuthority::recover_from_state(state.clone()).is_ok(),
            "a placed ladder holding a hosted entry's custody recovers"
        );
        let mut stale = state.clone();
        stale
            .identity_entry_unseated
            .insert(identity.clone(), UnseatedEntryCause::SeatOwed);
        assert!(
            MobMachineAuthority::recover_from_state(stale).is_err(),
            "a placed ladder holding the custody of an entry not hosted is refused at recovery"
        );
    }

    // ---------------------------------------------------------------------
    // The declared apply
    // ---------------------------------------------------------------------

    /// One identity's declaration (`DeclareIdentityEntry`): the seeded
    /// members' profile and runtime mode by default.
    struct Declaration<'a> {
        profile: &'a str,
        runtime_mode: SpawnPolicyRuntimeMode,
        placement: EntryPlacementKind,
        held_creation: bool,
        migration_from: Option<&'a str>,
        intent_managed: bool,
        session_memory_only: bool,
        /// The role the session an unseated identity's seat would resume
        /// was last built under, as the shell observed it.
        resume_role: Option<&'a str>,
        /// The kind of the host's first-boot request for the identity.
        first_boot: FirstBootRequestKind,
        /// Whether a store-owned identity's update declares it (created
        /// custody), not a host's roster.
        created_custody: bool,
        /// Whether the host's rule requires the identity's preparation
        /// before its first seat.
        preparation_required: bool,
        /// The listed legacy member's observation the apply's adoption
        /// decided on: the marks on its spawn row and the generation of its
        /// incarnation. Neither mark by default.
        legacy_marker: bool,
        legacy_label: bool,
        legacy_generation: Generation,
    }

    impl Default for Declaration<'_> {
        fn default() -> Self {
            Self {
                profile: "test",
                runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                placement: EntryPlacementKind::Local,
                held_creation: false,
                migration_from: None,
                intent_managed: false,
                session_memory_only: false,
                resume_role: None,
                first_boot: FirstBootRequestKind::None,
                created_custody: false,
                preparation_required: false,
                legacy_marker: false,
                legacy_label: false,
                legacy_generation: Generation(0),
            }
        }
    }

    fn declare_input(identity: &AgentIdentity, declaration: Declaration<'_>) -> MobMachineInput {
        MobMachineInput::DeclareIdentityEntry {
            agent_identity: identity.clone(),
            profile_name: declaration.profile.to_string(),
            runtime_mode: declaration.runtime_mode,
            placement: declaration.placement,
            held_creation: declaration.held_creation,
            declared_migration_from: declaration.migration_from.map(str::to_string),
            intent_managed: declaration.intent_managed,
            session_memory_only: declaration.session_memory_only,
            resume_session_role: declaration.resume_role.map(str::to_string),
            first_boot: declaration.first_boot,
            created_custody: declaration.created_custody,
            preparation_required: declaration.preparation_required,
            legacy_marker: declaration.legacy_marker,
            legacy_label: declaration.legacy_label,
            legacy_generation: declaration.legacy_generation,
        }
    }

    /// The declared apply's verdict for one identity.
    fn declare(
        authority: &mut MobMachineAuthority,
        identity: &AgentIdentity,
        declaration: Declaration<'_>,
    ) -> IdentityEntryVerdict {
        let transition = MobMachineMutator::apply(authority, declare_input(identity, declaration))
            .expect("the declared apply answers every declaration");
        transition
            .effects()
            .iter()
            .find_map(|effect| match effect {
                MobMachineEffect::IdentityEntryDeclared {
                    agent_identity,
                    verdict,
                    ..
                } if agent_identity == identity => Some(*verdict),
                _ => None,
            })
            .expect("the declaration emits its verdict")
    }

    /// A role hold belongs to its entry: the one-entry unlist that ends an
    /// unseated entry ends its role hold with it, and so does the mob's
    /// reset, so a member seated later under the name inherits no hold
    /// (`role_hold_belongs_to_an_entry`). The seal ends no entry itself: it
    /// is refused while the unseated entry remains, and seals once the
    /// unlist ended it.
    #[test]
    fn a_role_hold_ends_with_its_entry_at_the_unlist_and_the_reset() {
        let held = |authority: &mut MobMachineAuthority, identity: &AgentIdentity| {
            assert_eq!(
                declare(
                    authority,
                    identity,
                    Declaration {
                        profile: "lead",
                        resume_role: Some("test"),
                        ..Declaration::default()
                    }
                ),
                IdentityEntryVerdict::RoleMigrationHeld,
                "no migration is declared from the role the session was built under"
            );
            assert_eq!(
                authority
                    .state()
                    .member_host_preparation_causes
                    .get(identity),
                Some(&HostPreparationCause::RoleMigrationUndeclared)
            );
        };
        let mut authority = MobMachineAuthority::new();
        let unlisted = AgentIdentity::from("unlisted-held-entry");
        held(&mut authority, &unlisted);
        assert!(
            seal_refused(&mut authority, std::collections::BTreeSet::new()),
            "the seal ends no unseated entry itself"
        );
        assert!(
            authority
                .state()
                .member_host_preparation_causes
                .contains_key(&unlisted),
            "the refused seal keeps the entry and its role hold"
        );
        assert_eq!(
            unlist(&mut authority, &unlisted),
            UnlistEntryVerdict::Removed
        );
        assert!(
            !authority
                .state()
                .identity_entry_origins
                .contains_key(&unlisted)
        );
        assert!(
            !authority
                .state()
                .member_host_preparation_causes
                .contains_key(&unlisted),
            "the unlist ends the role hold with the entry"
        );
        assert_eq!(
            seal(&mut authority, std::collections::BTreeSet::new()),
            DeclaredRosterSealVerdict::Sealed,
            "the seal seals once the unlist ended the entry"
        );

        let reset = AgentIdentity::from("reset-held-entry");
        held(&mut authority, &reset);
        begin_completion_lifecycle_quiesce(
            &mut authority,
            PlacedCompletionLifecycleIntentKind::Reset,
        );
        MobMachineMutator::apply(&mut authority, MobMachineInput::Reset)
            .expect("the reset of a mob with no member");
        assert!(authority.state().identity_entry_origins.is_empty());
        assert!(
            !authority
                .state()
                .member_host_preparation_causes
                .contains_key(&reset),
            "the reset ends the role hold with every entry"
        );
    }

    /// A seal ends no entry itself: while the roster leaves out an unseated
    /// Declared entry the one-entry unlist would end, the seal is refused
    /// and changes nothing, so every identity end of the declared apply is
    /// an unlist's, which names it.
    #[test]
    fn a_seal_is_refused_while_an_unseated_unlisted_entry_remains() {
        let mut authority = MobMachineAuthority::new();
        let entry = AgentIdentity::from("unseated-unlisted-entry");
        assert_eq!(
            declare(&mut authority, &entry, Declaration::default()),
            IdentityEntryVerdict::SeatOwed
        );
        let before = authority.state().clone();
        assert!(
            seal_refused(&mut authority, std::collections::BTreeSet::new()),
            "the seal is refused while the unseated entry remains"
        );
        assert_eq!(
            authority.state(),
            &before,
            "the refused seal changes nothing"
        );
        assert_eq!(
            seal(
                &mut authority,
                std::collections::BTreeSet::from([entry.clone()])
            ),
            DeclaredRosterSealVerdict::Sealed,
            "a roster that lists the entry seals"
        );
        assert_eq!(unlist(&mut authority, &entry), UnlistEntryVerdict::Removed);
        assert_eq!(
            seal(&mut authority, std::collections::BTreeSet::new()),
            DeclaredRosterSealVerdict::Sealed,
            "the seal seals once the unlist ended the entry"
        );
    }

    /// An unseated Declared entry the roster leaves out is no entry to end,
    /// and no cause to refuse the seal, while a host's intent row names it:
    /// the seal leaves an entry a host's intent row names as it is. The seal
    /// seals and the entry stands; the same seal without the intent row is
    /// refused while the entry remains.
    #[test]
    fn a_seal_leaves_an_unseated_entry_a_hosts_intent_row_names() {
        let mut authority = MobMachineAuthority::new();
        let entry = AgentIdentity::from("unseated-intent-named-entry");
        assert_eq!(
            declare(&mut authority, &entry, Declaration::default()),
            IdentityEntryVerdict::SeatOwed
        );
        let transition = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::SealDeclaredRoster {
                desired: std::collections::BTreeSet::new(),
                intent_named: std::collections::BTreeSet::from([entry.clone()]),
            },
        )
        .expect("the seal answers");
        assert!(
            transition.effects().iter().any(|effect| matches!(
                effect,
                MobMachineEffect::DeclaredRosterSealed {
                    verdict: DeclaredRosterSealVerdict::Sealed
                }
            )),
            "the seal seals: {:?}",
            transition.effects()
        );
        assert!(
            authority
                .state()
                .identity_entry_origins
                .contains_key(&entry),
            "the entry a host's intent row names stands"
        );
        assert!(
            seal_refused(&mut authority, std::collections::BTreeSet::new()),
            "without the intent row the seal is refused while the entry remains"
        );
    }

    /// The seal of a complete roster listing `desired`, no host's intent row
    /// naming any entry.
    fn seal(
        authority: &mut MobMachineAuthority,
        desired: std::collections::BTreeSet<AgentIdentity>,
    ) -> DeclaredRosterSealVerdict {
        let transition = MobMachineMutator::apply(
            authority,
            MobMachineInput::SealDeclaredRoster {
                desired,
                intent_named: std::collections::BTreeSet::new(),
            },
        )
        .expect("the seal answers");
        transition
            .effects()
            .iter()
            .find_map(|effect| match effect {
                MobMachineEffect::DeclaredRosterSealed { verdict } => Some(*verdict),
                _ => None,
            })
            .expect("the seal emits its verdict")
    }

    /// Whether MobMachine refused the seal of a complete roster listing
    /// `desired`, no host's intent row naming any entry
    /// (`SealDeclaredRosterRefused`: an unseated Declared entry it leaves out
    /// remains, which the one-entry unlist ends first). A refused seal
    /// answers its refusal only.
    fn seal_refused(
        authority: &mut MobMachineAuthority,
        desired: std::collections::BTreeSet<AgentIdentity>,
    ) -> bool {
        let transition = MobMachineMutator::apply(
            authority,
            MobMachineInput::SealDeclaredRoster {
                desired,
                intent_named: std::collections::BTreeSet::new(),
            },
        )
        .expect("the seal answers");
        let refused = transition
            .effects()
            .iter()
            .any(|effect| matches!(effect, MobMachineEffect::DeclaredRosterSealRefused));
        if refused {
            assert_eq!(
                transition.effects().len(),
                1,
                "a refused seal answers its refusal only"
            );
        }
        refused
    }

    /// Open `member`'s seat ladder at `generation` with entry custody, as
    /// the declared apply's seat opens it.
    fn open_custody_seat_ladder(
        authority: &mut MobMachineAuthority,
        member: &SeatedMember,
        generation: Generation,
    ) {
        let profile_material_digest = "declared-seat-profile-digest".to_string();
        MobMachineMutator::apply(
            authority,
            MobMachineInput::AuthorizeSpawnProfile {
                agent_identity: member.identity.clone(),
                profile_name: "test".to_string(),
                model: "test-model".to_string(),
                profile_material_digest: profile_material_digest.clone(),
                tool_config_digest: "test-tool-config-digest".to_string(),
                skills_digest: "test-skills-digest".to_string(),
                provider_params_digest: None,
                output_schema_digest: None,
                external_addressable: false,
                resolved_spec_digest: None,
            },
        )
        .expect("the seat's profile is authorized");
        MobMachineMutator::apply(
            authority,
            MobMachineInput::BeginSpawnExec {
                agent_identity: member.identity.clone(),
                agent_runtime_id: member.runtime_id.clone(),
                fence_token: member.fence_token,
                generation,
                profile_material_digest,
                external_addressable: false,
                runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                bridge_session_id: Some(member.session_id.clone()),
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
                entry_custody: true,
                created_custody: false,
                member_work_orders_required: false,
            },
        )
        .expect("the seat opens its ladder with entry custody");
    }

    /// A dormant seat of `member` at `generation` on `session_id`, archived
    /// or not.
    fn seat_on(
        member: &SeatedMember,
        generation: Generation,
        session_id: &SessionId,
        session_archived: bool,
        session_unborn: bool,
    ) -> MobMachineInput {
        MobMachineInput::CommitDormantSeat {
            agent_identity: member.identity.clone(),
            agent_runtime_id: member.runtime_id.clone(),
            fence_token: member.fence_token,
            generation,
            external_addressable: false,
            runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
            bridge_session_id: session_id.clone(),
            member_peer_endpoint: None,
            session_archived,
            kickoff_owed: false,
            session_unborn,
            fresh_launch: session_unborn,
            definition_wiring_exempt: false,
        }
    }

    /// Each declaration answers exactly one verdict, decided from the
    /// declaration and the member's facts, and writes only what the verdict
    /// owes: an unseated entry with its cause, or a role hold; a refusal, a
    /// deferral and a kept seat write nothing.
    #[test]
    fn the_declared_apply_answers_one_verdict_per_identity() {
        let mut authority = MobMachineAuthority::new();
        let seated = seat_live_entry_member(&mut authority, "seated-entry", 71);
        let worker = seat_live_member_with_endpoint(&mut authority, "held-name-worker", 72);
        let kept = authority.state().clone();
        assert_eq!(
            declare(&mut authority, &seated.identity, Declaration::default()),
            IdentityEntryVerdict::Kept
        );
        assert_eq!(authority.state(), &kept, "a kept seat writes nothing");
        assert_eq!(
            declare(
                &mut authority,
                &seated.identity,
                Declaration {
                    runtime_mode: SpawnPolicyRuntimeMode::TurnDriven,
                    ..Declaration::default()
                }
            ),
            IdentityEntryVerdict::RuntimeModeRestamp
        );
        assert_eq!(
            declare(
                &mut authority,
                &seated.identity,
                Declaration {
                    profile: "lead",
                    migration_from: Some("test"),
                    ..Declaration::default()
                }
            ),
            IdentityEntryVerdict::RoleMigrate
        );
        assert_eq!(
            declare(
                &mut authority,
                &seated.identity,
                Declaration {
                    profile: "lead",
                    migration_from: Some("another"),
                    ..Declaration::default()
                }
            ),
            IdentityEntryVerdict::RoleMigrationHeld,
            "a migration declared from another role than the member's is no migration"
        );
        assert_eq!(
            authority
                .state()
                .member_host_preparation_causes
                .get(&seated.identity),
            Some(&HostPreparationCause::RoleMigrationUndeclared)
        );
        assert_eq!(
            declare(&mut authority, &seated.identity, Declaration::default()),
            IdentityEntryVerdict::Kept
        );
        assert!(
            authority.state().member_host_preparation_causes.is_empty(),
            "an apply that restores the role ends the hold"
        );
        for declaration in [
            Declaration {
                profile: "lead",
                session_memory_only: true,
                ..Declaration::default()
            },
            Declaration {
                runtime_mode: SpawnPolicyRuntimeMode::TurnDriven,
                session_memory_only: true,
                ..Declaration::default()
            },
        ] {
            assert_eq!(
                declare(&mut authority, &seated.identity, declaration),
                IdentityEntryVerdict::RoleRotate,
                "a session that lives in memory only moves to a fresh one"
            );
        }

        let fresh = AgentIdentity::from("owed-entry");
        assert_eq!(
            declare(&mut authority, &fresh, Declaration::default()),
            IdentityEntryVerdict::SeatOwed
        );
        let hosted = AgentIdentity::from("hosted-entry");
        assert_eq!(
            declare(
                &mut authority,
                &hosted,
                Declaration {
                    placement: EntryPlacementKind::External,
                    ..Declaration::default()
                }
            ),
            IdentityEntryVerdict::HostedOnFirstUse
        );
        let held = AgentIdentity::from("held-entry");
        assert_eq!(
            declare(
                &mut authority,
                &held,
                Declaration {
                    held_creation: true,
                    ..Declaration::default()
                }
            ),
            IdentityEntryVerdict::AwaitHeldCreation
        );
        let state = authority.state();
        for (identity, cause) in [
            (&fresh, UnseatedEntryCause::SeatOwed),
            (&hosted, UnseatedEntryCause::HostedOnFirstUse),
            (&held, UnseatedEntryCause::HeldCreation),
        ] {
            assert_eq!(
                state.identity_entry_origins.get(identity),
                Some(&IdentityEntryOrigin::Declared)
            );
            assert_eq!(state.identity_entry_unseated.get(identity), Some(&cause));
        }
        assert!(
            MobMachineAuthority::recover_from_state(state.clone()).is_ok(),
            "unseated entries with their causes recover"
        );

        assert_eq!(
            declare(&mut authority, &worker.identity, Declaration::default()),
            IdentityEntryVerdict::RefusedNameHeldByWorker
        );
        let adopted = AgentIdentity::from("adopted-elsewhere");
        assert_eq!(
            declare(
                &mut authority,
                &adopted,
                Declaration {
                    intent_managed: true,
                    ..Declaration::default()
                }
            ),
            IdentityEntryVerdict::RefusedHostAdopted
        );
        let in_flight = SeatedMember {
            identity: AgentIdentity::from("ladder-open"),
            runtime_id: AgentRuntimeId::from("ladder-open:0"),
            session_id: SessionId::from("ladder-open-session"),
            fence_token: FenceToken(9),
        };
        open_seat_ladder(&mut authority, &in_flight, Generation(0));
        let ladder_open = authority.state().clone();
        assert_eq!(
            declare(&mut authority, &in_flight.identity, Declaration::default()),
            IdentityEntryVerdict::LifecycleInFlight
        );
        assert_eq!(authority.state(), &ladder_open, "a deferral writes nothing");
        assert!(
            !authority
                .state()
                .identity_entry_origins
                .contains_key(&worker.identity)
                && !authority
                    .state()
                    .identity_entry_origins
                    .contains_key(&adopted),
            "a refusal writes nothing"
        );

        begin_completion_lifecycle_quiesce(
            &mut authority,
            PlacedCompletionLifecycleIntentKind::Stop,
        );
        MobMachineMutator::apply(&mut authority, MobMachineInput::Stop).expect("stop");
        assert_eq!(
            declare(&mut authority, &fresh, Declaration::default()),
            IdentityEntryVerdict::MobNotRunning
        );
    }

    /// The read of a member's lifecycle operation in flight
    /// (`member_lifecycle_in_flight_for_identity`, which a host's wait for
    /// the operation to settle reads) is the fact the declared apply's
    /// verdict rule defers on: each in-flight fact alone leaves the
    /// declaration of a seated entry to the next apply and reads in flight,
    /// and with none of them the seat is kept and nothing reads in flight.
    /// The states are built from the settled one with one fact added, and
    /// decided without the debug invariant check, which a single added fact
    /// can break: the row pins the facts the verdict reads, one by one.
    #[test]
    fn the_lifecycle_in_flight_read_is_the_declared_apply_s_deferral_fact() {
        type AddFact = fn(&mut MobMachineState, &SeatedMember);
        let mut authority = MobMachineAuthority::new();
        let seated = seat_live_entry_member(&mut authority, "settled-entry", 81);
        let settled = authority.state().clone();
        assert!(!settled.member_lifecycle_in_flight_for_identity(&seated.identity));
        assert_eq!(
            declare(&mut authority, &seated.identity, Declaration::default()),
            IdentityEntryVerdict::Kept
        );
        let facts: [(&str, AddFact); 7] = [
            ("its spawn", |state, member| {
                state
                    .spawn_exec_phase
                    .insert(member.identity.clone(), SpawnExecPhase::MaterializePending);
            }),
            ("a wake", |state, member| {
                state
                    .member_wake_attempts
                    .insert(member.identity.clone(), 1);
            }),
            ("its retirement", |state, member| {
                state
                    .member_state_markers
                    .insert(member.runtime_id.clone(), MobMemberState::Retiring);
            }),
            ("its entry's removal", |state, member| {
                state
                    .identity_entry_removing
                    .insert(member.identity.clone());
            }),
            ("its entry's archive", |state, member| {
                state
                    .identity_entry_archiving
                    .insert(member.identity.clone());
            }),
            ("its held construction", |state, member| {
                state
                    .identity_entry_constructions_held
                    .insert(member.identity.clone(), 1);
            }),
            ("its activating construction", |state, member| {
                state
                    .identity_entry_constructions_activating
                    .insert(member.identity.clone(), 1);
            }),
        ];
        for (fact, add) in facts {
            let mut state = settled.clone();
            add(&mut state, &seated);
            assert!(
                state.member_lifecycle_in_flight_for_identity(&seated.identity),
                "{fact} reads in flight"
            );
            let mut snapshot = authority.snapshot();
            snapshot.state = state;
            authority.restore_snapshot(snapshot);
            let transition = authority
                .apply_without_invariant_validation(declare_input(
                    &seated.identity,
                    Declaration::default(),
                ))
                .expect("the declared apply answers every declaration");
            let verdict = transition
                .effects()
                .iter()
                .find_map(|effect| match effect {
                    MobMachineEffect::IdentityEntryDeclared {
                        agent_identity,
                        verdict,
                        ..
                    } if agent_identity == &seated.identity => Some(*verdict),
                    _ => None,
                })
                .expect("the declaration emits its verdict");
            assert_eq!(
                verdict,
                IdentityEntryVerdict::LifecycleInFlight,
                "{fact} leaves the declaration to the next apply"
            );
        }
    }

    /// A candidate (NonAuthoritative) composition declares and seals
    /// nothing: every declaration is refused and neither step changes the
    /// machine.
    #[test]
    fn a_candidate_composition_declares_and_seals_nothing() {
        let mut authority = MobMachineAuthority::new();
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::SeedMemberResidency {
                policy: MemberRestorePolicyKind::OnDemand,
                composition_authority: CompositionAuthorityKind::NonAuthoritative,
                host_pending: std::collections::BTreeSet::new(),
            },
        )
        .expect("seed a candidate composition");
        let before = authority.state().clone();
        assert_eq!(
            declare(
                &mut authority,
                &AgentIdentity::from("candidate-entry"),
                Declaration::default()
            ),
            IdentityEntryVerdict::RefusedNonAuthoritative
        );
        assert_eq!(
            seal(&mut authority, std::collections::BTreeSet::new()),
            DeclaredRosterSealVerdict::NonAuthoritative
        );
        assert_eq!(authority.state(), &before, "a candidate writes nothing");
    }

    /// The declared apply's verdict for one identity and the verdict its
    /// effect reports an authoritative composition would give
    /// (`would_be`).
    fn declare_reported(
        authority: &mut MobMachineAuthority,
        identity: &AgentIdentity,
        declaration: Declaration<'_>,
    ) -> (IdentityEntryVerdict, Option<IdentityEntryVerdict>) {
        let transition = MobMachineMutator::apply(authority, declare_input(identity, declaration))
            .expect("the declared apply answers every declaration");
        transition
            .effects()
            .iter()
            .find_map(|effect| match effect {
                MobMachineEffect::IdentityEntryDeclared {
                    agent_identity,
                    verdict,
                    would_be,
                    ..
                } if agent_identity == identity => Some((*verdict, *would_be)),
                _ => None,
            })
            .expect("the declaration emits its verdict")
    }

    /// Why the declared apply's verdict rule (`identity_entry_verdict`) never
    /// gives `verdict` to an authoritative composition; `None` when it does.
    /// Exhaustive: a new verdict is classified here, and the candidate
    /// comparison covers every one the rule gives.
    fn not_given_by_the_verdict_rule(verdict: IdentityEntryVerdict) -> Option<&'static str> {
        match verdict {
            IdentityEntryVerdict::Kept
            | IdentityEntryVerdict::SeatOwed
            | IdentityEntryVerdict::HostedOnFirstUse
            | IdentityEntryVerdict::AwaitHeldCreation
            | IdentityEntryVerdict::PreparationPending
            | IdentityEntryVerdict::RuntimeModeRestamp
            | IdentityEntryVerdict::RoleMigrate
            | IdentityEntryVerdict::RoleRotate
            | IdentityEntryVerdict::RoleMigrationHeld
            | IdentityEntryVerdict::LifecycleInFlight
            | IdentityEntryVerdict::RefusedNameHeldByWorker
            | IdentityEntryVerdict::RefusedHostAdopted
            | IdentityEntryVerdict::RecordOnly => None,
            IdentityEntryVerdict::RefusedNonAuthoritative => Some("a candidate's own refusal"),
            IdentityEntryVerdict::MobNotRunning => Some("a stopped mob is answered first"),
            IdentityEntryVerdict::RefusedNameOwnedByCreated
            | IdentityEntryVerdict::RefusedNameTombstoned
            | IdentityEntryVerdict::RefusedNameUnreadable => {
                Some("a reserved or store-owned name is answered first")
            }
        }
    }

    /// The number of verdicts the declared apply's rule gives an
    /// authoritative composition (`not_given_by_the_verdict_rule` answers
    /// `None`).
    const AUTHORITATIVE_VERDICTS: usize = 13;

    /// A candidate composition's refusal reports, as `would_be`, the verdict
    /// an authoritative composition gives the same declaration over the
    /// same state, for every verdict the declared apply's rule gives an
    /// authoritative composition: each shape is declared to an authoritative
    /// mob and to a candidate mob whose state differs only in its
    /// composition authority. The candidate writes nothing, and an
    /// authoritative declaration reports no would-be verdict.
    ///
    /// RED: pass `false` for `intent_managed` in the candidate arm's would-be
    /// call: the host-adopted shape reports `SeatOwed`, not
    /// `RefusedHostAdopted`.
    #[test]
    fn a_candidate_refusal_reports_the_authoritative_verdict_of_every_shape() {
        let mut base = MobMachineAuthority::new();
        let seated = seat_live_entry_member(&mut base, "would-be-seated", 81);
        let worker = seat_live_member_with_endpoint(&mut base, "would-be-worker", 82);
        let archived = AgentIdentity::from("would-be-archived");
        recover_created(&mut base, &archived, RecoveredPresence::Archived, None);
        let in_flight = SeatedMember {
            identity: AgentIdentity::from("would-be-ladder"),
            runtime_id: AgentRuntimeId::from("would-be-ladder:0"),
            session_id: SessionId::from("would-be-ladder-session"),
            fence_token: FenceToken(19),
        };
        open_seat_ladder(&mut base, &in_flight, Generation(0));
        let fresh = AgentIdentity::from("would-be-fresh");
        let state = base.state().clone();

        type Shape<'a> = (
            &'a AgentIdentity,
            fn() -> Declaration<'static>,
            IdentityEntryVerdict,
        );
        let shapes: [Shape<'_>; AUTHORITATIVE_VERDICTS] = [
            (
                &seated.identity,
                Declaration::default,
                IdentityEntryVerdict::Kept,
            ),
            (&fresh, Declaration::default, IdentityEntryVerdict::SeatOwed),
            (
                &fresh,
                || Declaration {
                    placement: EntryPlacementKind::Placed,
                    ..Declaration::default()
                },
                IdentityEntryVerdict::HostedOnFirstUse,
            ),
            (
                &fresh,
                || Declaration {
                    held_creation: true,
                    ..Declaration::default()
                },
                IdentityEntryVerdict::AwaitHeldCreation,
            ),
            (
                &fresh,
                || Declaration {
                    preparation_required: true,
                    ..Declaration::default()
                },
                IdentityEntryVerdict::PreparationPending,
            ),
            (
                &seated.identity,
                || Declaration {
                    runtime_mode: SpawnPolicyRuntimeMode::TurnDriven,
                    ..Declaration::default()
                },
                IdentityEntryVerdict::RuntimeModeRestamp,
            ),
            (
                &seated.identity,
                || Declaration {
                    profile: "lead",
                    migration_from: Some("test"),
                    ..Declaration::default()
                },
                IdentityEntryVerdict::RoleMigrate,
            ),
            (
                &seated.identity,
                || Declaration {
                    profile: "lead",
                    session_memory_only: true,
                    ..Declaration::default()
                },
                IdentityEntryVerdict::RoleRotate,
            ),
            (
                &seated.identity,
                || Declaration {
                    profile: "lead",
                    ..Declaration::default()
                },
                IdentityEntryVerdict::RoleMigrationHeld,
            ),
            (
                &in_flight.identity,
                Declaration::default,
                IdentityEntryVerdict::LifecycleInFlight,
            ),
            (
                &worker.identity,
                Declaration::default,
                IdentityEntryVerdict::RefusedNameHeldByWorker,
            ),
            (
                &fresh,
                || Declaration {
                    intent_managed: true,
                    ..Declaration::default()
                },
                IdentityEntryVerdict::RefusedHostAdopted,
            ),
            (
                &archived,
                || Declaration {
                    created_custody: true,
                    ..Declaration::default()
                },
                IdentityEntryVerdict::RecordOnly,
            ),
        ];

        let mut covered = std::collections::BTreeSet::new();
        for (identity, declaration, expected) in shapes {
            let mut authoritative = MobMachineAuthority::recover_from_state(state.clone())
                .expect("the authoritative composition recovers");
            let (verdict, would_be) = declare_reported(&mut authoritative, identity, declaration());
            assert_eq!(
                verdict, expected,
                "{identity:?}: the shape's authoritative verdict"
            );
            assert_eq!(
                would_be, None,
                "{identity:?}: an authoritative declaration reports no would-be verdict"
            );

            let mut candidate_state = state.clone();
            candidate_state.composition_authority = CompositionAuthorityKind::NonAuthoritative;
            let mut candidate = MobMachineAuthority::recover_from_state(candidate_state.clone())
                .expect("the candidate composition recovers");
            let (refusal, would_be) = declare_reported(&mut candidate, identity, declaration());
            assert_eq!(
                refusal,
                IdentityEntryVerdict::RefusedNonAuthoritative,
                "{identity:?}: a candidate declares nothing"
            );
            assert_eq!(
                would_be,
                Some(verdict),
                "{identity:?}: the candidate reports the authoritative verdict"
            );
            assert_eq!(
                candidate.state(),
                &candidate_state,
                "{identity:?}: a candidate writes nothing"
            );
            assert_eq!(
                not_given_by_the_verdict_rule(verdict),
                None,
                "{identity:?}: {verdict:?}"
            );
            covered.insert(verdict);
        }
        assert_eq!(
            covered.len(),
            AUTHORITATIVE_VERDICTS,
            "every verdict the rule gives an authoritative composition is compared once: \
             {covered:?}"
        );
    }

    /// Why the declared apply's verdict rule never gives `verdict` to an
    /// authoritative composition for a listed legacy member (a member a host
    /// seated before identity entries existed, which the apply's adoption makes
    /// the identity's entry or leaves a worker's); `None` when it does.
    /// Exhaustive: a new verdict is classified here, and the legacy comparison
    /// covers every one the rule gives such a member.
    fn not_given_for_a_legacy_member(verdict: IdentityEntryVerdict) -> Option<&'static str> {
        match verdict {
            IdentityEntryVerdict::Kept
            | IdentityEntryVerdict::RuntimeModeRestamp
            | IdentityEntryVerdict::RoleMigrate
            | IdentityEntryVerdict::RoleRotate
            | IdentityEntryVerdict::RoleMigrationHeld
            | IdentityEntryVerdict::LifecycleInFlight
            | IdentityEntryVerdict::RefusedNameHeldByWorker
            | IdentityEntryVerdict::RefusedHostAdopted => None,
            IdentityEntryVerdict::SeatOwed
            | IdentityEntryVerdict::HostedOnFirstUse
            | IdentityEntryVerdict::AwaitHeldCreation
            | IdentityEntryVerdict::PreparationPending => {
                Some("an unseated identity's: a legacy member is seated")
            }
            IdentityEntryVerdict::RecordOnly => Some("a store-owned update's"),
            IdentityEntryVerdict::RefusedNonAuthoritative
            | IdentityEntryVerdict::MobNotRunning
            | IdentityEntryVerdict::RefusedNameOwnedByCreated
            | IdentityEntryVerdict::RefusedNameTombstoned
            | IdentityEntryVerdict::RefusedNameUnreadable => not_given_by_the_verdict_rule(verdict),
        }
    }

    /// The number of verdicts the declared apply's rule gives an
    /// authoritative composition for a listed legacy member
    /// (`not_given_for_a_legacy_member` answers `None`).
    const LEGACY_MEMBER_VERDICTS: usize = 8;

    /// A listed legacy member, for the legacy comparison.
    #[derive(Debug, Clone, Copy)]
    enum LegacyMember {
        /// One of the member shapes the legacy adoption tells apart.
        Shape(AdoptionShape),
        /// A worker member whose spawn committed its membership and whose
        /// activation is in flight (a candidate composition never holds a
        /// wake attempt, `candidate_composition_never_wakes`).
        Activating,
    }

    /// An authority holding `member` under `name`, seated as a host seated
    /// it before identity entries existed: no entry holds the name.
    fn legacy_member(member: LegacyMember, name: &str) -> (MobMachineAuthority, AgentIdentity) {
        match member {
            LegacyMember::Shape(shape) => adoption_member(shape, name),
            LegacyMember::Activating => {
                let mut authority = MobMachineAuthority::new();
                let identity = AgentIdentity::from(name);
                seed_membership_committed_member_with(
                    &mut authority,
                    &identity,
                    &AgentRuntimeId(format!("{name}:0")),
                    false,
                    false,
                );
                (authority, identity)
            }
        }
    }

    /// One shape of the legacy comparison: the member, the adoption's
    /// observation of it (both marks, `stale` when it names an incarnation
    /// after the current one), the declaration, and the verdict the
    /// authoritative apply gives it.
    struct LegacyShape {
        member: LegacyMember,
        marker: bool,
        label: bool,
        stale: bool,
        declaration: fn() -> Declaration<'static>,
        expected: IdentityEntryVerdict,
    }

    /// A candidate composition's refusal reports, as `would_be`, the verdict
    /// an authoritative composition gives a listed legacy member (a member a
    /// host seated before identity entries existed), for every verdict the
    /// declared apply's rule gives such a member. Each shape runs the declared
    /// apply's own steps against an authoritative mob and against a candidate
    /// mob whose state differs only in its composition authority: the
    /// adoption of the member from the shell's observation
    /// (`AdoptLegacyIdentityEntry`, which the apply offers unless the
    /// identity store manages the identity), then the declaration, which
    /// carries the observation the adoption decided on. The authoritative
    /// adoption makes the member the identity's entry, or leaves it a
    /// worker's; the candidate's adopts nothing, and MobMachine decides its
    /// `would_be` on the basis the authoritative adoption gives
    /// (`legacy_adoption_verdict`). The candidate writes nothing.
    ///
    /// RED (`RED-B-candidate-skips-helper.patch`): the candidate arm's
    /// would-be call passes the raw `worker_holds_name` (a seated member that
    /// is no entry): the adopted local member reports
    /// `RefusedNameHeldByWorker`, not `Kept`.
    #[test]
    fn a_candidate_refusal_reports_the_authoritative_verdict_of_every_legacy_shape() {
        use AdoptionShape::{BoundToNoSession, Local, Placed, Retiring};
        let shapes = [
            // The adoption makes the member the identity's entry.
            LegacyShape {
                member: LegacyMember::Shape(Local),
                marker: true,
                label: true,
                stale: false,
                declaration: Declaration::default,
                expected: IdentityEntryVerdict::Kept,
            },
            LegacyShape {
                member: LegacyMember::Shape(Local),
                marker: true,
                label: false,
                stale: false,
                declaration: || Declaration {
                    runtime_mode: SpawnPolicyRuntimeMode::TurnDriven,
                    ..Declaration::default()
                },
                expected: IdentityEntryVerdict::RuntimeModeRestamp,
            },
            LegacyShape {
                member: LegacyMember::Shape(Local),
                marker: false,
                label: true,
                stale: false,
                declaration: || Declaration {
                    profile: "lead",
                    migration_from: Some("test"),
                    ..Declaration::default()
                },
                expected: IdentityEntryVerdict::RoleMigrate,
            },
            LegacyShape {
                member: LegacyMember::Shape(Local),
                marker: true,
                label: true,
                stale: false,
                declaration: || Declaration {
                    profile: "lead",
                    session_memory_only: true,
                    ..Declaration::default()
                },
                expected: IdentityEntryVerdict::RoleRotate,
            },
            LegacyShape {
                member: LegacyMember::Shape(Local),
                marker: true,
                label: true,
                stale: false,
                declaration: || Declaration {
                    profile: "lead",
                    ..Declaration::default()
                },
                expected: IdentityEntryVerdict::RoleMigrationHeld,
            },
            LegacyShape {
                member: LegacyMember::Activating,
                marker: true,
                label: true,
                stale: false,
                declaration: Declaration::default,
                expected: IdentityEntryVerdict::LifecycleInFlight,
            },
            // The adoption leaves the name a worker's.
            LegacyShape {
                member: LegacyMember::Shape(Local),
                marker: false,
                label: false,
                stale: false,
                declaration: Declaration::default,
                expected: IdentityEntryVerdict::RefusedNameHeldByWorker,
            },
            LegacyShape {
                member: LegacyMember::Shape(Local),
                marker: true,
                label: true,
                stale: true,
                declaration: Declaration::default,
                expected: IdentityEntryVerdict::RefusedNameHeldByWorker,
            },
            LegacyShape {
                member: LegacyMember::Shape(Placed),
                marker: true,
                label: true,
                stale: false,
                declaration: Declaration::default,
                expected: IdentityEntryVerdict::RefusedNameHeldByWorker,
            },
            LegacyShape {
                member: LegacyMember::Shape(BoundToNoSession),
                marker: true,
                label: true,
                stale: false,
                declaration: Declaration::default,
                expected: IdentityEntryVerdict::RefusedNameHeldByWorker,
            },
            LegacyShape {
                member: LegacyMember::Shape(Retiring),
                marker: true,
                label: true,
                stale: false,
                declaration: Declaration::default,
                expected: IdentityEntryVerdict::RefusedNameHeldByWorker,
            },
            // The identity store manages the identity: no adoption is offered.
            LegacyShape {
                member: LegacyMember::Shape(Local),
                marker: true,
                label: true,
                stale: false,
                declaration: || Declaration {
                    intent_managed: true,
                    ..Declaration::default()
                },
                expected: IdentityEntryVerdict::RefusedHostAdopted,
            },
        ];

        let mut covered = std::collections::BTreeSet::new();
        for shape in shapes {
            let (base, identity) = legacy_member(shape.member, "legacy-would-be");
            let state = base.state().clone();
            let current = state
                .identity_runtime_generations
                .get(&identity)
                .copied()
                .expect("a seated member has an incarnation");
            let generation = if shape.stale {
                Generation(current.0 + 1)
            } else {
                current
            };
            let observed = Observed {
                marker: shape.marker,
                label: shape.label,
                listed: true,
                intent_row: false,
            };
            // The apply offers the adoption, and its declaration carries the
            // observation, unless the identity store manages the identity.
            let offered = !(shape.declaration)().intent_managed;
            let declaration = || {
                let declaration = (shape.declaration)();
                if offered {
                    Declaration {
                        legacy_marker: shape.marker,
                        legacy_label: shape.label,
                        legacy_generation: generation,
                        ..declaration
                    }
                } else {
                    declaration
                }
            };
            let label = format!(
                "{:?} {observed:?} stale {}: {:?}",
                shape.member, shape.stale, shape.expected
            );

            let mut authoritative = MobMachineAuthority::recover_from_state(state.clone())
                .expect("the authoritative composition recovers");
            if offered {
                adopt_legacy(&mut authoritative, &identity, generation, observed);
            }
            let (verdict, would_be) =
                declare_reported(&mut authoritative, &identity, declaration());
            assert_eq!(
                verdict, shape.expected,
                "{label}: the authoritative adoption, then its verdict"
            );
            assert_eq!(
                would_be, None,
                "{label}: an authoritative declaration reports no would-be verdict"
            );

            let mut candidate_state = state.clone();
            candidate_state.composition_authority = CompositionAuthorityKind::NonAuthoritative;
            let mut candidate = MobMachineAuthority::recover_from_state(candidate_state.clone())
                .expect("the candidate composition recovers");
            if offered {
                assert_eq!(
                    adopt_legacy(&mut candidate, &identity, generation, observed),
                    LegacyIdentityEntryAdoptionKind::NonAuthoritative,
                    "{label}: a candidate adopts nothing"
                );
            }
            let (refusal, would_be) = declare_reported(&mut candidate, &identity, declaration());
            assert_eq!(
                refusal,
                IdentityEntryVerdict::RefusedNonAuthoritative,
                "{label}: a candidate declares nothing"
            );
            assert_eq!(
                would_be,
                Some(verdict),
                "{label}: the candidate reports the authoritative verdict"
            );
            assert_eq!(
                candidate.state(),
                &candidate_state,
                "{label}: a candidate writes nothing"
            );
            assert_eq!(
                not_given_for_a_legacy_member(verdict),
                None,
                "{label}: {verdict:?}"
            );
            covered.insert(verdict);
        }
        assert_eq!(
            covered.len(),
            LEGACY_MEMBER_VERDICTS,
            "every verdict the rule gives a listed legacy member is compared: {covered:?}"
        );
    }

    /// The seal of a complete roster unlists Declared entries only: a seated
    /// one is marked, a worker is never touched, and an entry listed again
    /// before its retirement started loses its mark. An unseated one is the
    /// one-entry unlist's to end: the seal is refused while it remains, and
    /// seals once the unlist ended it.
    #[test]
    fn the_seal_unlists_declared_entries_and_never_a_worker() {
        let mut authority = MobMachineAuthority::new();
        let listed = seat_live_entry_member(&mut authority, "listed-entry", 73);
        let unlisted = seat_live_entry_member(&mut authority, "unlisted-entry", 74);
        let worker = seat_live_member_with_endpoint(&mut authority, "unlisted-worker", 75);
        let unseated = AgentIdentity::from("unseated-entry");
        assert_eq!(
            declare(&mut authority, &unseated, Declaration::default()),
            IdentityEntryVerdict::SeatOwed
        );
        assert!(
            seal_refused(
                &mut authority,
                std::collections::BTreeSet::from([listed.identity.clone()])
            ),
            "the seal is refused while the unseated entry it leaves out remains"
        );
        assert!(
            authority.state().identity_entry_retiring.is_empty(),
            "the refused seal marks nothing"
        );
        assert_eq!(
            unlist(&mut authority, &unseated),
            UnlistEntryVerdict::Removed
        );
        assert_eq!(
            seal(
                &mut authority,
                std::collections::BTreeSet::from([listed.identity.clone()])
            ),
            DeclaredRosterSealVerdict::Sealed
        );
        let state = authority.state();
        assert_eq!(
            state.identity_entry_retiring,
            std::collections::BTreeSet::from([unlisted.identity.clone()])
        );
        assert!(
            !state.identity_entry_origins.contains_key(&unseated),
            "the unlist ended the unseated entry"
        );
        assert!(!state.identity_entry_unseated.contains_key(&unseated));
        assert!(
            state.identity_to_runtime.contains_key(&worker.identity)
                && !state.identity_entry_retiring.contains(&worker.identity),
            "a worker is never unlisted"
        );
        assert_eq!(
            seal(
                &mut authority,
                std::collections::BTreeSet::from([
                    listed.identity.clone(),
                    unlisted.identity.clone()
                ])
            ),
            DeclaredRosterSealVerdict::Sealed
        );
        assert!(
            authority.state().identity_entry_retiring.is_empty(),
            "an entry listed again before its retirement started loses its mark"
        );
    }

    /// The seal leaves an unlisted member whose spawn is still in flight (its
    /// ladder committed its membership, not its activation) to a later seal,
    /// as it leaves an unseated entry whose ladder is open: it neither marks
    /// the member nor removes the entry, and a seal once the ladder ended
    /// marks the member. No marked entry's member has a spawn in flight
    /// (`marked_entry_has_no_spawn_in_flight`): recovery refuses such a
    /// state.
    #[test]
    fn the_seal_defers_a_member_whose_spawn_is_in_flight() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("in-flight-entry");
        let runtime_id = AgentRuntimeId::from("in-flight-entry:0");
        seed_membership_committed_member_with(&mut authority, &identity, &runtime_id, false, true);
        assert_eq!(
            authority.state().identity_entry_origins.get(&identity),
            Some(&IdentityEntryOrigin::Declared),
            "the membership commit of a ladder holding the entry's custody records the entry"
        );
        assert_eq!(
            seal(&mut authority, std::collections::BTreeSet::new()),
            DeclaredRosterSealVerdict::Sealed
        );
        let state = authority.state();
        assert!(
            !state.identity_entry_retiring.contains(&identity),
            "the seal marks no member whose spawn is in flight"
        );
        assert_eq!(
            state.identity_entry_origins.get(&identity),
            Some(&IdentityEntryOrigin::Declared),
            "nor removes its entry"
        );

        let mut marked = authority.state().clone();
        marked.identity_entry_retiring.insert(identity.clone());
        let refusal = MobMachineAuthority::recover_from_state(marked)
            .err()
            .map(|error| error.to_string());
        assert!(
            refusal.as_deref().is_some_and(|refusal| {
                refusal.contains("'marked_entry_has_no_spawn_in_flight'")
            }),
            "recovery refuses an entry marked while its member's spawn is in flight: {refusal:?}"
        );

        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::CommitSpawnActivation {
                agent_identity: identity.clone(),
            },
        )
        .expect("the activation ends the ladder");
        assert_eq!(
            seal(&mut authority, std::collections::BTreeSet::new()),
            DeclaredRosterSealVerdict::Sealed
        );
        assert!(
            authority
                .state()
                .identity_entry_retiring
                .contains(&identity),
            "a seal once the ladder ended marks the member"
        );
    }

    /// A dormant seat brings an identity entry back on the archived session
    /// its member was last bound to, and on that session only, while the
    /// record stands; a fresh seat takes over once the record is let go
    /// (`ForgetArchivedSession`, for the session the record names only).
    #[test]
    fn a_dormant_seat_revives_an_entry_on_its_archived_session_only() {
        let (mut authority, member) = dormant_member_authority("revived-entry");
        authority
            .apply_signal(recover_entry_signal(&member.identity, &member.runtime_id))
            .expect("the replay records the entry");
        retire_and_archive(&mut authority, &member);
        let next = SeatedMember {
            identity: member.identity.clone(),
            runtime_id: AgentRuntimeId::from("revived-entry:1"),
            session_id: member.session_id.clone(),
            fence_token: FenceToken(8),
        };
        let fresh_session = SessionId::from("revived-entry-fresh-session");
        open_custody_seat_ladder(&mut authority, &next, Generation(1));
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                seat_on(&next, Generation(1), &fresh_session, false, true)
            )
            .is_err(),
            "a fresh seat is refused while the archived session record stands"
        );
        let mut revived = authority.fork();
        MobMachineMutator::apply(
            &mut revived,
            seat_on(&next, Generation(1), &member.session_id, true, false),
        )
        .expect("the seat revives the entry on its archived session");
        let state = revived.state();
        assert_eq!(
            state.member_session_bindings.get(&member.identity),
            Some(&member.session_id)
        );
        assert_eq!(
            state.member_materialization.get(&member.identity),
            Some(&MemberMaterializationPhase::Dormant),
            "the revived entry is seated Dormant"
        );
        assert!(!state.identity_entry_unseated.contains_key(&member.identity));
        assert!(
            !state
                .identity_entry_archived_sessions
                .contains_key(&member.identity)
        );
        assert_eq!(
            state.identity_entry_origins.get(&member.identity),
            Some(&IdentityEntryOrigin::Declared)
        );

        assert!(
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::ForgetArchivedSession {
                    agent_identity: member.identity.clone(),
                    session_id: fresh_session.clone(),
                    reason: ArchivedSessionForgetReason::SessionAbsent,
                }
            )
            .is_err(),
            "only the record of the session the shell observed is let go"
        );
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ForgetArchivedSession {
                agent_identity: member.identity.clone(),
                session_id: member.session_id.clone(),
                reason: ArchivedSessionForgetReason::SessionAbsent,
            },
        )
        .expect("the record of a lost session is let go");
        MobMachineMutator::apply(
            &mut authority,
            seat_on(&next, Generation(1), &fresh_session, false, true),
        )
        .expect("the entry is seated on a fresh session");
        assert_eq!(
            authority
                .state()
                .member_session_bindings
                .get(&member.identity),
            Some(&fresh_session)
        );
    }

    /// An unseated identity whose seat would resume a session last built
    /// under another role is owed its seat only with the migration from that
    /// role declared. With none declared it is held: recorded an entry owed
    /// its seat, with the role hold its host preparation owes, until an
    /// apply declares the migration (or restores the role). A seat that
    /// resumes no built session needs no migration.
    #[test]
    fn a_seat_resuming_a_session_built_under_another_role_needs_its_migration() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("moved-role-entry");
        let moved = |migration_from: Option<&'static str>| Declaration {
            profile: "lead",
            resume_role: Some("test"),
            migration_from,
            ..Declaration::default()
        };
        assert_eq!(
            declare(&mut authority, &identity, moved(None)),
            IdentityEntryVerdict::RoleMigrationHeld,
            "no migration is declared from the role the session was built under"
        );
        let state = authority.state();
        assert_eq!(
            state.identity_entry_origins.get(&identity),
            Some(&IdentityEntryOrigin::Declared)
        );
        assert_eq!(
            state.identity_entry_unseated.get(&identity),
            Some(&UnseatedEntryCause::SeatOwed)
        );
        assert_eq!(
            state.member_host_preparation_causes.get(&identity),
            Some(&HostPreparationCause::RoleMigrationUndeclared)
        );
        assert_eq!(
            declare(&mut authority, &identity, moved(Some("another"))),
            IdentityEntryVerdict::RoleMigrationHeld,
            "a migration declared from another role is no migration"
        );
        assert_eq!(
            declare(&mut authority, &identity, moved(Some("test"))),
            IdentityEntryVerdict::SeatOwed
        );
        assert!(
            !authority
                .state()
                .member_host_preparation_causes
                .contains_key(&identity),
            "the declared migration ends the hold"
        );

        let restored = AgentIdentity::from("restored-role-entry");
        assert_eq!(
            declare(&mut authority, &restored, moved(None)),
            IdentityEntryVerdict::RoleMigrationHeld
        );
        assert_eq!(
            declare(
                &mut authority,
                &restored,
                Declaration {
                    resume_role: Some("test"),
                    ..Declaration::default()
                }
            ),
            IdentityEntryVerdict::SeatOwed,
            "the role the session was built under, declared again"
        );
        assert!(
            !authority
                .state()
                .member_host_preparation_causes
                .contains_key(&restored),
            "restoring the role ends the hold"
        );

        let fresh = AgentIdentity::from("fresh-role-entry");
        assert_eq!(
            declare(
                &mut authority,
                &fresh,
                Declaration {
                    profile: "lead",
                    ..Declaration::default()
                }
            ),
            IdentityEntryVerdict::SeatOwed,
            "a seat that resumes no built session needs no migration"
        );
    }

    /// The dormant seat never takes an entry awaiting its held creation or
    /// hosted on its first use; the spawn that holds the entry's custody
    /// creates it and ends its unseated cause in its commit.
    #[test]
    fn a_held_or_hosted_entry_is_never_seated_dormant() {
        for (name, declaration, cause) in [
            (
                "held-dormant",
                Declaration {
                    held_creation: true,
                    ..Declaration::default()
                },
                UnseatedEntryCause::HeldCreation,
            ),
            (
                "hosted-dormant",
                Declaration {
                    placement: EntryPlacementKind::External,
                    ..Declaration::default()
                },
                UnseatedEntryCause::HostedOnFirstUse,
            ),
        ] {
            let mut authority = MobMachineAuthority::new();
            let identity = AgentIdentity::from(name);
            declare(&mut authority, &identity, declaration);
            assert_eq!(
                authority.state().identity_entry_unseated.get(&identity),
                Some(&cause)
            );
            let member = SeatedMember {
                identity: identity.clone(),
                runtime_id: AgentRuntimeId(format!("{name}:0")),
                session_id: SessionId::from(format!("{name}-session")),
                fence_token: FenceToken(9),
            };
            open_custody_seat_ladder(&mut authority, &member, Generation(0));
            assert!(
                MobMachineMutator::apply(
                    &mut authority,
                    seat_on(&member, Generation(0), &member.session_id, false, true)
                )
                .is_err(),
                "the dormant seat refuses {name}"
            );
        }

        let mut authority = MobMachineAuthority::new();
        let held = AgentIdentity::from("held-created");
        declare(
            &mut authority,
            &held,
            Declaration {
                held_creation: true,
                ..Declaration::default()
            },
        );
        seed_membership_committed_member_with(
            &mut authority,
            &held,
            &AgentRuntimeId::from("held-created:0"),
            false,
            true,
        );
        let state = authority.state();
        assert!(state.identity_to_runtime.contains_key(&held));
        assert!(
            !state.identity_entry_unseated.contains_key(&held),
            "the spawn that creates the held entry ends its cause"
        );
        assert_eq!(
            state.identity_entry_origins.get(&held),
            Some(&IdentityEntryOrigin::Declared)
        );
    }

    /// A role hold refuses every wake of the held member, survives the host's
    /// seat step (which ends a first-boot preparation only) and never blocks
    /// the member's retirement; an apply that restores the role ends it.
    #[test]
    fn a_role_hold_refuses_every_wake_and_only_an_apply_ends_it() {
        let (mut authority, member) = dormant_member_authority("held-role");
        authority
            .apply_signal(recover_entry_signal(&member.identity, &member.runtime_id))
            .expect("the replay records the entry");
        assert_eq!(
            declare(
                &mut authority,
                &member.identity,
                Declaration {
                    profile: "lead",
                    ..Declaration::default()
                }
            ),
            IdentityEntryVerdict::RoleMigrationHeld
        );
        let refused = MobMachineMutator::apply(&mut authority, wake_input(&member.identity))
            .expect("the wake answers");
        assert!(
            refused.effects().iter().any(|effect| matches!(
                effect,
                MobMachineEffect::MemberWakeClassified {
                    refusal: Some(MemberWakeRefusalKind::HostPreparationPending),
                    ..
                }
            )),
            "the held member's wake is refused"
        );
        assert!(authority.state().member_wake_attempts.is_empty());
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ResolveMemberHostPreparation {
                agent_identity: member.identity.clone(),
            },
        )
        .expect("the host's seat step answers");
        assert_eq!(
            authority
                .state()
                .member_host_preparation_causes
                .get(&member.identity),
            Some(&HostPreparationCause::RoleMigrationUndeclared),
            "the host's seat step never ends a role hold"
        );
        let mut retired = authority.fork();
        retire_and_archive(&mut retired, &member);
        assert!(
            !retired
                .state()
                .member_host_preparation_causes
                .contains_key(&member.identity),
            "the hold never blocks the retirement, and goes with the member"
        );
        assert_eq!(
            declare(&mut authority, &member.identity, Declaration::default()),
            IdentityEntryVerdict::Kept
        );
        MobMachineMutator::apply(&mut authority, wake_input(&member.identity))
            .expect("the member wakes once the role is restored");
        assert!(
            authority
                .state()
                .member_wake_attempts
                .contains_key(&member.identity)
        );
    }

    /// A role hold ends in the step that commits the declared role, never at
    /// the verdict that declares the move: an apply that declares the
    /// migration keeps the member held, and the same-session terminal of its
    /// restamp, which seats the next incarnation under the new role, ends the
    /// hold in that step. A rotation that keeps the role keeps the hold. A
    /// memory-only rotation verdict ends the hold only when the declared role
    /// is the member's own (its runtime mode alone moves).
    #[test]
    fn a_role_hold_ends_in_the_step_that_commits_the_new_role() {
        fn held(authority: &MobMachineAuthority, identity: &AgentIdentity) -> bool {
            authority
                .state()
                .member_host_preparation_causes
                .get(identity)
                == Some(&HostPreparationCause::RoleMigrationUndeclared)
        }
        fn rotate_same_session(
            authority: &mut MobMachineAuthority,
            member: &SeatedMember,
            profile: &str,
        ) {
            MobMachineMutator::apply(
                authority,
                MobMachineInput::BeginMemberRotation {
                    agent_identity: member.identity.clone(),
                    agent_runtime_id: member.runtime_id.clone(),
                    fence_token: member.fence_token,
                    generation: Generation(0),
                    session_id: member.session_id.clone(),
                    peer_endpoint: None,
                    session_archived: false,
                    target: RotationTarget::SameSession,
                    profile_name: profile.to_string(),
                },
            )
            .expect("the restamp starts its same-session rotation");
            MobMachineMutator::apply(
                authority,
                MobMachineInput::AuthorizeSpawnProfile {
                    agent_identity: member.identity.clone(),
                    profile_name: profile.to_string(),
                    model: "test-model".to_string(),
                    profile_material_digest: "role-commit-profile-digest".to_string(),
                    tool_config_digest: "test-tool-config-digest".to_string(),
                    skills_digest: "test-skills-digest".to_string(),
                    provider_params_digest: None,
                    output_schema_digest: None,
                    external_addressable: false,
                    resolved_spec_digest: None,
                },
            )
            .expect("the rotation authorizes its next incarnation's profile");
            MobMachineMutator::apply(
                authority,
                same_session_commit(
                    member,
                    &AgentRuntimeId(format!("{}:1", member.identity.0)),
                    MemberSessionDisposal::KeptForSuccessor,
                ),
            )
            .expect("the terminal seats the next incarnation on the kept session");
        }

        let mut authority = MobMachineAuthority::new();
        let member = seat_live_entry_member(&mut authority, "role-commit-entry", 37);
        let moved = |migration_from: Option<&'static str>| Declaration {
            profile: "lead",
            migration_from,
            ..Declaration::default()
        };
        assert_eq!(
            declare(&mut authority, &member.identity, moved(None)),
            IdentityEntryVerdict::RoleMigrationHeld
        );
        assert!(held(&authority, &member.identity));
        assert_eq!(
            declare(&mut authority, &member.identity, moved(Some("test"))),
            IdentityEntryVerdict::RoleMigrate
        );
        assert!(
            held(&authority, &member.identity),
            "declaring the move keeps the hold until its restamp commits"
        );

        for (declaration, still_held, label) in [
            (
                Declaration {
                    profile: "lead",
                    session_memory_only: true,
                    ..Declaration::default()
                },
                true,
                "a memory-only role move keeps the hold until its rotation commits",
            ),
            (
                Declaration {
                    runtime_mode: SpawnPolicyRuntimeMode::TurnDriven,
                    session_memory_only: true,
                    ..Declaration::default()
                },
                false,
                "a memory-only move of the runtime mode alone restores the role",
            ),
        ] {
            let mut rotated = authority.fork();
            assert_eq!(
                declare(&mut rotated, &member.identity, declaration),
                IdentityEntryVerdict::RoleRotate
            );
            assert_eq!(held(&rotated, &member.identity), still_held, "{label}");
        }

        let mut kept_role = authority.fork();
        rotate_same_session(&mut kept_role, &member, "test");
        assert!(
            held(&kept_role, &member.identity),
            "a rotation that keeps the role keeps the hold"
        );
        rotate_same_session(&mut authority, &member, "lead");
        assert!(
            !held(&authority, &member.identity),
            "the step that commits the new role ends the hold"
        );
        assert_eq!(
            authority
                .state()
                .member_profile_names
                .get(&member.identity)
                .map(String::as_str),
            Some("lead")
        );
    }

    /// The explicit resume never rebuilds a member whose host preparation is
    /// owed: its member authorization answers it held, typed, with the cause,
    /// and reserves nothing (no wake attempt, no resume work).
    #[test]
    fn the_explicit_resume_answers_a_member_whose_host_preparation_is_owed_held() {
        let (authority, attempt, identity, binding) = explicit_resume_fixture();
        let mut state = authority.state().clone();
        state
            .member_host_preparation_causes
            .insert(identity.clone(), HostPreparationCause::FirstBootRow);
        let mut authority = MobMachineAuthority::recover_from_state(state)
            .expect("a member owing its host preparation recovers");
        commit_explicit_resume(&mut authority, &attempt);
        let before = authority.state().clone();
        let held = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::AuthorizeExplicitResumeMember {
                attempt,
                agent_identity: identity.clone(),
                binding,
            },
        )
        .expect("the authorization answers a held member");
        assert!(held.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::ExplicitResumeMemberHeld {
                agent_identity,
                cause: HostPreparationCause::FirstBootRow,
            } if agent_identity == &identity
        )));
        assert_eq!(
            authority.state(),
            &before,
            "nothing is reserved for a held member"
        );
    }

    /// While the mob is still Stopped (the explicit resume selects and
    /// prepares its members before the durable Resume), the member
    /// authorization answers a member whose host preparation is owed held,
    /// with its cause, and changes nothing; it answers no member that owes
    /// nothing and is not marked there, so the rebuild's arms answer those
    /// once the mob runs.
    #[test]
    fn the_explicit_resume_answers_a_held_member_held_while_the_mob_is_stopped() {
        let (authority, attempt, identity, binding) = explicit_resume_fixture();
        let authorize = || MobMachineInput::AuthorizeExplicitResumeMember {
            attempt: attempt.clone(),
            agent_identity: identity.clone(),
            binding: binding.clone(),
        };
        let mut probe = authority.fork();
        assert!(
            MobMachineMutator::apply(&mut probe, authorize()).is_err(),
            "no arm authorizes a member that owes nothing while the mob is Stopped"
        );

        let mut state = authority.state().clone();
        state
            .member_host_preparation_causes
            .insert(identity.clone(), HostPreparationCause::FirstBootRow);
        let mut authority = MobMachineAuthority::recover_from_state(state)
            .expect("a member owing its host preparation recovers");
        assert_eq!(authority.state().lifecycle_phase, MobPhase::Stopped);
        let before = authority.state().clone();
        let held = MobMachineMutator::apply(&mut authority, authorize())
            .expect("the authorization answers a held member while Stopped");
        assert!(held.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::ExplicitResumeMemberHeld {
                agent_identity,
                cause: HostPreparationCause::FirstBootRow,
            } if agent_identity == &identity
        )));
        assert_eq!(
            authority.state(),
            &before,
            "nothing changes, and the mob stays Stopped"
        );
    }

    /// One declared apply of a mob is open at a time: a second opening while
    /// one is open is answered Busy and changes nothing, a close (in any
    /// lifecycle phase, total) lets the next apply open, and a mob that is
    /// not running opens none.
    #[test]
    fn one_declared_apply_of_a_mob_is_open_at_a_time() {
        fn open(authority: &mut MobMachineAuthority) -> DeclaredApplyOpenVerdict {
            MobMachineMutator::apply(authority, MobMachineInput::OpenDeclaredApply)
                .expect("the opening answers")
                .effects()
                .iter()
                .find_map(|effect| match effect {
                    MobMachineEffect::DeclaredApplyOpenResolved { verdict } => Some(*verdict),
                    _ => None,
                })
                .expect("the opening emits its verdict")
        }
        let mut authority = MobMachineAuthority::new();
        assert_eq!(open(&mut authority), DeclaredApplyOpenVerdict::Opened);
        assert!(authority.state().declared_apply_open);
        let open_state = authority.state().clone();
        assert_eq!(open(&mut authority), DeclaredApplyOpenVerdict::Busy);
        assert_eq!(
            authority.state(),
            &open_state,
            "a busy opening changes nothing"
        );
        MobMachineMutator::apply(&mut authority, MobMachineInput::CloseDeclaredApply)
            .expect("the open apply closes");
        assert!(!authority.state().declared_apply_open);
        MobMachineMutator::apply(&mut authority, MobMachineInput::CloseDeclaredApply)
            .expect("a close with no apply open is a no-op");
        assert_eq!(open(&mut authority), DeclaredApplyOpenVerdict::Opened);

        begin_completion_lifecycle_quiesce(
            &mut authority,
            PlacedCompletionLifecycleIntentKind::Stop,
        );
        MobMachineMutator::apply(&mut authority, MobMachineInput::Stop).expect("stop");
        MobMachineMutator::apply(&mut authority, MobMachineInput::CloseDeclaredApply)
            .expect("a stopped mob's open apply closes");
        assert_eq!(
            open(&mut authority),
            DeclaredApplyOpenVerdict::MobNotRunning
        );
        assert!(!authority.state().declared_apply_open);
    }

    /// A seated member's first-boot Resume request is carried out in the
    /// declaration's own step: its first-boot preparation ends there, so the
    /// role hold that preparation masked is written in the same step and no
    /// wake meets a window without a cause. Without the request the
    /// first-boot preparation stays, and masks the role hold.
    #[test]
    fn a_seated_members_first_boot_resume_is_carried_out_in_its_declaration_step() {
        let (mut authority, member) = dormant_member_authority("first-boot-held");
        authority
            .apply_signal(recover_entry_signal(&member.identity, &member.runtime_id))
            .expect("the replay records the entry");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::SeedMemberResidency {
                policy: MemberRestorePolicyKind::OnDemand,
                composition_authority: CompositionAuthorityKind::Authoritative,
                host_pending: std::collections::BTreeSet::from([member.identity.clone()]),
            },
        )
        .expect("the host marks the identity's first-boot preparation pending");
        let moved = |first_boot| Declaration {
            profile: "lead",
            first_boot,
            ..Declaration::default()
        };

        let mut masked = authority.fork();
        assert_eq!(
            declare(
                &mut masked,
                &member.identity,
                moved(FirstBootRequestKind::None)
            ),
            IdentityEntryVerdict::RoleMigrationHeld
        );
        assert_eq!(
            masked
                .state()
                .member_host_preparation_causes
                .get(&member.identity),
            Some(&HostPreparationCause::FirstBootRow),
            "without the request the first-boot preparation stays"
        );

        assert_eq!(
            declare(
                &mut authority,
                &member.identity,
                moved(FirstBootRequestKind::Resume)
            ),
            IdentityEntryVerdict::RoleMigrationHeld
        );
        assert_eq!(
            authority
                .state()
                .member_host_preparation_causes
                .get(&member.identity),
            Some(&HostPreparationCause::RoleMigrationUndeclared),
            "the request is carried out and the role hold written in one step"
        );
    }

    /// A declaration that lists an identity the seal unlisted, before the
    /// member's retirement started, drops the mark: a later retirement keeps
    /// the entry the host has just declared again.
    #[test]
    fn a_listing_drops_the_unlisted_mark_before_the_retirement_starts() {
        let (mut authority, member) = dormant_member_authority("listed-again");
        authority
            .apply_signal(recover_entry_signal(&member.identity, &member.runtime_id))
            .expect("the replay records the entry");
        assert_eq!(
            seal(&mut authority, std::collections::BTreeSet::new()),
            DeclaredRosterSealVerdict::Sealed
        );
        assert!(
            authority
                .state()
                .identity_entry_retiring
                .contains(&member.identity)
        );
        assert_eq!(
            declare(&mut authority, &member.identity, Declaration::default()),
            IdentityEntryVerdict::Kept
        );
        assert!(
            !authority
                .state()
                .identity_entry_retiring
                .contains(&member.identity),
            "the listing drops the mark"
        );
        retire_and_archive(&mut authority, &member);
        assert_eq!(
            authority
                .state()
                .identity_entry_origins
                .get(&member.identity),
            Some(&IdentityEntryOrigin::Declared),
            "a later retirement keeps the entry"
        );
    }

    /// The dormant seat ends an identity's first-boot preparation and no
    /// other cause: an unseated identity held for its role move stays held
    /// once seated, its wakes refused until an apply ends the hold.
    #[test]
    fn a_dormant_seat_ends_a_first_boot_preparation_only() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("seated-held");
        assert_eq!(
            declare(
                &mut authority,
                &identity,
                Declaration {
                    profile: "lead",
                    resume_role: Some("test"),
                    ..Declaration::default()
                }
            ),
            IdentityEntryVerdict::RoleMigrationHeld
        );
        let member = SeatedMember {
            identity: identity.clone(),
            runtime_id: AgentRuntimeId::from("seated-held:0"),
            session_id: SessionId::from("seated-held-session"),
            fence_token: FenceToken(8),
        };
        open_custody_seat_ladder(&mut authority, &member, Generation(0));
        MobMachineMutator::apply(
            &mut authority,
            seat_on(&member, Generation(0), &member.session_id, false, true),
        )
        .expect("the host's own seat takes the held entry");
        assert_eq!(
            authority
                .state()
                .member_host_preparation_causes
                .get(&identity),
            Some(&HostPreparationCause::RoleMigrationUndeclared),
            "the seat keeps the role hold"
        );
    }

    /// The replay of an unlisted retirement's start row marks the Declared
    /// entry on its seated incarnation only, before the boot plan is sealed.
    #[test]
    fn the_replay_of_an_unlisted_retirement_marks_its_entry() {
        let (mut authority, member) = dormant_member_authority("replayed-unlisted");
        let mark = |identity: &AgentIdentity, runtime_id: &AgentRuntimeId| {
            MobMachineSignal::RecoverIdentityEntryRetiring {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id.clone(),
            }
        };
        let before = authority.state().clone();
        authority
            .apply_signal(mark(&member.identity, &member.runtime_id))
            .expect("a worker's row is replayed");
        assert_eq!(authority.state(), &before, "a worker's row marks nothing");
        authority
            .apply_signal(recover_entry_signal(&member.identity, &member.runtime_id))
            .expect("the replay records the entry");
        let before = authority.state().clone();
        authority
            .apply_signal(mark(
                &member.identity,
                &AgentRuntimeId::from("replayed-unlisted:9"),
            ))
            .expect("another incarnation's row is replayed");
        assert_eq!(
            authority.state(),
            &before,
            "another incarnation's row marks nothing"
        );
        authority
            .apply_signal(mark(&member.identity, &member.runtime_id))
            .expect("the row marks its entry");
        assert!(
            authority
                .state()
                .identity_entry_retiring
                .contains(&member.identity)
        );
        retire_and_archive(&mut authority, &member);
        assert!(
            !authority
                .state()
                .identity_entry_origins
                .contains_key(&member.identity),
            "the end of the marked retirement ends the entry"
        );
    }

    // ---------------------------------------------------------------------
    // Created identity entries
    // ---------------------------------------------------------------------

    /// The boot's recovery of one created entry row.
    fn recover_created(
        authority: &mut MobMachineAuthority,
        identity: &AgentIdentity,
        presence: RecoveredPresence,
        last_session: Option<&SessionId>,
    ) {
        authority
            .apply_signal(MobMachineSignal::RecoverCreatedIdentityEntry {
                agent_identity: identity.clone(),
                presence,
                last_session: last_session.cloned(),
            })
            .expect("the recovery answers every created entry row");
    }

    /// The admission probe's verdict for a spawn of `identity` with the given
    /// custodies.
    fn probe(
        authority: &mut MobMachineAuthority,
        identity: &AgentIdentity,
        entry_custody: bool,
        created_custody: bool,
    ) -> MemberAdmissionVerdictKind {
        MobMachineMutator::apply(
            authority,
            MobMachineInput::ProbeMemberAdmission {
                agent_identity: identity.clone(),
                entry_custody,
                created_custody,
            },
        )
        .expect("the probe answers")
        .effects()
        .iter()
        .find_map(|effect| match effect {
            MobMachineEffect::MemberAdmissionProbed { verdict, .. } => Some(*verdict),
            _ => None,
        })
        .expect("the probe emits its verdict")
    }

    /// Open `member`'s seat ladder at `generation` with the given custodies:
    /// the profile authorization, then `BeginSpawnExec`, whose answer this
    /// returns.
    fn begin_seat_ladder(
        authority: &mut MobMachineAuthority,
        member: &SeatedMember,
        generation: Generation,
        entry_custody: bool,
        created_custody: bool,
    ) -> Result<(), String> {
        let profile_material_digest = "created-seat-profile-digest".to_string();
        MobMachineMutator::apply(
            authority,
            MobMachineInput::AuthorizeSpawnProfile {
                agent_identity: member.identity.clone(),
                profile_name: "test".to_string(),
                model: "test-model".to_string(),
                profile_material_digest: profile_material_digest.clone(),
                tool_config_digest: "test-tool-config-digest".to_string(),
                skills_digest: "test-skills-digest".to_string(),
                provider_params_digest: None,
                output_schema_digest: None,
                external_addressable: false,
                resolved_spec_digest: None,
            },
        )
        .expect("the seat's profile is authorized");
        MobMachineMutator::apply(
            authority,
            MobMachineInput::BeginSpawnExec {
                agent_identity: member.identity.clone(),
                agent_runtime_id: member.runtime_id.clone(),
                fence_token: member.fence_token,
                generation,
                profile_material_digest,
                external_addressable: false,
                runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                bridge_session_id: Some(member.session_id.clone()),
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
                entry_custody,
                created_custody,
                member_work_orders_required: false,
            },
        )
        .map(|_| ())
        .map_err(|error| error.to_string())
    }

    /// The boot's recovery of a created entry row decides from the row's
    /// presence and the replayed facts: a Present row of a seated member
    /// records it a Created entry; a Present row whose identity the replay
    /// left without a member (an older build retired it) records it owed its
    /// seat, with its member's last session as its revival record; a pending
    /// row records it awaiting its host's preparation; a removed row records
    /// its tombstone; and an unreadable row, or one the replay contradicts (a
    /// Declared entry of the name, a member where the row says none),
    /// reserves the name as unreadable and changes nothing else.
    #[test]
    fn a_created_entry_row_is_recovered_by_its_presence_and_the_replay() {
        let (mut authority, member) = dormant_member_authority("created-seated");
        recover_created(
            &mut authority,
            &member.identity,
            RecoveredPresence::Present,
            None,
        );
        assert_eq!(
            authority
                .state()
                .identity_entry_origins
                .get(&member.identity),
            Some(&IdentityEntryOrigin::Created)
        );
        assert!(
            !authority
                .state()
                .identity_entry_unseated
                .contains_key(&member.identity)
        );

        let mut authority = MobMachineAuthority::new();
        let retired = AgentIdentity::from("created-retired");
        let last_session = SessionId::from("created-retired-session");
        recover_created(
            &mut authority,
            &retired,
            RecoveredPresence::Present,
            Some(&last_session),
        );
        let pending = AgentIdentity::from("created-pending");
        recover_created(
            &mut authority,
            &pending,
            RecoveredPresence::PresentUnseated,
            None,
        );
        let removed = AgentIdentity::from("created-removed");
        recover_created(&mut authority, &removed, RecoveredPresence::Tombstone, None);
        let unreadable = AgentIdentity::from("created-unreadable");
        recover_created(
            &mut authority,
            &unreadable,
            RecoveredPresence::Unreadable,
            None,
        );
        let state = authority.state();
        assert_eq!(
            state.identity_entry_origins.get(&retired),
            Some(&IdentityEntryOrigin::Created)
        );
        assert_eq!(
            state.identity_entry_unseated.get(&retired),
            Some(&UnseatedEntryCause::SeatOwed),
            "a member an older build retired is owed its seat"
        );
        assert_eq!(
            state.identity_entry_archived_sessions.get(&retired),
            Some(&last_session),
            "on the session its member was last bound to"
        );
        assert_eq!(
            state.identity_entry_unseated.get(&pending),
            Some(&UnseatedEntryCause::PreparationPending)
        );
        assert!(state.identity_entry_tombstones.contains(&removed));
        assert!(!state.identity_entry_origins.contains_key(&removed));
        assert!(state.identity_entry_unreadable.contains(&unreadable));
        assert!(!state.identity_entry_origins.contains_key(&unreadable));

        let (mut authority, member) = dormant_member_authority("declared-name");
        authority
            .apply_signal(recover_entry_signal(&member.identity, &member.runtime_id))
            .expect("the replay records the Declared entry");
        recover_created(
            &mut authority,
            &member.identity,
            RecoveredPresence::Present,
            None,
        );
        assert_eq!(
            authority
                .state()
                .identity_entry_origins
                .get(&member.identity),
            Some(&IdentityEntryOrigin::Declared),
            "a created row never takes a Declared entry"
        );
        assert!(
            authority
                .state()
                .identity_entry_unreadable
                .contains(&member.identity),
            "the contradicted name is reserved"
        );

        let (mut authority, member) = dormant_member_authority("pending-but-seated");
        recover_created(
            &mut authority,
            &member.identity,
            RecoveredPresence::PresentUnseated,
            None,
        );
        assert!(
            authority
                .state()
                .identity_entry_unreadable
                .contains(&member.identity)
        );
        assert!(
            !authority
                .state()
                .identity_entry_origins
                .contains_key(&member.identity)
        );
    }

    /// A removed created entry's name is never an entry or a member again,
    /// whatever order MobMachine meets its facts in: a second row of the
    /// name is answered unreadable and records no entry, and no replay seats
    /// a member under it (`tombstone_is_never_an_entry`).
    #[test]
    fn a_tombstoned_name_never_becomes_an_entry_or_a_member() {
        let mut authority = MobMachineAuthority::new();
        let removed = AgentIdentity::from("created-removed-twice");
        recover_created(&mut authority, &removed, RecoveredPresence::Tombstone, None);
        for presence in [
            RecoveredPresence::Present,
            RecoveredPresence::PresentUnseated,
            RecoveredPresence::Tombstone,
        ] {
            recover_created(&mut authority, &removed, presence, None);
            let state = authority.state();
            assert!(state.identity_entry_tombstones.contains(&removed));
            assert!(
                !state.identity_entry_origins.contains_key(&removed),
                "a second {presence:?} row records no entry"
            );
            assert!(
                state.identity_entry_unreadable.contains(&removed),
                "a second {presence:?} row reserves the name unreadable"
            );
        }
        assert!(
            authority
                .apply_signal(MobMachineSignal::RecoverRosterMember {
                    agent_identity: removed.clone(),
                    agent_runtime_id: AgentRuntimeId::from("created-removed-twice:0"),
                    fence_token: FenceToken(1),
                    generation: Generation(0),
                    profile_name: "worker".to_string(),
                    runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                    external_addressable: false,
                })
                .is_err(),
            "no replay seats a member under a removed entry's name"
        );
        assert!(!authority.state().identity_to_runtime.contains_key(&removed));
    }

    /// An archived entry's name takes no member from the journal replay,
    /// whatever order MobMachine meets its facts in. The store holds an
    /// archive's row beside its member's roster row while the archive's
    /// retirement runs (a crash between the two leaves both); the boot
    /// replays the roster before it scans the rows, and the scan then marks
    /// the entry archiving again so the retirement finishes. A replay after
    /// the scan recorded the entry archived, local or placed, is refused:
    /// no member is seated under the archived entry, which stays archived.
    #[test]
    fn no_replay_seats_a_member_under_an_archived_entry() {
        let owner_session_id = SessionId("archived-replay-owner".to_string());
        let host_id = HostId("archived-replay-host".to_string());
        let mut authority = MobMachineAuthority::new();
        authority
            .apply_signal(MobMachineSignal::RecoverOwnerBridgeSession {
                bridge_session_id: owner_session_id.clone(),
                destroy_on_owner_archive: false,
                implicit_delegation_mob: false,
            })
            .expect("recover the placed members' owner");
        authority
            .apply_signal(MobMachineSignal::RecoverHostBinding {
                host_id: host_id.clone(),
                pubkey: PeerSigningKey([9; 32]),
                endpoint: PeerAddress("tcp://archived-replay-host.test:4100".to_string()),
                epoch: 1,
                binding_generation: 1,
                protocol_min: 4,
                protocol_max: 4,
                engine_version: "archived-replay-engine".to_string(),
                durable_sessions: true,
                autonomous_members: true,
                hard_cancel_member: true,
                tracked_input_cancel: true,
                memory_store: true,
                mcp: true,
                resolvable_providers: std::collections::BTreeSet::from(["anthropic".to_string()]),
                approval_forwarding: false,
                member_work_orders: false,
                live_endpoint: None,
            })
            .expect("recover the placed members' host");
        let local = |name: &str| MobMachineSignal::RecoverRosterMember {
            agent_identity: AgentIdentity::from(name),
            agent_runtime_id: AgentRuntimeId(format!("{name}:0")),
            fence_token: FenceToken(1),
            generation: Generation(0),
            profile_name: "worker".to_string(),
            runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
            external_addressable: false,
        };
        let placed = |name: &str, peer: u8| MobMachineSignal::RecoverCommittedPlacedSpawn {
            spawn_id: PlacedSpawnId(format!("{name}-spawn")),
            agent_identity: AgentIdentity::from(name),
            agent_runtime_id: AgentRuntimeId(format!("{name}:0")),
            generation: Generation(0),
            fence_token: FenceToken(1),
            host_id: host_id.clone(),
            host_binding_generation: 1,
            member_session_id: SessionId(format!("{name}-session")),
            member_peer_endpoint: MemberPeerEndpoint::new(
                PeerName(format!("mob/worker/{name}")),
                PeerId(format!("{name}-peer")),
                PeerAddress(format!("tcp://{name}.test:4200")),
                PeerSigningKey([peer; 32]),
            ),
            profile_name: "worker".to_string(),
            runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
            external_addressable: true,
            provision_operation_id: format!("{name}-operation"),
            operation_owner_session_id: owner_session_id.clone(),
            member_work_orders: false,
        };
        // The roster rows of names with no entry replay into seats.
        authority
            .apply_signal(local("archived-replay-local-kept"))
            .expect("a local roster row replays");
        authority
            .apply_signal(placed("archived-replay-placed-kept", 3))
            .expect("a placed roster row replays");
        for (name, replay) in [
            ("archived-replay-local", local("archived-replay-local")),
            (
                "archived-replay-placed",
                placed("archived-replay-placed", 4),
            ),
        ] {
            let archived = AgentIdentity::from(name);
            recover_created(&mut authority, &archived, RecoveredPresence::Archived, None);
            assert!(
                authority.apply_signal(replay).is_err(),
                "no replay seats a member under the archived entry {name}"
            );
            let state = authority.state();
            assert!(
                !state.identity_to_runtime.contains_key(&archived),
                "{name} has no member"
            );
            assert_eq!(
                state.identity_entry_unseated.get(&archived),
                Some(&UnseatedEntryCause::Archived),
                "{name} stays archived"
            );
        }
    }

    /// No journal replay turns a Created entry Declared, whatever order
    /// MobMachine meets the replay of a member's entry row and the scan of its
    /// created entry row in. The boot replays first: the Declared entry
    /// stands, and the scan's Present row contradicts it, reserving the name
    /// as unreadable. Scanned first, the Created entry stands, and the replay
    /// of a Declared row is refused. A replay of the entry's own origin
    /// records it again (the control).
    #[test]
    fn no_replay_turns_a_created_entry_declared() {
        let mut authority = MobMachineAuthority::new();
        let seat = |authority: &mut MobMachineAuthority, identity: &AgentIdentity| {
            authority
                .apply_signal(MobMachineSignal::RecoverRosterMember {
                    agent_identity: identity.clone(),
                    agent_runtime_id: AgentRuntimeId(format!("{}:0", identity.0)),
                    fence_token: FenceToken(1),
                    generation: Generation(0),
                    profile_name: "worker".to_string(),
                    runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                    external_addressable: false,
                })
                .expect("the roster row replays");
        };
        let replay = |identity: &AgentIdentity, origin: IdentityEntryOrigin| {
            MobMachineSignal::RecoverIdentityEntry {
                agent_identity: identity.clone(),
                agent_runtime_id: AgentRuntimeId(format!("{}:0", identity.0)),
                origin,
            }
        };

        // The boot's order: the replay, then the scan.
        let replayed_first = AgentIdentity::from("origin-replayed-first");
        seat(&mut authority, &replayed_first);
        authority
            .apply_signal(replay(&replayed_first, IdentityEntryOrigin::Declared))
            .expect("the replay records the Declared entry");
        recover_created(
            &mut authority,
            &replayed_first,
            RecoveredPresence::Present,
            None,
        );
        assert_eq!(
            authority
                .state()
                .identity_entry_origins
                .get(&replayed_first),
            Some(&IdentityEntryOrigin::Declared),
            "the Declared entry stands"
        );
        assert!(
            authority
                .state()
                .identity_entry_unreadable
                .contains(&replayed_first),
            "the contradicting row reserves the name"
        );

        // The other order: the scan, then the replay.
        let scanned_first = AgentIdentity::from("origin-scanned-first");
        seat(&mut authority, &scanned_first);
        recover_created(
            &mut authority,
            &scanned_first,
            RecoveredPresence::Present,
            None,
        );
        assert!(
            authority
                .apply_signal(replay(&scanned_first, IdentityEntryOrigin::Declared))
                .is_err(),
            "no replay turns the Created entry Declared"
        );
        assert_eq!(
            authority.state().identity_entry_origins.get(&scanned_first),
            Some(&IdentityEntryOrigin::Created),
            "the Created entry stands"
        );

        // The control: a replay of the entry's own origin records it again.
        authority
            .apply_signal(replay(&scanned_first, IdentityEntryOrigin::Created))
            .expect("a replay of the entry's own origin is recorded");
        assert_eq!(
            authority.state().identity_entry_origins.get(&scanned_first),
            Some(&IdentityEntryOrigin::Created)
        );
    }

    /// A later incarnation's Created row replays over a stale Declared
    /// origin. The journal records no end of an entry that ends unseated (the
    /// seal's or a one-entry unlist's end of an entry no member holds), so a
    /// roster-owned identity whose member retired with no archived session,
    /// and whose entry the seal then ended, replays as its Declared row left
    /// it, owed its seat; a store-owned identity created under the freed name
    /// is seated, and its Created row takes the origin over. The scan's
    /// Present row of that incarnation then answers Seated.
    #[test]
    fn a_created_row_replays_over_a_stale_declared_origin() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("origin-stale-declared");
        let runtime =
            |generation: u64| AgentRuntimeId(format!("origin-stale-declared:{generation}"));
        let seat = |authority: &mut MobMachineAuthority, generation: u64| {
            authority
                .apply_signal(MobMachineSignal::RecoverRosterMember {
                    agent_identity: identity.clone(),
                    agent_runtime_id: runtime(generation),
                    fence_token: FenceToken(generation + 1),
                    generation: Generation(generation),
                    profile_name: "worker".to_string(),
                    runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                    external_addressable: false,
                })
                .expect("the roster row replays");
        };
        let entry =
            |generation: u64, origin: IdentityEntryOrigin| MobMachineSignal::RecoverIdentityEntry {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime(generation),
                origin,
            };

        // X:0, Declared, and its retirement with no archived session.
        seat(&mut authority, 0);
        authority
            .apply_signal(entry(0, IdentityEntryOrigin::Declared))
            .expect("the Declared row replays");
        authority
            .apply_signal(MobMachineSignal::RecoverRosterMemberRetired {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime(0),
                generation: Generation(0),
                preserve_machine_topology: false,
                preservation_started: false,
                session_archived: false,
                hosted_incarnation: false,
            })
            .expect("the retirement replays");
        assert_eq!(
            authority.state().identity_entry_origins.get(&identity),
            Some(&IdentityEntryOrigin::Declared),
            "the stale Declared origin is kept, owed its seat"
        );

        // X:1, seated, and its Created row.
        seat(&mut authority, 1);
        authority
            .apply_signal(entry(1, IdentityEntryOrigin::Created))
            .expect("the Created row takes the stale Declared origin over");
        assert_eq!(
            authority.state().identity_entry_origins.get(&identity),
            Some(&IdentityEntryOrigin::Created)
        );

        // The scan's Present row of the incarnation answers Seated.
        recover_created(&mut authority, &identity, RecoveredPresence::Present, None);
        let state = authority.state();
        assert_eq!(
            state.identity_entry_origins.get(&identity),
            Some(&IdentityEntryOrigin::Created)
        );
        assert!(
            !state.identity_entry_unreadable.contains(&identity),
            "the Present row is no contradiction"
        );
    }

    /// A created entry row of a name a spawn ladder acts for is answered
    /// unreadable: it ends neither the entry nor the ladder's custody, so no
    /// custody outlives the entry it was opened for
    /// (`entry_custodies_are_disjoint`) and no ladder seats a removed
    /// entry's name (`tombstone_is_never_an_entry`).
    #[test]
    fn a_created_row_of_a_name_under_an_open_ladder_is_answered_unreadable() {
        let mut authority = MobMachineAuthority::new();
        let member = SeatedMember {
            identity: AgentIdentity::from("created-ladder-open"),
            runtime_id: AgentRuntimeId::from("created-ladder-open:0"),
            session_id: SessionId::from("created-ladder-open-session"),
            fence_token: FenceToken(11),
        };
        recover_created(
            &mut authority,
            &member.identity,
            RecoveredPresence::Present,
            Some(&member.session_id),
        );
        begin_seat_ladder(&mut authority, &member, Generation(0), false, true)
            .expect("created custody opens the ladder of the entry owed its seat");
        recover_created(
            &mut authority,
            &member.identity,
            RecoveredPresence::Tombstone,
            None,
        );
        let state = authority.state();
        assert!(
            !state.identity_entry_tombstones.contains(&member.identity),
            "the row records no tombstone"
        );
        assert_eq!(
            state.identity_entry_origins.get(&member.identity),
            Some(&IdentityEntryOrigin::Created),
            "the entry stays"
        );
        assert!(
            state.spawn_exec_created_custody.contains(&member.identity),
            "its ladder keeps its custody"
        );
        assert!(
            state.identity_entry_unreadable.contains(&member.identity),
            "the row reserves the name as unreadable"
        );
    }

    /// A spawn ladder opened before its name is reserved seats no member
    /// under it: the boot scan answers the name's row unreadable while the
    /// ladder is open, the ladder's dormant seat is refused, the admission
    /// probe answers the name reserved (the shell's typed refusal), and the
    /// abort ends the ladder with the name still reserved and no member.
    #[test]
    fn a_ladder_opened_before_its_name_is_reserved_seats_no_member() {
        let mut authority = MobMachineAuthority::new();
        let member = SeatedMember {
            identity: AgentIdentity::from("ladder-then-reserved"),
            runtime_id: AgentRuntimeId::from("ladder-then-reserved:0"),
            session_id: SessionId::from("ladder-then-reserved-session"),
            fence_token: FenceToken(12),
        };
        begin_seat_ladder(&mut authority, &member, Generation(0), false, false)
            .expect("a worker's ladder opens");
        recover_created(
            &mut authority,
            &member.identity,
            RecoveredPresence::Present,
            None,
        );
        assert!(
            authority
                .state()
                .identity_entry_unreadable
                .contains(&member.identity)
        );
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                seat_on(&member, Generation(0), &member.session_id, false, true),
            )
            .is_err(),
            "the ladder's seat is refused under the reserved name"
        );
        assert_eq!(
            probe(&mut authority, &member.identity, false, false),
            MemberAdmissionVerdictKind::IdentityNameReserved
        );
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::AbortSpawnExec {
                agent_identity: member.identity.clone(),
            },
        )
        .expect("the refused ladder is aborted");
        let state = authority.state();
        assert!(!state.spawn_exec_phase.contains_key(&member.identity));
        assert!(!state.identity_to_runtime.contains_key(&member.identity));
        assert!(state.identity_entry_unreadable.contains(&member.identity));
    }

    /// A Created entry owed its seat without a revival record (its row named
    /// no session the replay bound its member to) is seated under created
    /// custody on the session the seat names, stays a Created entry, and
    /// the seat consumes the custody.
    #[test]
    fn a_created_entry_owed_its_seat_without_a_record_is_seated_under_created_custody() {
        let mut authority = MobMachineAuthority::new();
        let member = SeatedMember {
            identity: AgentIdentity::from("created-without-record"),
            runtime_id: AgentRuntimeId::from("created-without-record:0"),
            session_id: SessionId::from("created-without-record-session"),
            fence_token: FenceToken(13),
        };
        recover_created(
            &mut authority,
            &member.identity,
            RecoveredPresence::Present,
            None,
        );
        assert_eq!(
            authority
                .state()
                .identity_entry_unseated
                .get(&member.identity),
            Some(&UnseatedEntryCause::SeatOwed)
        );
        assert!(
            !authority
                .state()
                .identity_entry_archived_sessions
                .contains_key(&member.identity),
            "the row named no revival record"
        );
        begin_seat_ladder(&mut authority, &member, Generation(0), false, true)
            .expect("created custody opens the ladder of the entry owed its seat");
        MobMachineMutator::apply(
            &mut authority,
            seat_on(&member, Generation(0), &member.session_id, false, true),
        )
        .expect("the seat takes the session it names");
        let state = authority.state();
        assert_eq!(
            state.identity_entry_origins.get(&member.identity),
            Some(&IdentityEntryOrigin::Created)
        );
        assert!(!state.identity_entry_unseated.contains_key(&member.identity));
        assert!(state.spawn_exec_created_custody.is_empty());
        assert_eq!(
            state.identity_to_runtime.get(&member.identity),
            Some(&member.runtime_id)
        );
    }

    /// Custody of one origin never takes an entry of another, and no spawn
    /// takes a reserved name: the admission probe refuses entry custody for
    /// a Created entry and created custody for anything but a Created entry
    /// owed its seat (IdentityMemberOfAnotherOrigin), a spawn without
    /// custody an entry's name (IdentityMemberRejected), and every spawn a
    /// removed or unreadable name (IdentityNameReserved).
    #[test]
    fn custody_takes_only_the_entry_of_its_origin_and_no_spawn_a_reserved_name() {
        let mut authority = MobMachineAuthority::new();
        let created = AgentIdentity::from("created-owed");
        recover_created(&mut authority, &created, RecoveredPresence::Present, None);
        let removed = AgentIdentity::from("removed-name");
        recover_created(&mut authority, &removed, RecoveredPresence::Tombstone, None);
        let unreadable = AgentIdentity::from("unreadable-name");
        recover_created(
            &mut authority,
            &unreadable,
            RecoveredPresence::Unreadable,
            None,
        );
        let declared = AgentIdentity::from("declared-owed");
        assert_eq!(
            declare(&mut authority, &declared, Declaration::default()),
            IdentityEntryVerdict::SeatOwed
        );
        let fresh = AgentIdentity::from("fresh-name");

        for (identity, entry_custody, created_custody, verdict) in [
            (
                &created,
                false,
                false,
                MemberAdmissionVerdictKind::IdentityMemberRejected,
            ),
            (
                &created,
                true,
                false,
                MemberAdmissionVerdictKind::IdentityMemberOfAnotherOrigin,
            ),
            (&created, false, true, MemberAdmissionVerdictKind::Admitted),
            (
                &declared,
                false,
                true,
                MemberAdmissionVerdictKind::IdentityMemberOfAnotherOrigin,
            ),
            (&declared, true, false, MemberAdmissionVerdictKind::Admitted),
            (&fresh, false, false, MemberAdmissionVerdictKind::Admitted),
            (
                &fresh,
                false,
                true,
                MemberAdmissionVerdictKind::IdentityMemberOfAnotherOrigin,
            ),
            (
                &fresh,
                true,
                true,
                MemberAdmissionVerdictKind::IdentityMemberOfAnotherOrigin,
            ),
            (
                &removed,
                false,
                false,
                MemberAdmissionVerdictKind::IdentityNameReserved,
            ),
            (
                &removed,
                true,
                false,
                MemberAdmissionVerdictKind::IdentityNameReserved,
            ),
            (
                &unreadable,
                false,
                true,
                MemberAdmissionVerdictKind::IdentityNameReserved,
            ),
        ] {
            assert_eq!(
                probe(&mut authority, identity, entry_custody, created_custody),
                verdict,
                "{identity:?} with entry custody {entry_custody} and created custody {created_custody}"
            );
        }
    }

    /// A Created entry owed its seat is seated again under created custody:
    /// the ladder takes its name only with that custody, the seat takes its
    /// revival record, keeps the member a Created entry and consumes the
    /// custody. A reserved name opens no ladder at all.
    #[test]
    fn a_created_entry_owed_its_seat_is_seated_again_under_created_custody() {
        let mut authority = MobMachineAuthority::new();
        let member = SeatedMember {
            identity: AgentIdentity::from("created-reseat"),
            runtime_id: AgentRuntimeId::from("created-reseat:0"),
            session_id: SessionId::from("created-reseat-session"),
            fence_token: FenceToken(9),
        };
        recover_created(
            &mut authority,
            &member.identity,
            RecoveredPresence::Present,
            Some(&member.session_id),
        );
        assert!(
            begin_seat_ladder(&mut authority, &member, Generation(0), false, false).is_err(),
            "no spawn without custody takes the entry's name"
        );
        assert!(
            begin_seat_ladder(&mut authority, &member, Generation(0), true, false).is_err(),
            "entry custody never takes a Created entry"
        );
        begin_seat_ladder(&mut authority, &member, Generation(0), false, true)
            .expect("created custody opens the ladder of the entry owed its seat");
        assert!(
            authority
                .state()
                .spawn_exec_created_custody
                .contains(&member.identity)
        );
        MobMachineMutator::apply(
            &mut authority,
            seat_on(&member, Generation(0), &member.session_id, true, false),
        )
        .expect("the seat revives the entry on its record");
        let state = authority.state();
        assert_eq!(
            state.identity_entry_origins.get(&member.identity),
            Some(&IdentityEntryOrigin::Created),
            "the member stays a Created entry"
        );
        assert!(state.spawn_exec_created_custody.is_empty());
        assert!(!state.identity_entry_unseated.contains_key(&member.identity));
        assert!(
            !state
                .identity_entry_archived_sessions
                .contains_key(&member.identity)
        );
        assert_eq!(
            state.identity_to_runtime.get(&member.identity),
            Some(&member.runtime_id)
        );

        let mut authority = MobMachineAuthority::new();
        let reserved = SeatedMember {
            identity: AgentIdentity::from("reserved-reseat"),
            runtime_id: AgentRuntimeId::from("reserved-reseat:0"),
            session_id: SessionId::from("reserved-reseat-session"),
            fence_token: FenceToken(10),
        };
        recover_created(
            &mut authority,
            &reserved.identity,
            RecoveredPresence::Tombstone,
            None,
        );
        assert!(
            begin_seat_ladder(&mut authority, &reserved, Generation(0), false, false).is_err(),
            "no spawn takes a removed entry's name"
        );
    }

    /// The declared apply never declares over a Created, removed or
    /// unreadable name: each is refused typed for that identity alone and
    /// nothing is written, and the seal of a complete roster that leaves a
    /// Created entry out never unlists it.
    #[test]
    fn the_declared_apply_refuses_a_created_removed_or_unreadable_name() {
        let (mut authority, member) = dormant_member_authority("created-listed");
        recover_created(
            &mut authority,
            &member.identity,
            RecoveredPresence::Present,
            None,
        );
        let removed = AgentIdentity::from("removed-listed");
        recover_created(&mut authority, &removed, RecoveredPresence::Tombstone, None);
        let unreadable = AgentIdentity::from("unreadable-listed");
        recover_created(
            &mut authority,
            &unreadable,
            RecoveredPresence::Unreadable,
            None,
        );
        let before = authority.state().clone();
        for (identity, verdict) in [
            (
                &member.identity,
                IdentityEntryVerdict::RefusedNameOwnedByCreated,
            ),
            (&removed, IdentityEntryVerdict::RefusedNameTombstoned),
            (&unreadable, IdentityEntryVerdict::RefusedNameUnreadable),
        ] {
            assert_eq!(
                declare(&mut authority, identity, Declaration::default()),
                verdict,
                "{identity:?}"
            );
        }
        assert_eq!(authority.state(), &before, "a refusal writes nothing");
        assert_eq!(
            seal(&mut authority, std::collections::BTreeSet::new()),
            DeclaredRosterSealVerdict::Sealed
        );
        assert!(
            !authority
                .state()
                .identity_entry_retiring
                .contains(&member.identity),
            "the seal never unlists a Created entry"
        );
    }

    /// A store-owned entry hosted on its first use is created by its host's
    /// placed spawn holding its created custody: the remote ladder opens for
    /// it under that custody (a ladder without custody is refused its name),
    /// and its abort drops the custody and leaves the entry hosted on its
    /// first use.
    #[test]
    fn a_placed_ladder_under_created_custody_takes_a_hosted_store_owned_entry() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("placed-created");
        let transition = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RecordCreatedIdentityEntry {
                agent_identity: identity.clone(),
                preparation_required: false,
                placement: EntryPlacementKind::Placed,
                held_creation: false,
            },
        )
        .expect("the record answers");
        assert!(
            transition.effects().iter().any(|effect| matches!(
                effect,
                MobMachineEffect::CreatedIdentityEntryRecorded {
                    verdict: CreatedIdentityRecordVerdict::Recorded,
                    ..
                }
            )),
            "a new store-owned entry may be hosted on its first use"
        );
        let host = HostId("placed-created-host".to_string());
        let spawn_id = PlacedSpawnId("placed-created-spawn".to_string());
        authorize_remote_placed_spawn(&mut authority, &identity, &host, "spec-digest");
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                begin_remote_placed_spawn(&identity, &host, &spawn_id),
            )
            .is_err(),
            "a placed spawn without custody is refused the entry's name"
        );
        let begin = match begin_remote_placed_spawn(&identity, &host, &spawn_id) {
            MobMachineInput::BeginSpawnExec {
                agent_identity,
                agent_runtime_id,
                fence_token,
                generation,
                profile_material_digest,
                external_addressable,
                runtime_mode,
                bridge_session_id,
                replacing,
                placement,
                workgraph_required,
                rust_bundles_present,
                per_spawn_external_tools_present,
                mob_default_external_tools_present,
                default_llm_client_override_present,
                host_surface_mcp_allowlist_present,
                inherited_tool_filter_present,
                shell_env_present,
                mcp_stdio_env_present,
                mcp_http_headers_present,
                memory_required,
                mcp_required,
                resume_session_id,
                placed_spawn_id,
                placed_provision_operation_id,
                placed_operation_owner_session_id,
                effective_profile_override_present,
                effective_model_override_present,
                ..
            } => MobMachineInput::BeginSpawnExec {
                agent_identity,
                agent_runtime_id,
                fence_token,
                generation,
                profile_material_digest,
                external_addressable,
                runtime_mode,
                bridge_session_id,
                replacing,
                placement,
                workgraph_required,
                rust_bundles_present,
                per_spawn_external_tools_present,
                mob_default_external_tools_present,
                default_llm_client_override_present,
                host_surface_mcp_allowlist_present,
                inherited_tool_filter_present,
                shell_env_present,
                mcp_stdio_env_present,
                mcp_http_headers_present,
                memory_required,
                mcp_required,
                resume_session_id,
                placed_spawn_id,
                placed_provision_operation_id,
                placed_operation_owner_session_id,
                effective_profile_override_present,
                effective_model_override_present,
                entry_custody: false,
                created_custody: true,
                member_work_orders_required: false,
            },
            other => panic!("the placed spawn opens with BeginSpawnExec, got {other:?}"),
        };
        MobMachineMutator::apply(&mut authority, begin)
            .expect("the placed ladder opens under created custody");
        let state = authority.state();
        assert_eq!(
            state.spawn_exec_phase.get(&identity),
            Some(&SpawnExecPhase::MaterializePending)
        );
        assert!(state.spawn_exec_created_custody.contains(&identity));
        assert!(!state.spawn_exec_entry_custody.contains(&identity));
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::AbortSpawnExec {
                agent_identity: identity.clone(),
            },
        )
        .expect("the ladder aborts");
        let state = authority.state();
        assert!(!state.spawn_exec_created_custody.contains(&identity));
        assert_eq!(
            state.identity_entry_unseated.get(&identity),
            Some(&UnseatedEntryCause::HostedOnFirstUse),
            "the entry stays hosted on its first use"
        );
        assert_eq!(
            state.identity_entry_origins.get(&identity),
            Some(&IdentityEntryOrigin::Created)
        );
    }

    /// The admission of one identity change answers in its precedence: a
    /// receipt of the same request replays it even when its spec is no
    /// longer current, a changes hold refuses it first, and a store-owned
    /// update decided against another spec than its identity's current one
    /// is stale only once everything else admits it.
    #[test]
    fn an_identity_change_admission_answers_a_stale_spec_after_a_replay() {
        let (mut authority, _) = dormant_member_authority("change-admission");
        let admit = |authority: &mut MobMachineAuthority,
                     receipt: IdentityChangeReceiptKind,
                     spec_current: bool| {
            let transition = MobMachineMutator::apply(
                authority,
                MobMachineInput::AdmitIdentityChange {
                    receipt,
                    consent: IdentityChangeConsentKind::Policy,
                    permit_binds: false,
                    permit_admits: false,
                    host_operator: false,
                    grant_current: true,
                    spec_current,
                },
            )
            .expect("the admission answers every change");
            transition
                .effects()
                .iter()
                .find_map(|effect| match effect {
                    MobMachineEffect::IdentityChangeAdmissionResolved { verdict } => Some(*verdict),
                    _ => None,
                })
                .expect("the admission's verdict")
        };
        assert_eq!(
            admit(&mut authority, IdentityChangeReceiptKind::Absent, true),
            IdentityChangeAdmissionKind::Admitted
        );
        assert_eq!(
            admit(&mut authority, IdentityChangeReceiptKind::Absent, false),
            IdentityChangeAdmissionKind::StaleSpec
        );
        assert_eq!(
            admit(&mut authority, IdentityChangeReceiptKind::Same, false),
            IdentityChangeAdmissionKind::Replayed
        );
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::SetIdentityChangesHeld { held: true },
        )
        .expect("the host holds the changes");
        assert_eq!(
            admit(&mut authority, IdentityChangeReceiptKind::Absent, false),
            IdentityChangeAdmissionKind::ChangesHeld
        );
    }

    /// A store-owned identity's update declares its Created entry through
    /// the declared apply's own verdicts (created custody): the same spec
    /// keeps it, another runtime mode restamps it, another profile with the
    /// migration from its current role migrates it, and the entry stays
    /// Created. A roster's declaration of the name is refused as the store's
    /// (RefusedNameOwnedByCreated). A store-owned update's declaration of an
    /// archived Created entry is answered record only (its row is the whole
    /// change: MobMachine routes it from the step's own state, no longer the
    /// shell from a row read before it), and no arm takes one of a Declared
    /// entry.
    #[test]
    fn a_store_owned_update_takes_the_declared_apply_verdicts_under_created_custody() {
        let (mut authority, member) = dormant_member_authority("created-updated");
        recover_created(
            &mut authority,
            &member.identity,
            RecoveredPresence::Present,
            None,
        );
        let created = |declaration: Declaration<'static>| Declaration {
            created_custody: true,
            ..declaration
        };
        for (declaration, verdict) in [
            (created(Declaration::default()), IdentityEntryVerdict::Kept),
            (
                created(Declaration {
                    runtime_mode: SpawnPolicyRuntimeMode::TurnDriven,
                    ..Declaration::default()
                }),
                IdentityEntryVerdict::RuntimeModeRestamp,
            ),
            (
                created(Declaration {
                    profile: "other",
                    migration_from: Some("test"),
                    ..Declaration::default()
                }),
                IdentityEntryVerdict::RoleMigrate,
            ),
            (
                Declaration::default(),
                IdentityEntryVerdict::RefusedNameOwnedByCreated,
            ),
        ] {
            assert_eq!(
                declare(&mut authority, &member.identity, declaration),
                verdict
            );
            assert_eq!(
                authority
                    .state()
                    .identity_entry_origins
                    .get(&member.identity),
                Some(&IdentityEntryOrigin::Created),
                "the entry stays Created"
            );
        }

        let declared = AgentIdentity::from("declared-updated");
        assert_eq!(
            declare(&mut authority, &declared, Declaration::default()),
            IdentityEntryVerdict::SeatOwed
        );
        let archived = AgentIdentity::from("archived-updated");
        recover_created(&mut authority, &archived, RecoveredPresence::Archived, None);
        assert_eq!(
            declare(&mut authority, &archived, created(Declaration::default())),
            IdentityEntryVerdict::RecordOnly,
            "an archived identity's update changes its row alone"
        );
        assert!(
            MobMachineMutator::apply(
                &mut authority,
                declare_input(&declared, created(Declaration::default())),
            )
            .is_err(),
            "no arm declares a Declared entry under created custody"
        );
    }

    /// No worker reconcile spawns a removed name or retires a member whose
    /// name is unreadable, the agent lane refuses that member as an identity
    /// member, and the legacy adoption adopts neither it nor a Created entry.
    #[test]
    fn the_reconcile_the_agent_lane_and_the_adoption_spare_reserved_and_created_names() {
        let (mut authority, member) = dormant_member_authority("unreadable-member");
        recover_created(
            &mut authority,
            &member.identity,
            RecoveredPresence::Unreadable,
            None,
        );
        let removed = AgentIdentity::from("removed-desired");
        recover_created(&mut authority, &removed, RecoveredPresence::Tombstone, None);
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::Reconcile {
                desired: std::collections::BTreeSet::from([removed.clone()]),
                retire_stale: true,
            },
        )
        .expect("the reconcile answers");
        assert!(
            authority.state().members_to_spawn.is_empty(),
            "a removed name is never spawned"
        );
        assert!(
            authority.state().members_to_retire.is_empty(),
            "a member whose name is unreadable is never retired"
        );
        let lane = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ResolveAgentLaneMemberAdmission {
                agent_identity: member.identity.clone(),
            },
        )
        .expect("the agent lane's admission answers");
        assert!(lane.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::AgentLaneMemberAdmissionResolved {
                admission: AgentLaneMemberAdmissionKind::IdentityMember,
                ..
            }
        )));
        for identity in [&member.identity, &removed] {
            let adoption = MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::AdoptLegacyIdentityEntry {
                    agent_identity: identity.clone(),
                    generation: Generation(0),
                    durable_identity_marker: true,
                    own_identity_label: true,
                    listed: true,
                    intent_row: false,
                },
            )
            .expect("the adoption answers");
            assert!(
                adoption.effects().iter().any(|effect| matches!(
                    effect,
                    MobMachineEffect::LegacyIdentityEntryAdoptionResolved {
                        verdict: LegacyIdentityEntryAdoptionKind::NotAdoptable,
                        ..
                    }
                )),
                "{identity:?}"
            );
        }

        let (mut authority, created) = dormant_member_authority("created-adopted");
        recover_created(
            &mut authority,
            &created.identity,
            RecoveredPresence::Present,
            None,
        );
        let adoption = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::AdoptLegacyIdentityEntry {
                agent_identity: created.identity.clone(),
                generation: Generation(0),
                durable_identity_marker: true,
                own_identity_label: true,
                listed: true,
                intent_row: false,
            },
        )
        .expect("the adoption answers");
        assert!(adoption.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::LegacyIdentityEntryAdoptionResolved {
                verdict: LegacyIdentityEntryAdoptionKind::NotAdoptable,
                ..
            }
        )));
    }

    // ---------------------------------------------------------------------
    // Host preparation and held constructions (0.9.9)
    // ---------------------------------------------------------------------

    /// A held construction's start (`BeginPreparationConstruction`).
    fn begin_construction(
        authority: &mut MobMachineAuthority,
        identity: &AgentIdentity,
        attempt: u64,
        constructed: bool,
    ) -> PreparationConstructionVerdict {
        let transition = MobMachineMutator::apply(
            authority,
            MobMachineInput::BeginPreparationConstruction {
                agent_identity: identity.clone(),
                attempt,
                constructed,
            },
        )
        .expect("a construction's start answers");
        transition
            .effects()
            .iter()
            .find_map(|effect| match effect {
                MobMachineEffect::PreparationConstructionResolved { verdict, .. } => Some(*verdict),
                _ => None,
            })
            .expect("a construction's start emits its verdict")
    }

    /// A settle of an identity's preparation (`SettleHostPreparation`).
    fn settle_preparation(
        authority: &mut MobMachineAuthority,
        identity: &AgentIdentity,
        attempt: Option<u64>,
        before_deadline: bool,
        binding_matches: bool,
    ) -> PreparationSettleVerdict {
        let transition = MobMachineMutator::apply(
            authority,
            MobMachineInput::SettleHostPreparation {
                agent_identity: identity.clone(),
                attempt,
                constructed: true,
                before_deadline,
                binding_matches,
            },
        )
        .expect("a settle answers");
        transition
            .effects()
            .iter()
            .find_map(|effect| match effect {
                MobMachineEffect::PreparationSettleResolved { verdict, .. } => Some(*verdict),
                _ => None,
            })
            .expect("a settle emits its verdict")
    }

    /// An attempt's end (`EndPreparationConstruction`).
    fn end_construction(
        authority: &mut MobMachineAuthority,
        identity: &AgentIdentity,
        attempt: u64,
        end: ConstructionEndKind,
    ) -> ConstructionEndVerdict {
        let transition = MobMachineMutator::apply(
            authority,
            MobMachineInput::EndPreparationConstruction {
                agent_identity: identity.clone(),
                attempt,
                end,
            },
        )
        .expect("an attempt's end answers");
        transition
            .effects()
            .iter()
            .find_map(|effect| match effect {
                MobMachineEffect::PreparationConstructionEnded { verdict, .. } => Some(*verdict),
                _ => None,
            })
            .expect("an attempt's end emits its verdict")
    }

    /// The membership commit of a held construction's ladder, as the
    /// publication of its activation commits it.
    fn publish_construction(member: &SeatedMember, generation: Generation) -> MobMachineInput {
        MobMachineInput::CommitSpawnMembership {
            agent_identity: member.identity.clone(),
            agent_runtime_id: member.runtime_id.clone(),
            fence_token: member.fence_token,
            generation,
            profile_material_digest: "declared-seat-profile-digest".to_string(),
            external_addressable: false,
            runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
            bridge_session_id: Some(member.session_id.clone()),
            replacing: None,
            member_peer_endpoint: None,
            spec_digest_echo: None,
            ack_engine_version: None,
            placed_spawn_id: None,
            provision_operation_id: None,
            definition_wiring_exempt: false,
        }
    }

    /// Row: a roster's declaration of an identity never created whose host's
    /// rule requires its preparation leaves it unseated, PreparationPending,
    /// derived again at each apply; a declaration that no longer requires
    /// it owes its seat. A store-owned identity's update requires none.
    #[test]
    fn a_declared_identity_awaits_its_preparation_until_its_rule_requires_none() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("prepared");
        let required = || Declaration {
            preparation_required: true,
            ..Declaration::default()
        };
        for _ in 0..2 {
            assert_eq!(
                declare(&mut authority, &identity, required()),
                IdentityEntryVerdict::PreparationPending
            );
            assert_eq!(
                authority.state().identity_entry_unseated.get(&identity),
                Some(&UnseatedEntryCause::PreparationPending)
            );
            assert_eq!(
                authority.state().identity_entry_origins.get(&identity),
                Some(&IdentityEntryOrigin::Declared)
            );
        }
        assert_eq!(
            declare(&mut authority, &identity, Declaration::default()),
            IdentityEntryVerdict::SeatOwed
        );
        assert_eq!(
            authority.state().identity_entry_unseated.get(&identity),
            Some(&UnseatedEntryCause::SeatOwed)
        );
        // A seated identity's rule asks nothing of it.
        let seated = seat_live_entry_member(&mut authority, "seated-prepared", 73);
        assert_eq!(
            declare(&mut authority, &seated.identity, required()),
            IdentityEntryVerdict::Kept
        );
    }

    /// Row: a held construction's attempt is accepted once and nothing
    /// replaces it. MobMachine holds one attempt of an entry awaiting its
    /// preparation, and only its ladder opens for the entry; a settle that
    /// names another attempt, is decided at the deadline, or does not bind
    /// the construction is refused, and one without an attempt is refused
    /// for a `constructed` preparation; the settle naming the held attempt
    /// accepts its activation, and from then on no abort, expiry, newer
    /// attempt or declaration replaces it, and no membership commit but its
    /// publication's seats the entry, which ends the attempt.
    #[test]
    fn a_held_construction_is_accepted_once_and_nothing_replaces_it() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("constructed");
        assert_eq!(
            declare(
                &mut authority,
                &identity,
                Declaration {
                    preparation_required: true,
                    ..Declaration::default()
                }
            ),
            IdentityEntryVerdict::PreparationPending
        );
        let member = SeatedMember {
            identity: identity.clone(),
            runtime_id: AgentRuntimeId("constructed:0".to_string()),
            session_id: SessionId::from("session-constructed".to_string()),
            fence_token: FenceToken(7),
        };
        assert_eq!(
            begin_construction(&mut authority, &identity, 1, false),
            PreparationConstructionVerdict::NotConstructed
        );
        assert_eq!(
            begin_construction(&mut authority, &identity, 1, true),
            PreparationConstructionVerdict::Held
        );
        assert_eq!(
            begin_construction(&mut authority, &identity, 2, true),
            PreparationConstructionVerdict::ConstructionOpen
        );
        // Only the held attempt's ladder opens for the entry.
        open_custody_seat_ladder(&mut authority, &member, Generation(0));
        assert!(
            MobMachineMutator::apply(&mut authority, publish_construction(&member, Generation(0)))
                .is_err(),
            "no membership commit publishes an attempt whose activation was not accepted"
        );
        assert_eq!(
            settle_preparation(&mut authority, &identity, Some(2), true, true),
            PreparationSettleVerdict::StaleAttempt
        );
        assert_eq!(
            settle_preparation(&mut authority, &identity, Some(1), false, true),
            PreparationSettleVerdict::Expired
        );
        assert_eq!(
            settle_preparation(&mut authority, &identity, Some(1), true, false),
            PreparationSettleVerdict::Mismatch
        );
        assert_eq!(
            settle_preparation(&mut authority, &identity, None, true, true),
            PreparationSettleVerdict::ConstructionRequired
        );
        assert_eq!(
            settle_preparation(&mut authority, &identity, Some(1), true, true),
            PreparationSettleVerdict::ActivationAccepted
        );
        assert!(
            authority
                .state()
                .identity_entry_constructions_held
                .is_empty()
        );
        assert_eq!(
            authority
                .state()
                .identity_entry_constructions_activating
                .get(&identity),
            Some(&1)
        );
        for end in [ConstructionEndKind::Aborted, ConstructionEndKind::Expired] {
            assert_eq!(
                end_construction(&mut authority, &identity, 1, end),
                ConstructionEndVerdict::ActivationPending
            );
        }
        assert_eq!(
            begin_construction(&mut authority, &identity, 2, true),
            PreparationConstructionVerdict::ConstructionOpen
        );
        assert_eq!(
            settle_preparation(&mut authority, &identity, Some(1), true, true),
            PreparationSettleVerdict::ActivationPending
        );
        assert_eq!(
            declare(
                &mut authority,
                &identity,
                Declaration {
                    preparation_required: true,
                    ..Declaration::default()
                }
            ),
            IdentityEntryVerdict::LifecycleInFlight,
            "an apply leaves an entry with an open attempt to the attempt's end"
        );
        MobMachineMutator::apply(&mut authority, publish_construction(&member, Generation(0)))
            .expect("the accepted activation's publication commits its membership");
        let state = authority.state();
        assert!(state.identity_to_runtime.contains_key(&identity));
        assert!(!state.identity_entry_unseated.contains_key(&identity));
        assert!(
            state.identity_entry_constructions_activating.is_empty(),
            "the publication ends the attempt"
        );
        assert_eq!(
            state.identity_entry_origins.get(&identity),
            Some(&IdentityEntryOrigin::Declared)
        );
    }

    /// Whether a ladder of `member` at `generation` opens holding the given
    /// custodies (`BeginSpawnExec`), its profile authorized first.
    fn try_open_seat_ladder(
        authority: &mut MobMachineAuthority,
        member: &SeatedMember,
        generation: Generation,
        entry_custody: bool,
        created_custody: bool,
    ) -> bool {
        let profile_material_digest = "declared-seat-profile-digest".to_string();
        MobMachineMutator::apply(
            authority,
            MobMachineInput::AuthorizeSpawnProfile {
                agent_identity: member.identity.clone(),
                profile_name: "test".to_string(),
                model: "test-model".to_string(),
                profile_material_digest: profile_material_digest.clone(),
                tool_config_digest: "test-tool-config-digest".to_string(),
                skills_digest: "test-skills-digest".to_string(),
                provider_params_digest: None,
                output_schema_digest: None,
                external_addressable: false,
                resolved_spec_digest: None,
            },
        )
        .expect("the seat's profile is authorized");
        MobMachineMutator::apply(
            authority,
            MobMachineInput::BeginSpawnExec {
                agent_identity: member.identity.clone(),
                agent_runtime_id: member.runtime_id.clone(),
                fence_token: member.fence_token,
                generation,
                profile_material_digest,
                external_addressable: false,
                runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                bridge_session_id: Some(member.session_id.clone()),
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
                entry_custody,
                created_custody,
                member_work_orders_required: false,
            },
        )
        .is_ok()
    }

    /// Row (RED): a construction's own spawn opens its ladder at its
    /// publication, after the settle accepted its activation: the shell
    /// opens a spawn's ladder once its provision returned, and a held
    /// construction's provision returns only once its accepted activation
    /// published the member. The ladder opens holding the entry's custody
    /// while the attempt is activating, and its membership commit seats the
    /// entry and ends the attempt, for either custody.
    ///
    /// RED on the old tree: a ladder takes an entry awaiting its preparation
    /// only while its attempt is held, so the accepted activation's own
    /// ladder is refused and its publication fails.
    #[test]
    fn an_accepted_activations_construction_opens_its_ladder_at_its_publication() {
        let mut authority = MobMachineAuthority::new();
        let roster = AgentIdentity::from("roster-built");
        assert_eq!(
            declare(
                &mut authority,
                &roster,
                Declaration {
                    preparation_required: true,
                    ..Declaration::default()
                }
            ),
            IdentityEntryVerdict::PreparationPending
        );
        let created = AgentIdentity::from("store-built");
        let recorded = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RecordCreatedIdentityEntry {
                agent_identity: created.clone(),
                preparation_required: true,
                placement: EntryPlacementKind::Local,
                held_creation: false,
            },
        )
        .expect("the record answers");
        assert!(recorded.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::CreatedIdentityEntryRecorded {
                verdict: CreatedIdentityRecordVerdict::Recorded,
                ..
            }
        )));
        for (
            identity,
            runtime_id,
            session_id,
            fence_token,
            entry_custody,
            created_custody,
            origin,
        ) in [
            (
                &roster,
                "roster-built:0",
                "session-roster-built",
                11,
                true,
                false,
                IdentityEntryOrigin::Declared,
            ),
            (
                &created,
                "store-built:0",
                "session-store-built",
                12,
                false,
                true,
                IdentityEntryOrigin::Created,
            ),
        ] {
            let member = SeatedMember {
                identity: identity.clone(),
                runtime_id: AgentRuntimeId(runtime_id.to_string()),
                session_id: SessionId::from(session_id.to_string()),
                fence_token: FenceToken(fence_token),
            };
            assert_eq!(
                begin_construction(&mut authority, identity, 1, true),
                PreparationConstructionVerdict::Held
            );
            assert_eq!(
                settle_preparation(&mut authority, identity, Some(1), true, true),
                PreparationSettleVerdict::ActivationAccepted
            );
            assert!(
                try_open_seat_ladder(
                    &mut authority,
                    &member,
                    Generation(0),
                    entry_custody,
                    created_custody
                ),
                "{identity:?}: the accepted activation's own ladder opens"
            );
            MobMachineMutator::apply(&mut authority, publish_construction(&member, Generation(0)))
                .expect("the accepted activation's publication commits its membership");
            let state = authority.state();
            assert!(
                state.identity_to_runtime.contains_key(identity),
                "{identity:?}"
            );
            assert!(
                !state.identity_entry_unseated.contains_key(identity),
                "{identity:?}"
            );
            assert!(
                !state
                    .identity_entry_constructions_activating
                    .contains_key(identity),
                "{identity:?}: the publication ends the attempt"
            );
            assert_eq!(state.identity_entry_origins.get(identity), Some(&origin));
        }
    }

    /// Row: an attempt ended before its activation leaves the entry pending,
    /// and a new attempt may follow; a failed publication ends an accepted
    /// one the same way; an entry awaiting no preparation takes no
    /// construction, and a store-owned entry's settle without a
    /// construction owes its seat.
    #[test]
    fn an_ended_attempt_leaves_the_entry_pending_and_a_settle_without_one_owes_its_seat() {
        let mut authority = MobMachineAuthority::new();
        let identity = AgentIdentity::from("pending");
        assert_eq!(
            begin_construction(&mut authority, &identity, 1, true),
            PreparationConstructionVerdict::NotPending
        );
        assert_eq!(
            declare(
                &mut authority,
                &identity,
                Declaration {
                    preparation_required: true,
                    ..Declaration::default()
                }
            ),
            IdentityEntryVerdict::PreparationPending
        );
        for (attempt, end) in [
            (1, ConstructionEndKind::Aborted),
            (2, ConstructionEndKind::Expired),
            (3, ConstructionEndKind::Refused),
        ] {
            assert_eq!(
                begin_construction(&mut authority, &identity, attempt, true),
                PreparationConstructionVerdict::Held
            );
            assert_eq!(
                end_construction(&mut authority, &identity, attempt, end),
                ConstructionEndVerdict::Ended
            );
            assert_eq!(
                end_construction(&mut authority, &identity, attempt, end),
                ConstructionEndVerdict::NotOpen,
                "an ended attempt ends once"
            );
            assert_eq!(
                authority.state().identity_entry_unseated.get(&identity),
                Some(&UnseatedEntryCause::PreparationPending)
            );
        }
        assert_eq!(
            begin_construction(&mut authority, &identity, 4, true),
            PreparationConstructionVerdict::Held
        );
        assert_eq!(
            settle_preparation(&mut authority, &identity, Some(4), true, true),
            PreparationSettleVerdict::ActivationAccepted
        );
        assert_eq!(
            end_construction(
                &mut authority,
                &identity,
                4,
                ConstructionEndKind::PublicationFailed
            ),
            ConstructionEndVerdict::Ended
        );
        assert_eq!(
            authority.state().identity_entry_unseated.get(&identity),
            Some(&UnseatedEntryCause::PreparationPending),
            "a failed publication leaves the entry pending"
        );
        assert_eq!(
            settle_preparation(&mut authority, &identity, Some(4), true, true),
            PreparationSettleVerdict::StaleAttempt
        );

        let created = AgentIdentity::from("required");
        let recorded = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RecordCreatedIdentityEntry {
                agent_identity: created.clone(),
                preparation_required: true,
                placement: EntryPlacementKind::Local,
                held_creation: false,
            },
        )
        .expect("the record answers");
        assert!(recorded.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::CreatedIdentityEntryRecorded {
                verdict: CreatedIdentityRecordVerdict::Recorded,
                ..
            }
        )));
        let transition = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::SettleHostPreparation {
                agent_identity: created.clone(),
                attempt: None,
                constructed: false,
                before_deadline: false,
                binding_matches: false,
            },
        )
        .expect("the settle answers");
        assert!(transition.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::PreparationSettleResolved {
                verdict: PreparationSettleVerdict::Seat,
                ..
            }
        )));
        assert_eq!(
            authority.state().identity_entry_unseated.get(&created),
            Some(&UnseatedEntryCause::SeatOwed),
            "the settled entry is owed its seat"
        );
    }

    // ---------------------------------------------------------------------
    // Identity changes and the one-entry unlist (0.9.9)
    // ---------------------------------------------------------------------

    /// One identity's removal, archive or unarchive, and its verdict.
    fn change_entry(
        authority: &mut MobMachineAuthority,
        identity: &AgentIdentity,
        kind: IdentityEntryChangeKind,
    ) -> IdentityEntryChangeVerdict {
        let agent_identity = identity.clone();
        let input = match kind {
            IdentityEntryChangeKind::Remove => {
                MobMachineInput::RemoveIdentityEntry { agent_identity }
            }
            IdentityEntryChangeKind::Archive => {
                MobMachineInput::ArchiveIdentityEntry { agent_identity }
            }
            IdentityEntryChangeKind::Unarchive => {
                MobMachineInput::UnarchiveIdentityEntry { agent_identity }
            }
        };
        MobMachineMutator::apply(authority, input)
            .expect("the change answers")
            .effects()
            .iter()
            .find_map(|effect| match effect {
                MobMachineEffect::IdentityEntryChangeResolved { verdict, .. } => Some(*verdict),
                _ => None,
            })
            .expect("the change emits its verdict")
    }

    /// One roster-owned identity's unlist, and its verdict.
    fn unlist(authority: &mut MobMachineAuthority, identity: &AgentIdentity) -> UnlistEntryVerdict {
        let transition = MobMachineMutator::apply(
            authority,
            MobMachineInput::UnlistIdentityEntry {
                agent_identity: identity.clone(),
            },
        )
        .expect("the unlist answers");
        let verdict = transition
            .effects()
            .iter()
            .find_map(|effect| match effect {
                MobMachineEffect::IdentityEntryUnlisted { verdict, .. } => Some(*verdict),
                _ => None,
            })
            .expect("the unlist emits its verdict");
        // The unlist that ends an entry names the identity's end (the shell
        // ends its grants on it); no other unlist does.
        let ended = transition.effects().iter().any(|effect| {
            matches!(
                effect,
                MobMachineEffect::IdentityEnded { agent_identity } if agent_identity == identity
            )
        });
        assert_eq!(
            ended,
            verdict == UnlistEntryVerdict::Removed,
            "an unlist names the end of exactly the entry it ends: {verdict:?}"
        );
        verdict
    }

    /// An identity awaiting its host's preparation is never archived: its
    /// archive is refused PreparationPending whatever attempt is open and
    /// changes nothing. Its removal ends a held attempt in the same step and
    /// tombstones the name, and waits while an accepted activation's
    /// publication is in flight.
    #[test]
    fn a_pending_identitys_archive_is_refused_and_its_removal_ends_a_held_attempt() {
        let mut authority = MobMachineAuthority::new();
        let required = AgentIdentity::from("pending-required");
        let held = AgentIdentity::from("pending-held");
        let activating = AgentIdentity::from("pending-activating");
        for identity in [&required, &held, &activating] {
            recover_created(
                &mut authority,
                identity,
                RecoveredPresence::PresentUnseated,
                None,
            );
        }
        assert_eq!(
            begin_construction(&mut authority, &held, 1, true),
            PreparationConstructionVerdict::Held
        );
        assert_eq!(
            begin_construction(&mut authority, &activating, 1, true),
            PreparationConstructionVerdict::Held
        );
        assert_eq!(
            settle_preparation(&mut authority, &activating, Some(1), true, true),
            PreparationSettleVerdict::ActivationAccepted
        );
        let before = authority.state().clone();
        for identity in [&required, &held, &activating] {
            assert_eq!(
                change_entry(&mut authority, identity, IdentityEntryChangeKind::Archive),
                IdentityEntryChangeVerdict::PreparationPending,
                "{identity:?}"
            );
        }
        assert_eq!(
            authority.state(),
            &before,
            "a refused archive changes nothing"
        );

        assert_eq!(
            change_entry(&mut authority, &held, IdentityEntryChangeKind::Remove),
            IdentityEntryChangeVerdict::Removed
        );
        let state = authority.state();
        assert!(
            !state.identity_entry_constructions_held.contains_key(&held),
            "the removal ends the held attempt in its step"
        );
        assert!(state.identity_entry_tombstones.contains(&held));
        assert!(!state.identity_entry_origins.contains_key(&held));
        assert_eq!(
            change_entry(&mut authority, &activating, IdentityEntryChangeKind::Remove),
            IdentityEntryChangeVerdict::InFlight,
            "an accepted activation's publication is in flight"
        );
        assert_eq!(
            change_entry(&mut authority, &required, IdentityEntryChangeKind::Remove),
            IdentityEntryChangeVerdict::Removed
        );
    }

    /// A new store-owned entry's cause is MobMachine's, derived from the
    /// request's facts with the declared apply's precedence for an identity
    /// never created (`created_entry_cause`): its preparation first, then a
    /// placed or externally bound spec, then its held creation, and
    /// otherwise its seat owed.
    #[test]
    fn a_created_entrys_cause_is_derived_from_the_requests_facts() {
        let mut authority = MobMachineAuthority::new();
        for (name, preparation_required, placement, held_creation, cause) in [
            (
                "cause-prepared",
                true,
                EntryPlacementKind::Placed,
                true,
                UnseatedEntryCause::PreparationPending,
            ),
            (
                "cause-placed",
                false,
                EntryPlacementKind::Placed,
                true,
                UnseatedEntryCause::HostedOnFirstUse,
            ),
            (
                "cause-external",
                false,
                EntryPlacementKind::External,
                false,
                UnseatedEntryCause::HostedOnFirstUse,
            ),
            (
                "cause-held",
                false,
                EntryPlacementKind::Local,
                true,
                UnseatedEntryCause::HeldCreation,
            ),
            (
                "cause-owed",
                false,
                EntryPlacementKind::Local,
                false,
                UnseatedEntryCause::SeatOwed,
            ),
        ] {
            let identity = AgentIdentity::from(name);
            let recorded = MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::RecordCreatedIdentityEntry {
                    agent_identity: identity.clone(),
                    preparation_required,
                    placement,
                    held_creation,
                },
            )
            .expect("the record answers");
            assert!(
                recorded.effects().iter().any(|effect| matches!(
                    effect,
                    MobMachineEffect::CreatedIdentityEntryRecorded {
                        verdict: CreatedIdentityRecordVerdict::Recorded,
                        ..
                    }
                )),
                "{name}"
            );
            assert_eq!(
                authority.state().identity_entry_unseated.get(&identity),
                Some(&cause),
                "{name}"
            );
        }
    }

    /// A store-owned update of an archived identity, or of one awaiting its
    /// host's preparation, is answered record only and changes nothing in
    /// the machine: its row is the whole change.
    #[test]
    fn a_store_owned_update_of_an_archived_or_pending_identity_is_record_only() {
        let mut authority = MobMachineAuthority::new();
        let archived = AgentIdentity::from("update-archived");
        let pending = AgentIdentity::from("update-pending");
        recover_created(&mut authority, &archived, RecoveredPresence::Archived, None);
        recover_created(
            &mut authority,
            &pending,
            RecoveredPresence::PresentUnseated,
            None,
        );
        let before = authority.state().clone();
        for identity in [&archived, &pending] {
            assert_eq!(
                declare(
                    &mut authority,
                    identity,
                    Declaration {
                        created_custody: true,
                        ..Declaration::default()
                    }
                ),
                IdentityEntryVerdict::RecordOnly,
                "{identity:?}"
            );
        }
        assert_eq!(
            authority.state(),
            &before,
            "a record-only verdict writes nothing"
        );
    }

    /// The one-entry unlist decides on its identity alone, as the seal
    /// decides an unlisted Declared entry: a seated entry is marked, an
    /// unseated one ends at once, a name that is no Declared entry (a
    /// worker's, or none) is left as it is, and no other entry is read or
    /// changed.
    #[test]
    fn the_one_entry_unlist_decides_on_its_identity_alone() {
        let mut authority = MobMachineAuthority::new();
        let seated = seat_live_entry_member(&mut authority, "unlist-seated", 81);
        let other = seat_live_entry_member(&mut authority, "unlist-other", 82);
        let worker = seat_live_member_with_endpoint(&mut authority, "unlist-worker", 83);
        let unseated = AgentIdentity::from("unlist-unseated");
        assert_eq!(
            declare(&mut authority, &unseated, Declaration::default()),
            IdentityEntryVerdict::SeatOwed
        );
        assert_eq!(
            unlist(&mut authority, &seated.identity),
            UnlistEntryVerdict::Retiring
        );
        let state = authority.state();
        assert!(state.identity_entry_retiring.contains(&seated.identity));
        assert!(
            !state.identity_entry_retiring.contains(&other.identity),
            "no other entry is marked"
        );
        assert_eq!(
            unlist(&mut authority, &unseated),
            UnlistEntryVerdict::Removed
        );
        let state = authority.state();
        assert!(!state.identity_entry_origins.contains_key(&unseated));
        assert!(state.identity_entry_origins.contains_key(&other.identity));
        let before = authority.state().clone();
        for identity in [&worker.identity, &AgentIdentity::from("unlist-nobody")] {
            assert_eq!(
                unlist(&mut authority, identity),
                UnlistEntryVerdict::NotADeclaredEntry,
                "{identity:?}"
            );
        }
        assert_eq!(authority.state(), &before, "nothing changes");
    }

    /// An unlisted roster-owned identity's archived session record holds its
    /// name: the end of its unlisted retirement ends the entry and keeps the
    /// record, and a new store-owned entry of the name is refused
    /// NameHeldByIdentity with the record kept, so a re-list restores the
    /// identity.
    #[test]
    fn an_unlisted_identitys_archived_session_record_holds_its_name() {
        let (mut authority, member) = dormant_member_authority("unlisted-name");
        authority
            .apply_signal(recover_entry_signal(&member.identity, &member.runtime_id))
            .expect("the replay records the entry");
        assert_eq!(
            unlist(&mut authority, &member.identity),
            UnlistEntryVerdict::Retiring
        );
        retire_and_archive(&mut authority, &member);
        let state = authority.state();
        assert!(
            !state.identity_entry_origins.contains_key(&member.identity),
            "the end of the unlisted retirement ends the entry"
        );
        assert!(
            state
                .identity_entry_archived_sessions
                .contains_key(&member.identity),
            "the identity's archived session record outlives the entry"
        );
        let recorded = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::RecordCreatedIdentityEntry {
                agent_identity: member.identity.clone(),
                preparation_required: false,
                placement: EntryPlacementKind::Local,
                held_creation: false,
            },
        )
        .expect("the record answers");
        assert!(recorded.effects().iter().any(|effect| matches!(
            effect,
            MobMachineEffect::CreatedIdentityEntryRecorded {
                verdict: CreatedIdentityRecordVerdict::NameHeldByIdentity,
                ..
            }
        )));
        assert!(
            authority
                .state()
                .identity_entry_archived_sessions
                .contains_key(&member.identity),
            "the refused record keeps the archived session record"
        );
    }

    /// One arm answers each created row of an identity during the replay: a
    /// removal's row after an archive's row of the same seated identity, or
    /// the reverse, contradicts the mark the first recovered and reads the
    /// name unreadable, so no identity carries both marks.
    #[test]
    fn a_second_row_contradicting_a_recovered_mark_reads_unreadable() {
        for (first, second) in [
            (RecoveredPresence::Archived, RecoveredPresence::Tombstone),
            (RecoveredPresence::Tombstone, RecoveredPresence::Archived),
        ] {
            let (mut authority, member) = dormant_member_authority("double-mark");
            recover_created(
                &mut authority,
                &member.identity,
                RecoveredPresence::Present,
                None,
            );
            recover_created(&mut authority, &member.identity, first, None);
            recover_created(&mut authority, &member.identity, second, None);
            let state = authority.state();
            assert!(
                state.identity_entry_unreadable.contains(&member.identity),
                "{first:?} then {second:?}"
            );
            assert!(
                !(state.identity_entry_removing.contains(&member.identity)
                    && state.identity_entry_archiving.contains(&member.identity)),
                "{first:?} then {second:?}: one mark at most"
            );
        }
    }

    // ---------------------------------------------------------------------
    // Owned edges (0.9.11)
    // ---------------------------------------------------------------------

    fn owned_edge(a: &AgentIdentity, b: &AgentIdentity) -> WiringEdge {
        WiringEdge::new(a.clone(), b.clone())
    }

    /// `owner`'s declaration of `edge`, and its verdict.
    fn declare_owned(
        authority: &mut MobMachineAuthority,
        edge: &WiringEdge,
        owner: &AgentIdentity,
    ) -> OwnedEdgeDeclareVerdict {
        MobMachineMutator::apply(
            authority,
            MobMachineInput::DeclareOwnedIdentityEdge {
                edge: edge.clone(),
                owner: owner.clone(),
            },
        )
        .expect("the declaration answers")
        .effects()
        .iter()
        .find_map(|effect| match effect {
            MobMachineEffect::OwnedIdentityEdgeDeclared { verdict, .. } => Some(*verdict),
            _ => None,
        })
        .expect("the declaration emits its verdict")
    }

    /// The end of `edge` naming `owner`, for `cause`, and its verdict.
    fn end_owned(
        authority: &mut MobMachineAuthority,
        edge: &WiringEdge,
        owner: &AgentIdentity,
        cause: OwnedEdgeEndCause,
    ) -> OwnedEdgeEndVerdict {
        MobMachineMutator::apply(
            authority,
            MobMachineInput::EndOwnedIdentityEdge {
                edge: edge.clone(),
                owner: owner.clone(),
                cause,
            },
        )
        .expect("the end answers")
        .effects()
        .iter()
        .find_map(|effect| match effect {
            MobMachineEffect::OwnedIdentityEdgeEnded { verdict, .. } => Some(*verdict),
            _ => None,
        })
        .expect("the end emits its verdict")
    }

    /// A plain unwire's admission of `edge`.
    fn admit_unwire(
        authority: &mut MobMachineAuthority,
        edge: &WiringEdge,
    ) -> MemberUnwireAdmission {
        MobMachineMutator::apply(
            authority,
            MobMachineInput::AdmitMemberUnwire { edge: edge.clone() },
        )
        .expect("the admission answers")
        .effects()
        .iter()
        .find_map(|effect| match effect {
            MobMachineEffect::MemberUnwireAdmissionResolved { verdict, .. } => Some(*verdict),
            _ => None,
        })
        .expect("the admission emits its verdict")
    }

    /// A Created entry of each name, owed its seat.
    fn created_entries(names: &[&str]) -> (MobMachineAuthority, Vec<AgentIdentity>) {
        let mut authority = MobMachineAuthority::new();
        let identities = names
            .iter()
            .map(|name| AgentIdentity::from(*name))
            .collect::<Vec<_>>();
        for identity in &identities {
            recover_created(&mut authority, identity, RecoveredPresence::Present, None);
        }
        (authority, identities)
    }

    /// An owned edge is declared once, by a store-owned identity at one of
    /// its ends, to another identity: a second declaration gives no custody,
    /// only its owner's change or a policy reload naming its owner ends it,
    /// and a plain unwire is refused while it is owned.
    ///
    /// RED: drop the declaration's record of the owner
    /// (`DeclareOwnedIdentityEdgeDeclared`): the declared edge has none.
    #[test]
    fn an_owned_edge_is_declared_once_and_ended_only_by_its_owner() {
        let (mut authority, identities) = created_entries(&["alpha", "beta"]);
        let (alpha, beta) = (&identities[0], &identities[1]);
        let edge = owned_edge(alpha, beta);
        assert_eq!(
            declare_owned(&mut authority, &edge, alpha),
            OwnedEdgeDeclareVerdict::Declared
        );
        assert_eq!(
            authority.state().identity_edge_owners.get(&edge),
            Some(alpha)
        );
        assert_eq!(
            declare_owned(&mut authority, &edge, beta),
            OwnedEdgeDeclareVerdict::AlreadyOwned,
            "a second declaration gives no custody"
        );
        assert_eq!(
            authority.state().identity_edge_owners.get(&edge),
            Some(alpha)
        );
        for cause in [
            OwnedEdgeEndCause::OwnerChange,
            OwnedEdgeEndCause::PolicyDenied,
        ] {
            assert_eq!(
                end_owned(&mut authority, &edge, beta, cause),
                OwnedEdgeEndVerdict::NotOwner,
                "{cause:?}"
            );
        }
        assert_eq!(
            admit_unwire(&mut authority, &edge),
            MemberUnwireAdmission::OwnedIdentityEdge
        );
        assert_eq!(
            end_owned(
                &mut authority,
                &edge,
                alpha,
                OwnedEdgeEndCause::PolicyDenied
            ),
            OwnedEdgeEndVerdict::Ended
        );
        assert!(authority.state().identity_edge_owners.is_empty());
        assert_eq!(
            admit_unwire(&mut authority, &edge),
            MemberUnwireAdmission::Admitted
        );
        assert_eq!(
            end_owned(&mut authority, &edge, alpha, OwnedEdgeEndCause::OwnerChange),
            OwnedEdgeEndVerdict::Absent
        );

        let nobody = AgentIdentity::from("nobody");
        assert_eq!(
            declare_owned(&mut authority, &owned_edge(alpha, &nobody), alpha),
            OwnedEdgeDeclareVerdict::PeerUnknown
        );
        assert_eq!(
            declare_owned(&mut authority, &owned_edge(alpha, &nobody), &nobody),
            OwnedEdgeDeclareVerdict::OwnerInvalid,
            "no entry owns an edge"
        );
        assert_eq!(
            declare_owned(&mut authority, &owned_edge(alpha, alpha), alpha),
            OwnedEdgeDeclareVerdict::OwnerInvalid,
            "no identity owns an edge to itself"
        );
        assert!(authority.state().identity_edge_owners.is_empty());
    }

    /// The removal of an end ends the owned edges of that end, whichever end
    /// owns them, and no other; an archive of an end keeps them.
    ///
    /// RED: drop the declaration's record of the owner: no edge is held.
    #[test]
    fn a_removal_ends_its_identitys_edges_and_an_archive_keeps_them() {
        let (mut authority, identities) = created_entries(&["alpha", "beta", "gamma"]);
        let (alpha, beta, gamma) = (&identities[0], &identities[1], &identities[2]);
        for (edge, owner) in [
            (owned_edge(alpha, beta), alpha),
            (owned_edge(alpha, gamma), alpha),
            (owned_edge(beta, gamma), beta),
        ] {
            assert_eq!(
                declare_owned(&mut authority, &edge, owner),
                OwnedEdgeDeclareVerdict::Declared
            );
        }
        assert_eq!(
            change_entry(&mut authority, gamma, IdentityEntryChangeKind::Archive),
            IdentityEntryChangeVerdict::Archived
        );
        assert_eq!(
            authority.state().identity_edge_owners.len(),
            3,
            "the archive keeps its identity's edges"
        );
        assert_eq!(
            change_entry(&mut authority, beta, IdentityEntryChangeKind::Remove),
            IdentityEntryChangeVerdict::Removed
        );
        assert_eq!(
            authority
                .state()
                .identity_edge_owners
                .iter()
                .map(|(edge, owner)| (edge.clone(), owner.clone()))
                .collect::<Vec<_>>(),
            vec![(owned_edge(alpha, gamma), alpha.clone())],
            "beta's removal ends its edges, whichever end owns them, and no other"
        );
        assert_eq!(
            declare_owned(&mut authority, &owned_edge(alpha, beta), alpha),
            OwnedEdgeDeclareVerdict::PeerUnknown,
            "a removed identity takes no edge"
        );
    }

    /// The boot recovers an owned edge from its owner's row: its other end
    /// may be no entry now (an unlisted roster-owned identity's), but no end
    /// is a tombstone, and no other row owns it already.
    ///
    /// RED: drop the recovery's record of the owner
    /// (`RecoverOwnedIdentityEdgeRecovered`): no edge is recovered.
    #[test]
    fn the_boot_recovers_an_owned_edge_from_its_owners_row() {
        let (mut authority, identities) = created_entries(&["alpha", "beta"]);
        let (alpha, beta) = (&identities[0], &identities[1]);
        let removed = AgentIdentity::from("removed");
        recover_created(&mut authority, &removed, RecoveredPresence::Tombstone, None);
        let unlisted = AgentIdentity::from("unlisted");
        let recover =
            |authority: &mut MobMachineAuthority, edge: &WiringEdge, owner: &AgentIdentity| {
                authority
                    .apply_signal(MobMachineSignal::RecoverOwnedIdentityEdge {
                        edge: edge.clone(),
                        owner: owner.clone(),
                    })
                    .expect("the recovery answers every row edge");
            };
        recover(&mut authority, &owned_edge(alpha, &unlisted), alpha);
        recover(&mut authority, &owned_edge(alpha, beta), alpha);
        recover(&mut authority, &owned_edge(alpha, beta), beta);
        recover(&mut authority, &owned_edge(alpha, &removed), alpha);
        recover(&mut authority, &owned_edge(&unlisted, beta), &unlisted);
        assert_eq!(
            authority
                .state()
                .identity_edge_owners
                .iter()
                .map(|(edge, owner)| (edge.clone(), owner.clone()))
                .collect::<std::collections::BTreeMap<_, _>>(),
            std::collections::BTreeMap::from([
                (owned_edge(alpha, &unlisted), alpha.clone()),
                (owned_edge(alpha, beta), alpha.clone()),
            ])
        );
    }

    // ---------------------------------------------------------------------
    // Owned edges in force (0.9.11)
    // ---------------------------------------------------------------------

    /// The realization verdict of `edge`.
    fn realize(authority: &mut MobMachineAuthority, edge: &WiringEdge) -> OwnedEdgeRealization {
        MobMachineMutator::apply(
            authority,
            MobMachineInput::AdmitOwnedEdgeRealization { edge: edge.clone() },
        )
        .expect("the realization answers")
        .effects()
        .iter()
        .find_map(|effect| match effect {
            MobMachineEffect::OwnedEdgeRealizationResolved { verdict, .. } => Some(*verdict),
            _ => None,
        })
        .expect("the realization emits its verdict")
    }

    /// An import's restoration of `edge` for `owner`, and its verdict.
    fn restore(
        authority: &mut MobMachineAuthority,
        edge: &WiringEdge,
        owner: &AgentIdentity,
    ) -> OwnedEdgeRestoreVerdict {
        MobMachineMutator::apply(
            authority,
            MobMachineInput::RestoreOwnedIdentityEdge {
                edge: edge.clone(),
                owner: owner.clone(),
            },
        )
        .expect("the restoration answers")
        .effects()
        .iter()
        .find_map(|effect| match effect {
            MobMachineEffect::OwnedIdentityEdgeRestored { verdict, .. } => Some(*verdict),
            _ => None,
        })
        .expect("the restoration emits its verdict")
    }

    /// An owned edge is in force only while both its ends are identity
    /// entries: an unlisted roster-owned end leaves it declared and out of
    /// force, so it is not realized and takes a plain unwire, its end's
    /// re-listing brings it back in force, and a worker that takes the
    /// unlisted end's free name is no end of it.
    ///
    /// RED: the edge counts in force whatever its ends
    /// (`owned_edge_in_force` reads the custody alone): the unlisted end's
    /// edge is realized.
    #[test]
    fn an_owned_edge_is_in_force_only_between_identity_entries() {
        let (mut authority, identities) = created_entries(&["alpha"]);
        let alpha = &identities[0];
        let listed = AgentIdentity::from("listed");
        assert_eq!(
            declare(&mut authority, &listed, Declaration::default()),
            IdentityEntryVerdict::SeatOwed
        );
        let edge = owned_edge(alpha, &listed);
        assert_eq!(
            declare_owned(&mut authority, &edge, alpha),
            OwnedEdgeDeclareVerdict::Declared
        );
        assert_eq!(
            realize(&mut authority, &edge),
            OwnedEdgeRealization::Realize
        );
        assert_eq!(
            admit_unwire(&mut authority, &edge),
            MemberUnwireAdmission::OwnedIdentityEdge
        );

        assert_eq!(unlist(&mut authority, &listed), UnlistEntryVerdict::Removed);
        assert_eq!(
            authority.state().identity_edge_owners.get(&edge),
            Some(alpha),
            "the unlisting leaves the edge declared"
        );
        assert_eq!(
            realize(&mut authority, &edge),
            OwnedEdgeRealization::EndNotAnIdentity,
            "an end no entry holds leaves the edge out of force"
        );
        assert_eq!(
            admit_unwire(&mut authority, &edge),
            MemberUnwireAdmission::Admitted
        );

        assert_eq!(
            declare(&mut authority, &listed, Declaration::default()),
            IdentityEntryVerdict::SeatOwed
        );
        assert_eq!(
            realize(&mut authority, &edge),
            OwnedEdgeRealization::Realize,
            "the re-listing brings the edge back in force"
        );
        assert_eq!(
            admit_unwire(&mut authority, &edge),
            MemberUnwireAdmission::OwnedIdentityEdge
        );

        assert_eq!(unlist(&mut authority, &listed), UnlistEntryVerdict::Removed);
        let worker = seat_live_member_with_endpoint(&mut authority, "listed", 91);
        assert_eq!(worker.identity, listed, "a worker takes the free name");
        assert_eq!(
            realize(&mut authority, &edge),
            OwnedEdgeRealization::EndNotAnIdentity,
            "the worker is no end of the edge"
        );
        assert_eq!(
            admit_unwire(&mut authority, &edge),
            MemberUnwireAdmission::Admitted,
            "the worker's own wiring takes a plain unwire"
        );
        assert_eq!(
            realize(
                &mut authority,
                &owned_edge(alpha, &AgentIdentity::from("nobody"))
            ),
            OwnedEdgeRealization::NotOwned
        );
    }

    /// An import restores a restored record's owned edges as the next
    /// start's recovery of the owner's row recovers them, the boot plan
    /// sealed or not: an edge whose other end no entry holds now is held,
    /// and an edge to a tombstone, from no entry or owned already is left.
    /// The custody map the import leaves is the one a restart reads.
    ///
    /// RED: the restoration needs the edge's other end to be an identity
    /// entry, as a declaration does: the edge to the unlisted identity is
    /// not held.
    #[test]
    fn an_import_restores_an_owned_edge_as_the_start_recovers_it() {
        let rows = || {
            let (mut authority, identities) = created_entries(&["alpha", "beta"]);
            let removed = AgentIdentity::from("removed");
            recover_created(&mut authority, &removed, RecoveredPresence::Tombstone, None);
            let (alpha, beta) = (identities[0].clone(), identities[1].clone());
            let unlisted = AgentIdentity::from("unlisted");
            let edges = vec![
                (owned_edge(&alpha, &unlisted), alpha.clone()),
                (owned_edge(&alpha, &beta), alpha.clone()),
                (owned_edge(&alpha, &beta), beta.clone()),
                (owned_edge(&alpha, &removed), alpha.clone()),
                (owned_edge(&unlisted, &beta), unlisted.clone()),
            ];
            (authority, alpha, unlisted, edges)
        };
        let (mut recovered, _, _, edges) = rows();
        for (edge, owner) in edges {
            recovered
                .apply_signal(MobMachineSignal::RecoverOwnedIdentityEdge { edge, owner })
                .expect("the recovery answers every row edge");
        }
        let (mut imported, alpha, unlisted, edges) = rows();
        MobMachineMutator::apply(&mut imported, MobMachineInput::SealBootMaterializationPlan)
            .expect("the boot plan seals");
        let verdicts: Vec<OwnedEdgeRestoreVerdict> = edges
            .iter()
            .map(|(edge, owner)| restore(&mut imported, edge, owner))
            .collect();
        assert_eq!(
            verdicts,
            vec![
                OwnedEdgeRestoreVerdict::Restored,
                OwnedEdgeRestoreVerdict::Restored,
                OwnedEdgeRestoreVerdict::Skipped,
                OwnedEdgeRestoreVerdict::Skipped,
                OwnedEdgeRestoreVerdict::Skipped,
            ]
        );
        assert_eq!(
            imported.state().identity_edge_owners,
            recovered.state().identity_edge_owners,
            "the import's custody is the one a restart recovers"
        );
        assert_eq!(
            imported
                .state()
                .identity_edge_owners
                .get(&owned_edge(&alpha, &unlisted)),
            Some(&alpha)
        );
    }

    // ---------------------------------------------------------------------
    // Adoption into store custody (0.9.11)
    // ---------------------------------------------------------------------

    /// A seated member at generation 0, past its activation: a worker, or
    /// a roster-owned identity (`entry`).
    fn seat_for_adoption(
        authority: &mut MobMachineAuthority,
        name: &str,
        entry: bool,
    ) -> AgentIdentity {
        let identity = AgentIdentity::from(name);
        let runtime_id = AgentRuntimeId::from(format!("{name}:0").as_str());
        seed_membership_committed_member_with(authority, &identity, &runtime_id, false, entry);
        MobMachineMutator::apply(
            authority,
            MobMachineInput::CommitSpawnActivation {
                agent_identity: identity.clone(),
            },
        )
        .expect("the seated member's activation settles");
        identity
    }

    /// An adoption of `identity` from `source`, at `generation`, and its
    /// verdict.
    fn adopt(
        authority: &mut MobMachineAuthority,
        identity: &AgentIdentity,
        source: IdentityAdoptionSource,
        generation: Option<Generation>,
    ) -> (IdentityAdoptionVerdict, Option<IdentityNotAdoptableReason>) {
        adopt_spawned(authority, identity, source, generation, false)
    }

    /// An adoption of `identity` from `source`, at `generation`, of a member
    /// spawned with a profile or model override (`spawn_overridden`) or
    /// not, and its verdict.
    fn adopt_spawned(
        authority: &mut MobMachineAuthority,
        identity: &AgentIdentity,
        source: IdentityAdoptionSource,
        generation: Option<Generation>,
        spawn_overridden: bool,
    ) -> (IdentityAdoptionVerdict, Option<IdentityNotAdoptableReason>) {
        MobMachineMutator::apply(
            authority,
            MobMachineInput::AdoptIdentityIntoStore {
                agent_identity: identity.clone(),
                source,
                generation,
                spawn_overridden,
            },
        )
        .expect("the adoption answers")
        .effects()
        .iter()
        .find_map(|effect| match effect {
            MobMachineEffect::IdentityAdoptionResolved {
                verdict, reason, ..
            } => Some((*verdict, *reason)),
            _ => None,
        })
        .expect("the adoption emits its verdict")
    }

    /// An adoption takes a roster-owned identity or a worker member into
    /// store custody as a Created entry, keeping its member's runtime,
    /// generation and session; a source that does not name the identity's
    /// custody, a name no member holds, a stale generation and a second
    /// adoption are refused, each with its own verdict.
    ///
    /// RED: drop the adoption's record of the Created origin
    /// (`AdoptIdentityIntoStoreAdopted`): the identity keeps its custody.
    #[test]
    fn an_adoption_takes_a_roster_identity_or_a_worker_and_keeps_its_incarnation() {
        let mut authority = MobMachineAuthority::new();
        let worker = seat_for_adoption(&mut authority, "adopted-worker", false);
        let listed = seat_for_adoption(&mut authority, "adopted-listed", true);
        let before = authority.state().clone();
        assert_eq!(
            adopt(
                &mut authority,
                &worker,
                IdentityAdoptionSource::Worker,
                Some(Generation(0))
            ),
            (IdentityAdoptionVerdict::Adopted, None)
        );
        assert_eq!(
            adopt(
                &mut authority,
                &listed,
                IdentityAdoptionSource::Roster,
                None
            ),
            (IdentityAdoptionVerdict::Adopted, None)
        );
        let state = authority.state();
        for identity in [&worker, &listed] {
            assert_eq!(
                state.identity_entry_origins.get(identity),
                Some(&IdentityEntryOrigin::Created)
            );
            assert_eq!(
                state.identity_to_runtime.get(identity),
                before.identity_to_runtime.get(identity),
                "the adoption keeps the runtime"
            );
            assert_eq!(
                state.identity_runtime_generations.get(identity),
                before.identity_runtime_generations.get(identity),
                "the adoption keeps the generation"
            );
            assert_eq!(
                state.member_session_bindings.get(identity),
                before.member_session_bindings.get(identity),
                "the adoption keeps the session"
            );
        }
        assert_eq!(
            adopt(
                &mut authority,
                &worker,
                IdentityAdoptionSource::Worker,
                Some(Generation(0))
            ),
            (
                IdentityAdoptionVerdict::NotAdoptable,
                Some(IdentityNotAdoptableReason::StoreOwned)
            ),
            "a second adoption"
        );

        let other_worker = seat_for_adoption(&mut authority, "other-worker", false);
        let other_listed = seat_for_adoption(&mut authority, "other-listed", true);
        assert_eq!(
            adopt(
                &mut authority,
                &other_worker,
                IdentityAdoptionSource::Roster,
                None
            ),
            (
                IdentityAdoptionVerdict::NotAdoptable,
                Some(IdentityNotAdoptableReason::NotAnIdentity)
            )
        );
        assert_eq!(
            adopt(
                &mut authority,
                &other_listed,
                IdentityAdoptionSource::Worker,
                Some(Generation(0))
            ),
            (
                IdentityAdoptionVerdict::NotAdoptable,
                Some(IdentityNotAdoptableReason::RosterOwned)
            )
        );
        assert_eq!(
            adopt(
                &mut authority,
                &AgentIdentity::from("nobody"),
                IdentityAdoptionSource::Worker,
                Some(Generation(0))
            ),
            (
                IdentityAdoptionVerdict::NotAdoptable,
                Some(IdentityNotAdoptableReason::NotAMember)
            )
        );
        assert_eq!(
            adopt(
                &mut authority,
                &other_worker,
                IdentityAdoptionSource::Worker,
                Some(Generation(3))
            ),
            (IdentityAdoptionVerdict::PredecessorMismatch, None)
        );
        assert_eq!(
            authority.state().identity_entry_origins.get(&other_worker),
            None,
            "a refusal changes nothing"
        );
    }

    /// An adoption waits for an open declared apply: refused, retryable,
    /// until the apply closes.
    ///
    /// RED: drop the open apply from the verdict's facts: the adoption runs
    /// beside the apply.
    #[test]
    fn adopt_waits_for_an_open_declared_apply() {
        let mut authority = MobMachineAuthority::new();
        let worker = seat_for_adoption(&mut authority, "waiting-worker", false);
        MobMachineMutator::apply(&mut authority, MobMachineInput::OpenDeclaredApply)
            .expect("the apply opens");
        assert_eq!(
            adopt(
                &mut authority,
                &worker,
                IdentityAdoptionSource::Worker,
                Some(Generation(0))
            ),
            (IdentityAdoptionVerdict::DeclaredApplyOpen, None)
        );
        MobMachineMutator::apply(&mut authority, MobMachineInput::CloseDeclaredApply)
            .expect("the apply closes");
        assert_eq!(
            adopt(
                &mut authority,
                &worker,
                IdentityAdoptionSource::Worker,
                Some(Generation(0))
            ),
            (IdentityAdoptionVerdict::Adopted, None)
        );
    }

    /// An adoption waits for a member step in flight: a spawn ladder still
    /// open, a member retiring (for its rotation), an unlisting and a
    /// removal retiring a roster-owned identity's member.
    ///
    /// RED: drop the steps in flight from the verdict's facts: the adoption
    /// takes a member mid-step.
    #[test]
    fn adopt_refuses_a_retiring_rotating_or_unsettled_member() {
        let mut authority = MobMachineAuthority::new();
        let laddered = AgentIdentity::from("laddered");
        seed_membership_committed_member(
            &mut authority,
            &laddered,
            &AgentRuntimeId::from("laddered:0"),
        );
        assert_eq!(
            adopt(
                &mut authority,
                &laddered,
                IdentityAdoptionSource::Worker,
                Some(Generation(0))
            ),
            (IdentityAdoptionVerdict::AdmissionUnsettled, None),
            "its spawn ladder is open"
        );

        let rotating = seat_live_member_with_endpoint(&mut authority, "rotating", 41);
        MobMachineMutator::apply(
            &mut authority,
            retire_input(&rotating, Some(rotating.session_id.clone())),
        )
        .expect("the rotation's retirement starts");
        assert_eq!(
            adopt(
                &mut authority,
                &rotating.identity,
                IdentityAdoptionSource::Worker,
                Some(Generation(0))
            ),
            (IdentityAdoptionVerdict::AdmissionUnsettled, None),
            "its member retires"
        );

        let unlisted = seat_for_adoption(&mut authority, "unlisted", true);
        assert_eq!(
            unlist(&mut authority, &unlisted),
            UnlistEntryVerdict::Retiring
        );
        assert_eq!(
            adopt(
                &mut authority,
                &unlisted,
                IdentityAdoptionSource::Roster,
                None
            ),
            (IdentityAdoptionVerdict::AdmissionUnsettled, None),
            "its unlisting retires its member"
        );

        let removed = seat_for_adoption(&mut authority, "removed", true);
        assert_eq!(
            change_entry(&mut authority, &removed, IdentityEntryChangeKind::Remove),
            IdentityEntryChangeVerdict::Retiring
        );
        assert_eq!(
            adopt(
                &mut authority,
                &removed,
                IdentityAdoptionSource::Roster,
                None
            ),
            (IdentityAdoptionVerdict::AdmissionUnsettled, None),
            "its removal retires its member"
        );
    }

    /// A worker placed on a member host is refused `not_adoptable`
    /// (placed): an adoption keeps a local member's binding only.
    #[test]
    fn a_placed_worker_is_refused_not_adoptable() {
        let (mut authority, _, edge) = placed_member_with_external_edge();
        let placed = edge.local.clone();
        let generation = authority
            .state()
            .identity_runtime_generations
            .get(&placed)
            .copied();
        assert_eq!(
            adopt(
                &mut authority,
                &placed,
                IdentityAdoptionSource::Worker,
                generation
            ),
            (
                IdentityAdoptionVerdict::NotAdoptable,
                Some(IdentityNotAdoptableReason::Placed)
            )
        );
    }

    /// A roster-owned identity awaiting its host (hosted on its first use,
    /// awaiting its held creation or its host's preparation) is refused
    /// `not_adoptable` with its reason; one owed its seat is adopted.
    #[test]
    fn an_unseated_roster_entry_awaiting_its_host_is_not_adoptable() {
        let mut authority = MobMachineAuthority::new();
        let cases = [
            (
                "hosted",
                Declaration {
                    placement: EntryPlacementKind::Placed,
                    ..Declaration::default()
                },
                IdentityNotAdoptableReason::HostedOnFirstUse,
            ),
            (
                "held",
                Declaration {
                    held_creation: true,
                    ..Declaration::default()
                },
                IdentityNotAdoptableReason::AwaitingHeldCreation,
            ),
            (
                "preparing",
                Declaration {
                    preparation_required: true,
                    ..Declaration::default()
                },
                IdentityNotAdoptableReason::AwaitingHostPreparation,
            ),
        ];
        for (name, declaration, reason) in cases {
            let identity = AgentIdentity::from(name);
            declare(&mut authority, &identity, declaration);
            assert_eq!(
                adopt(
                    &mut authority,
                    &identity,
                    IdentityAdoptionSource::Roster,
                    None
                ),
                (IdentityAdoptionVerdict::NotAdoptable, Some(reason)),
                "{name}"
            );
        }
        let owed = AgentIdentity::from("owed");
        assert_eq!(
            declare(&mut authority, &owed, Declaration::default()),
            IdentityEntryVerdict::SeatOwed
        );
        assert_eq!(
            adopt(&mut authority, &owed, IdentityAdoptionSource::Roster, None),
            (IdentityAdoptionVerdict::Adopted, None)
        );
        assert_eq!(
            authority.state().identity_entry_unseated.get(&owed),
            Some(&UnseatedEntryCause::SeatOwed),
            "a store-owned identity owed its seat now"
        );
    }

    /// MobMachine decides a worker's spawn override: a worker spawned with
    /// a profile or model override is not adoptable (`ProfileOverride`), as
    /// a store-owned identity's spec carries none, and nothing changes; the
    /// same worker spawned with none is adopted, and a roster-owned
    /// identity's adoption takes its roster's spec, override or not.
    ///
    /// RED: the verdict reads no override: the overridden worker is adopted.
    #[test]
    fn a_worker_spawned_with_an_override_is_not_adoptable() {
        let mut authority = MobMachineAuthority::new();
        let worker = seat_for_adoption(&mut authority, "overridden-worker", false);
        let listed = seat_for_adoption(&mut authority, "overridden-listed", true);
        let before = authority.state().clone();
        assert_eq!(
            adopt_spawned(
                &mut authority,
                &worker,
                IdentityAdoptionSource::Worker,
                Some(Generation(0)),
                true
            ),
            (
                IdentityAdoptionVerdict::NotAdoptable,
                Some(IdentityNotAdoptableReason::ProfileOverride)
            )
        );
        assert_eq!(authority.state(), &before, "nothing changes");
        assert_eq!(
            adopt_spawned(
                &mut authority,
                &worker,
                IdentityAdoptionSource::Worker,
                Some(Generation(0)),
                false
            ),
            (IdentityAdoptionVerdict::Adopted, None)
        );
        assert_eq!(
            adopt_spawned(
                &mut authority,
                &listed,
                IdentityAdoptionSource::Roster,
                None,
                true
            ),
            (IdentityAdoptionVerdict::Adopted, None)
        );
    }

    // ---------------------------------------------------------------------
    // The downgrade cycle (0.9.11)
    // ---------------------------------------------------------------------

    /// The host operator's purge with the store's `receipt`, and its verdict.
    fn purge_rows(
        authority: &mut MobMachineAuthority,
        receipt: IdentityChangeReceiptKind,
        host_operator: bool,
    ) -> IdentityRowsPurgeVerdict {
        purge_rows_present(authority, receipt, host_operator, true)
    }

    /// The purge with the store's `receipt` when the scan read rows
    /// (`rows_present`) or none, and its verdict.
    fn purge_rows_present(
        authority: &mut MobMachineAuthority,
        receipt: IdentityChangeReceiptKind,
        host_operator: bool,
        rows_present: bool,
    ) -> IdentityRowsPurgeVerdict {
        MobMachineMutator::apply(
            authority,
            MobMachineInput::PurgeIdentityRows {
                receipt,
                host_operator,
                rows_present,
            },
        )
        .expect("the purge answers")
        .effects()
        .iter()
        .find_map(|effect| match effect {
            MobMachineEffect::IdentityRowsPurgeResolved { verdict } => Some(*verdict),
            _ => None,
        })
        .expect("the purge emits its verdict")
    }

    /// Hold, or release, the mob's identity changes.
    fn hold_changes(authority: &mut MobMachineAuthority, held: bool) {
        MobMachineMutator::apply(authority, MobMachineInput::SetIdentityChangesHeld { held })
            .expect("the hold answers");
    }

    /// One exported record's import, and its verdict.
    fn import_record(
        authority: &mut MobMachineAuthority,
        identity: &AgentIdentity,
        kind: ImportedRecordKind,
        adopted_from_roster: bool,
        row: ImportedRowState,
        last_session: Option<&SessionId>,
    ) -> IdentityImportVerdict {
        MobMachineMutator::apply(
            authority,
            MobMachineInput::ImportIdentityRecord {
                agent_identity: identity.clone(),
                kind,
                adopted_from_roster,
                row,
                last_session: last_session.cloned(),
            },
        )
        .expect("the import answers every record")
        .effects()
        .iter()
        .find_map(|effect| match effect {
            MobMachineEffect::IdentityRecordImportResolved { verdict, .. } => Some(*verdict),
            _ => None,
        })
        .expect("the import emits its verdict")
    }

    /// The boot's pass of an entry name its scan read no row of.
    fn recover_rowless(authority: &mut MobMachineAuthority, identity: &AgentIdentity) {
        authority
            .apply_signal(MobMachineSignal::RecoverRowlessCreatedEntry {
                agent_identity: identity.clone(),
            })
            .expect("the recovery answers every entry name");
    }

    /// The admission of a host's change under its allow rule, and its
    /// verdict.
    fn admit_change(authority: &mut MobMachineAuthority) -> IdentityChangeAdmissionKind {
        MobMachineMutator::apply(
            authority,
            MobMachineInput::AdmitIdentityChange {
                receipt: IdentityChangeReceiptKind::Absent,
                consent: IdentityChangeConsentKind::Policy,
                permit_binds: false,
                permit_admits: false,
                host_operator: false,
                grant_current: true,
                spec_current: true,
            },
        )
        .expect("the admission answers every change")
        .effects()
        .iter()
        .find_map(|effect| match effect {
            MobMachineEffect::IdentityChangeAdmissionResolved { verdict } => Some(*verdict),
            _ => None,
        })
        .expect("the admission's verdict")
    }

    /// The purge is the host operator's, under held changes; once it went
    /// on, every identity change and every later purge is refused until the
    /// mob restarts, and nothing else of the machine moves: no member,
    /// session or entry.
    ///
    /// RED: drop the purge's record (`PurgeIdentityRowsPurged`): the next
    /// change is admitted.
    #[test]
    fn a_purge_is_the_host_operators_under_held_changes_and_refuses_changes_until_restart() {
        let (mut authority, _) = created_entries(&["alpha"]);
        let seated = seat_for_adoption(&mut authority, "seated", false);
        assert_eq!(
            purge_rows(&mut authority, IdentityChangeReceiptKind::Absent, true),
            IdentityRowsPurgeVerdict::ChangesNotHeld
        );
        hold_changes(&mut authority, true);
        assert_eq!(
            purge_rows(&mut authority, IdentityChangeReceiptKind::Absent, false),
            IdentityRowsPurgeVerdict::NotHostOperator
        );
        assert_eq!(
            purge_rows(&mut authority, IdentityChangeReceiptKind::Other, true),
            IdentityRowsPurgeVerdict::OperationReused
        );
        let before = authority.state().clone();
        assert_eq!(
            purge_rows(&mut authority, IdentityChangeReceiptKind::Absent, true),
            IdentityRowsPurgeVerdict::Purged
        );
        let state = authority.state();
        assert!(state.identity_rows_purged);
        assert_eq!(state.identity_entry_origins, before.identity_entry_origins);
        assert_eq!(
            state.identity_entry_unseated,
            before.identity_entry_unseated
        );
        assert_eq!(state.identity_to_runtime, before.identity_to_runtime);
        assert_eq!(
            state.member_session_bindings,
            before.member_session_bindings
        );
        assert!(state.identity_to_runtime.contains_key(&seated));
        assert_eq!(
            purge_rows(&mut authority, IdentityChangeReceiptKind::Same, true),
            IdentityRowsPurgeVerdict::Replayed,
            "a retry of the purge replays it"
        );
        assert_eq!(
            purge_rows(&mut authority, IdentityChangeReceiptKind::Absent, true),
            IdentityRowsPurgeVerdict::RowsPurged
        );
        hold_changes(&mut authority, false);
        assert_eq!(
            admit_change(&mut authority),
            IdentityChangeAdmissionKind::RowsPurged
        );
    }

    /// A start whose scan reads no row of a Created entry's name reserves
    /// it, unreadable and rowless: no spawn under created custody takes it.
    /// A Declared entry, which keeps no row, is left as it is.
    ///
    /// RED: drop the reservation (`RecoverRowlessCreatedEntryReserved`): the
    /// entry stays owed its seat, and its created custody spawn is admitted.
    #[test]
    fn a_created_entry_whose_row_the_start_reads_none_of_is_reserved() {
        let (mut authority, identities) = created_entries(&["purged"]);
        let purged = &identities[0];
        let listed = seat_for_adoption(&mut authority, "listed", true);
        recover_rowless(&mut authority, purged);
        recover_rowless(&mut authority, &listed);
        let state = authority.state();
        assert!(state.identity_entry_unreadable.contains(purged));
        assert!(state.identity_entry_rowless.contains(purged));
        assert!(!state.identity_entry_unreadable.contains(&listed));
        assert!(!state.identity_entry_rowless.contains(&listed));
        assert_eq!(
            probe(&mut authority, purged, false, true),
            MemberAdmissionVerdictKind::IdentityNameReserved,
            "no created custody spawn seats the reserved name"
        );
    }

    /// The import restores each record by its name's facts: a rowless
    /// entry's member in place, or its seat owed on its archived session; a
    /// pending, an archived and a removed name's record as recorded; a
    /// roster's adopted identity by the adoption's step; a plain member on
    /// the session its record names in place.
    ///
    /// RED: drop the restore of an owed seat
    /// (`ImportIdentityRecordRestoredOwedSeat`): the entry stays reserved.
    #[test]
    fn an_import_restores_each_record_by_its_names_facts() {
        let (mut authority, identities) =
            created_entries(&["owed", "pending", "archived", "removed"]);
        let (owed, pending, archived, removed) = (
            &identities[0],
            &identities[1],
            &identities[2],
            &identities[3],
        );
        let in_place = seat_for_adoption(&mut authority, "in-place", false);
        assert_eq!(
            adopt(
                &mut authority,
                &in_place,
                IdentityAdoptionSource::Worker,
                Some(Generation(0))
            ),
            (IdentityAdoptionVerdict::Adopted, None)
        );
        for identity in [owed, pending, archived, removed, &in_place] {
            recover_rowless(&mut authority, identity);
        }
        let plain = seat_for_adoption(&mut authority, "plain", false);
        let listed = seat_for_adoption(&mut authority, "listed", true);
        let session = SessionId::from("session-archived");
        // The plain member's record names the session it is bound to.
        let plain_session = authority
            .state()
            .member_session_bindings
            .get(&plain)
            .cloned()
            .expect("the plain member is bound to its session");
        for (identity, kind, adopted_from_roster, verdict) in [
            (
                &in_place,
                ImportedRecordKind::Present,
                false,
                IdentityImportVerdict::RestoredInPlace,
            ),
            (
                owed,
                ImportedRecordKind::Present,
                false,
                IdentityImportVerdict::RestoredOwedSeat,
            ),
            (
                pending,
                ImportedRecordKind::PendingPreparation,
                false,
                IdentityImportVerdict::RestoredPending,
            ),
            (
                archived,
                ImportedRecordKind::Archived,
                false,
                IdentityImportVerdict::RestoredArchived,
            ),
            (
                removed,
                ImportedRecordKind::Tombstone,
                false,
                IdentityImportVerdict::RestoredTombstone,
            ),
            (
                &listed,
                ImportedRecordKind::Present,
                true,
                IdentityImportVerdict::RestoredByAdoption,
            ),
            (
                &plain,
                ImportedRecordKind::Present,
                false,
                IdentityImportVerdict::RestoredInPlace,
            ),
        ] {
            assert_eq!(
                import_record(
                    &mut authority,
                    identity,
                    kind,
                    adopted_from_roster,
                    ImportedRowState::Absent,
                    Some(if *identity == plain {
                        &plain_session
                    } else {
                        &session
                    })
                ),
                verdict,
                "{identity:?}"
            );
        }
        let state = authority.state();
        for identity in [&in_place, owed, pending, archived, &listed, &plain] {
            assert_eq!(
                state.identity_entry_origins.get(identity),
                Some(&IdentityEntryOrigin::Created),
                "{identity:?}"
            );
            assert!(!state.identity_entry_unreadable.contains(identity));
            assert!(!state.identity_entry_rowless.contains(identity));
        }
        assert_eq!(
            state.identity_entry_unseated.get(owed),
            Some(&UnseatedEntryCause::SeatOwed)
        );
        assert_eq!(
            state.identity_entry_archived_sessions.get(owed),
            Some(&session),
            "the exported session is its revival record"
        );
        assert_eq!(
            state.identity_entry_unseated.get(pending),
            Some(&UnseatedEntryCause::PreparationPending)
        );
        assert_eq!(
            state.identity_entry_unseated.get(archived),
            Some(&UnseatedEntryCause::Archived)
        );
        assert!(state.identity_entry_tombstones.contains(removed));
        assert_eq!(state.identity_entry_origins.get(removed), None);
        assert_eq!(state.identity_entry_unseated.get(&in_place), None);
        assert!(state.identity_to_runtime.contains_key(&in_place));

        // A rowless entry's name a member holds now, under a removed name's
        // record: reported, and released to the member.
        let taken = seat_for_adoption(&mut authority, "taken", false);
        assert_eq!(
            adopt(
                &mut authority,
                &taken,
                IdentityAdoptionSource::Worker,
                Some(Generation(0))
            ),
            (IdentityAdoptionVerdict::Adopted, None)
        );
        recover_rowless(&mut authority, &taken);
        assert_eq!(
            import_record(
                &mut authority,
                &taken,
                ImportedRecordKind::Tombstone,
                false,
                ImportedRowState::Absent,
                None
            ),
            IdentityImportVerdict::NameTakenMeanwhile
        );
        let state = authority.state();
        assert_eq!(state.identity_entry_origins.get(&taken), None);
        assert!(!state.identity_entry_unreadable.contains(&taken));
        assert!(!state.identity_entry_rowless.contains(&taken));
        assert!(!state.identity_entry_tombstones.contains(&taken));
        assert!(state.identity_to_runtime.contains_key(&taken));
    }

    /// A name another holder keeps is reported and left as it is: another
    /// row of the name, a roster entry for a record that is no roster's
    /// adoption, a member under a removed name's record; the same row is
    /// unchanged. A changes hold and a purge the mob has not restarted
    /// since restore nothing.
    #[test]
    fn an_import_reports_a_name_another_holder_keeps_and_changes_nothing() {
        let mut authority = MobMachineAuthority::new();
        let listed = seat_for_adoption(&mut authority, "listed", true);
        let plain = seat_for_adoption(&mut authority, "plain", false);
        let before = authority.state().clone();
        for (identity, kind, row, verdict) in [
            (
                &listed,
                ImportedRecordKind::Present,
                ImportedRowState::Absent,
                IdentityImportVerdict::NameTakenMeanwhile,
            ),
            (
                &listed,
                ImportedRecordKind::Tombstone,
                ImportedRowState::Absent,
                IdentityImportVerdict::NameTakenMeanwhile,
            ),
            (
                &plain,
                ImportedRecordKind::Tombstone,
                ImportedRowState::Absent,
                IdentityImportVerdict::NameTakenMeanwhile,
            ),
            (
                &plain,
                ImportedRecordKind::Archived,
                ImportedRowState::Absent,
                IdentityImportVerdict::NameTakenMeanwhile,
            ),
            (
                &plain,
                ImportedRecordKind::Present,
                ImportedRowState::Other,
                IdentityImportVerdict::NameTakenMeanwhile,
            ),
            (
                &plain,
                ImportedRecordKind::Present,
                ImportedRowState::Same,
                IdentityImportVerdict::Unchanged,
            ),
        ] {
            assert_eq!(
                import_record(&mut authority, identity, kind, false, row, None),
                verdict,
                "{identity:?} {kind:?} {row:?}"
            );
        }
        let state = authority.state();
        assert_eq!(state.identity_entry_origins, before.identity_entry_origins);
        assert_eq!(
            state.identity_entry_tombstones,
            before.identity_entry_tombstones
        );
        hold_changes(&mut authority, true);
        assert_eq!(
            import_record(
                &mut authority,
                &plain,
                ImportedRecordKind::Present,
                false,
                ImportedRowState::Absent,
                None
            ),
            IdentityImportVerdict::ChangesHeld
        );
        assert_eq!(
            purge_rows(&mut authority, IdentityChangeReceiptKind::Absent, true),
            IdentityRowsPurgeVerdict::Purged
        );
        hold_changes(&mut authority, false);
        assert_eq!(
            import_record(
                &mut authority,
                &plain,
                ImportedRecordKind::Present,
                false,
                ImportedRowState::Absent,
                None
            ),
            IdentityImportVerdict::RowsPurged
        );
    }

    /// MobMachine decides a purge with nothing to purge: by the host
    /// operator, under held changes, a purge whose scan read no row answers
    /// `NothingToPurge` and changes nothing; with rows it goes on.
    ///
    /// RED: the verdict reads no row: the empty purge goes on, and every
    /// later change is refused.
    #[test]
    fn a_purge_whose_scan_read_no_row_has_nothing_to_purge() {
        let mut authority = MobMachineAuthority::new();
        hold_changes(&mut authority, true);
        let before = authority.state().clone();
        assert_eq!(
            purge_rows_present(
                &mut authority,
                IdentityChangeReceiptKind::Absent,
                true,
                false
            ),
            IdentityRowsPurgeVerdict::NothingToPurge
        );
        assert_eq!(authority.state(), &before, "nothing changes");
        assert_eq!(
            purge_rows_present(
                &mut authority,
                IdentityChangeReceiptKind::Absent,
                false,
                false
            ),
            IdentityRowsPurgeVerdict::NotHostOperator,
            "the host operator's refusal answers first"
        );
        assert_eq!(
            purge_rows_present(
                &mut authority,
                IdentityChangeReceiptKind::Absent,
                true,
                true
            ),
            IdentityRowsPurgeVerdict::Purged
        );
    }

    /// An import binds a plain member in place only when it is bound to the
    /// session the record names: a plain member on another session (a new
    /// worker an older build seated under the name, or the identity on a
    /// session the export does not name) is reported and left as it is.
    ///
    /// RED: the verdict reads no session: the member on another session is
    /// bound in place.
    #[test]
    fn an_import_binds_in_place_only_the_member_on_the_records_session() {
        let mut authority = MobMachineAuthority::new();
        let plain = seat_for_adoption(&mut authority, "plain", false);
        let bound = authority
            .state()
            .member_session_bindings
            .get(&plain)
            .cloned()
            .expect("the plain member is bound to its session");
        let before = authority.state().clone();
        let other = SessionId::from("session-other");
        for last_session in [Some(&other), None] {
            assert_eq!(
                import_record(
                    &mut authority,
                    &plain,
                    ImportedRecordKind::Present,
                    false,
                    ImportedRowState::Absent,
                    last_session
                ),
                IdentityImportVerdict::NameTakenMeanwhile,
                "{last_session:?}"
            );
        }
        assert_eq!(authority.state(), &before, "nothing changes");
        assert_eq!(
            import_record(
                &mut authority,
                &plain,
                ImportedRecordKind::Present,
                false,
                ImportedRowState::Absent,
                Some(&bound)
            ),
            IdentityImportVerdict::RestoredInPlace
        );
        assert_eq!(
            authority.state().identity_entry_origins.get(&plain),
            Some(&IdentityEntryOrigin::Created)
        );
    }

    /// A mob bound to `owner-session` through the bind input.
    fn bound_to_owner(destroy_on_owner_archive: bool, implicit: bool) -> MobMachineAuthority {
        let mut authority = MobMachineAuthority::new();
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::BindOwnerBridgeSession {
                bridge_session_id: SessionId("owner-session".to_string()),
                destroy_on_owner_archive,
                implicit_delegation_mob: implicit,
            },
        )
        .expect("the owner binding is accepted");
        authority
    }

    /// The host's keep of a mob past the archive of its owner session
    /// clears an owed owner-archive cleanup once, with its effect, and
    /// leaves the binding as bound: the mob stays indexed to its owner
    /// session and stays a mob destroyed with it by classification.
    #[test]
    fn clear_owner_archive_cleanup_clears_an_owed_cleanup_once() {
        let mut authority = bound_to_owner(true, false);
        let bound = authority.state().clone();
        assert!(!bound.owner_archive_cleanup_cleared);

        let cleared =
            MobMachineMutator::apply(&mut authority, MobMachineInput::ClearOwnerArchiveCleanup)
                .expect("the keep is taken");
        assert_eq!(
            cleared.effects(),
            [MobMachineEffect::OwnerArchiveCleanupCleared].as_slice(),
            "the keep emits its one effect"
        );
        assert!(authority.state().owner_archive_cleanup_cleared);
        assert_eq!(
            authority.state().owner_bridge_session_id,
            bound.owner_bridge_session_id,
            "the owner session stays bound"
        );
        assert!(
            authority.state().owner_bridge_destroy_on_archive,
            "the binding's cleanup policy stays as bound"
        );

        let kept = authority.state().clone();
        let again =
            MobMachineMutator::apply(&mut authority, MobMachineInput::ClearOwnerArchiveCleanup)
                .expect("a second keep is taken");
        assert!(again.effects().is_empty(), "and has nothing to clear");
        assert_eq!(authority.state(), &kept, "nothing changes");
    }

    /// The input is taken by `authority` and changes nothing.
    fn assert_nothing_to_clear(case: &str, authority: &mut MobMachineAuthority) {
        let before = authority.state().clone();
        let taken = MobMachineMutator::apply(authority, MobMachineInput::ClearOwnerArchiveCleanup)
            .unwrap_or_else(|error| panic!("{case}: the input is taken: {error}"));
        assert!(taken.effects().is_empty(), "{case}: no effect");
        assert_eq!(authority.state(), &before, "{case}: nothing changes");
    }

    /// A mob that owes no owner-archive cleanup takes the input without a
    /// change and without an effect: a mob with no owner, a mob whose owner
    /// binding owes no cleanup, and an implicit delegation mob, which ends
    /// with its delegation.
    #[test]
    fn clear_owner_archive_cleanup_changes_nothing_where_no_cleanup_is_to_clear() {
        assert_nothing_to_clear("no owner", &mut MobMachineAuthority::new());
        assert_nothing_to_clear("no cleanup owed", &mut bound_to_owner(false, false));
        assert_nothing_to_clear("implicit delegation mob", &mut bound_to_owner(true, true));
    }

    /// The wake verdict of `member` for content from the host: the verdict,
    /// its refusal and its attempt.
    fn host_wake_of(
        authority: &mut MobMachineAuthority,
        member: &SeatedMember,
    ) -> (
        MemberWakeVerdictKind,
        Option<MemberWakeRefusalKind>,
        Option<u64>,
    ) {
        let woken = MobMachineMutator::apply(
            authority,
            MobMachineInput::WakeMember {
                agent_identity: member.identity.clone(),
                cause: MemberWakeCause::Operator,
                observed_missing: false,
                input_class: PeerInputClass::Content,
                sender_waking: false,
            },
        )
        .expect("WakeMember is taken");
        woken
            .effects()
            .iter()
            .find_map(|effect| match effect {
                MobMachineEffect::MemberWakeClassified {
                    verdict,
                    refusal,
                    attempt,
                    ..
                } => Some((*verdict, *refusal, *attempt)),
                _ => None,
            })
            .expect("a wake verdict")
    }

    /// The effects of one wake of `member` for content, by `cause`
    /// Operator.
    fn wake_effects_of(
        authority: &mut MobMachineAuthority,
        member: &SeatedMember,
        observed_missing: bool,
        sender_waking: bool,
    ) -> Vec<MobMachineEffect> {
        MobMachineMutator::apply(
            authority,
            MobMachineInput::WakeMember {
                agent_identity: member.identity.clone(),
                cause: MemberWakeCause::Operator,
                observed_missing,
                input_class: PeerInputClass::Content,
                sender_waking,
            },
        )
        .expect("WakeMember is taken")
        .effects()
        .to_vec()
    }

    /// What a wake answered, in words a row can print and compare: every
    /// wake verdict it took (its verdict, its refusal kind and its attempt),
    /// and how many times it said, by the effect of its own, that the wake
    /// is refused because the member's operation owner ended. The effect is
    /// read by its name, so the row reads the same before and after the
    /// effect exists.
    fn wake_answer(effects: &[MobMachineEffect]) -> (Vec<String>, usize) {
        let verdicts = effects
            .iter()
            .filter_map(|effect| match effect {
                MobMachineEffect::MemberWakeClassified {
                    verdict,
                    refusal,
                    attempt,
                    ..
                } => Some(format!(
                    "{verdict:?} refusal {refusal:?} attempt {}",
                    if attempt.is_some() { "minted" } else { "none" }
                )),
                _ => None,
            })
            .collect();
        let owner_ended = effects
            .iter()
            .filter(|effect| {
                format!("{effect:?}").starts_with("MemberWakeRefusedOperationOwnerEnded")
            })
            .count();
        (verdicts, owner_ended)
    }

    /// The unmark aimed at `member` as it was seated: its incarnation and
    /// the session it was seated on.
    fn unmark_owner_ended(member: &SeatedMember) -> MobMachineInput {
        MobMachineInput::UnmarkMemberOperationOwnerEnded {
            agent_identity: member.identity.clone(),
            agent_runtime_id: member.runtime_id.clone(),
            fence_token: member.fence_token,
            session_id: Some(member.session_id.clone()),
        }
    }

    /// Moves a Running machine into `phase` by the mob's own verbs.
    fn enter_phase(authority: &mut MobMachineAuthority, phase: MobPhase) {
        match phase {
            MobPhase::Running => {}
            MobPhase::Stopped => {
                begin_completion_lifecycle_quiesce(
                    authority,
                    PlacedCompletionLifecycleIntentKind::Stop,
                );
                MobMachineMutator::apply(authority, MobMachineInput::Stop).expect("stop");
            }
            MobPhase::Completed => {
                begin_completion_lifecycle_quiesce(
                    authority,
                    PlacedCompletionLifecycleIntentKind::Complete,
                );
                MobMachineMutator::apply(authority, MobMachineInput::Complete).expect("complete");
            }
            other => panic!("{other:?} is not entered by these rows"),
        }
        assert_eq!(authority.state().lifecycle_phase, phase);
    }

    fn mark_owner_ended(member: &SeatedMember) -> MobMachineInput {
        MobMachineInput::MarkMemberOperationOwnerEnded {
            agent_identity: member.identity.clone(),
        }
    }

    /// The release aimed at `member` as it was seated: its incarnation and
    /// the session it was seated on.
    fn release_from_owner(
        member: &SeatedMember,
        conditioned: bool,
        closed_live_registration: bool,
        reports_to_owner: bool,
    ) -> MobMachineInput {
        MobMachineInput::ReleaseMemberOperationOwner {
            agent_identity: member.identity.clone(),
            conditioned,
            closed_live_registration,
            reports_to_owner,
            agent_runtime_id: member.runtime_id.clone(),
            fence_token: member.fence_token,
            session_id: member.session_id.clone(),
        }
    }

    /// The input is taken by `authority`, emits nothing and changes nothing.
    fn assert_no_change(case: &str, authority: &mut MobMachineAuthority, input: MobMachineInput) {
        let before = authority.state().clone();
        let taken = MobMachineMutator::apply(authority, input)
            .unwrap_or_else(|error| panic!("{case}: the input is taken: {error}"));
        assert!(taken.effects().is_empty(), "{case}: no effect");
        assert_eq!(authority.state(), &before, "{case}: nothing changes");
    }

    fn marked(authority: &MobMachineAuthority, member: &SeatedMember) -> bool {
        authority
            .state()
            .member_operation_owner_ended
            .contains(&member.identity)
    }

    fn released(authority: &MobMachineAuthority, member: &SeatedMember) -> bool {
        authority
            .state()
            .member_released_from_owner
            .contains(&member.identity)
    }

    /// A Dormant member whose operation owner ended is marked once, with
    /// the effect the shell journals, and nothing wakes it: the wake of
    /// content from the host is refused by an effect of its own, which
    /// says the member's operation owner ended. It takes no wake verdict,
    /// so no refusal kind stands for the mark; it opens no attempt and
    /// leaves the member Dormant. The host's ordinary release
    /// removes the mark and records the release, with its effect, although
    /// the member holds nothing live; made again it records nothing. The
    /// member is then woken like any Dormant member.
    #[test]
    fn a_member_whose_operation_owner_ended_is_not_woken_until_its_host_releases_it() {
        let (mut unmarked, control) = dormant_member_authority("control");
        let (verdict, refusal, attempt) = host_wake_of(&mut unmarked, &control);
        assert_eq!(
            (verdict, refusal, attempt.is_some()),
            (MemberWakeVerdictKind::Authorized, None, true),
            "a Dormant member that is not marked is woken"
        );

        let (mut authority, member) = dormant_member_authority("survivor");
        let marking = MobMachineMutator::apply(&mut authority, mark_owner_ended(&member))
            .expect("the end of the owner is taken");
        assert_eq!(
            marking.effects(),
            [MobMachineEffect::MemberOperationOwnerEndedMarked {
                agent_identity: member.identity.clone(),
            }]
            .as_slice(),
            "the mark emits its one effect"
        );
        assert!(marked(&authority, &member), "the member is marked");
        assert_no_change("a second mark", &mut authority, mark_owner_ended(&member));

        let (verdicts, owner_ended) =
            wake_answer(&wake_effects_of(&mut authority, &member, false, false));
        println!(
            "WAKE OF A MARKED DORMANT MEMBER | wake verdicts {verdicts:?} | said operation owner \
             ended {owner_ended} | open attempts {} | phase after {:?}",
            authority.state().member_wake_attempts.len(),
            authority
                .state()
                .member_materialization
                .get(&member.identity)
        );
        assert!(
            verdicts.is_empty(),
            "the wake takes no wake verdict, so no refusal kind stands for the mark"
        );
        assert_eq!(
            owner_ended, 1,
            "the wake is refused by the effect of its own"
        );
        assert!(
            authority.state().member_wake_attempts.is_empty(),
            "and opens no attempt"
        );
        assert_eq!(
            authority
                .state()
                .member_materialization
                .get(&member.identity),
            Some(&MemberMaterializationPhase::Dormant),
            "the member stays Dormant"
        );

        // A conditioned release that closed nothing records nothing.
        assert_no_change(
            "a conditioned release of a Dormant member",
            &mut authority,
            release_from_owner(&member, true, false, false),
        );
        let releasing = MobMachineMutator::apply(
            &mut authority,
            release_from_owner(&member, false, false, false),
        )
        .expect("the ordinary release is taken");
        assert_eq!(
            releasing.effects(),
            [MobMachineEffect::MemberReleasedFromOperationOwner {
                agent_identity: member.identity.clone(),
            }]
            .as_slice(),
            "the release emits its one effect"
        );
        assert!(!marked(&authority, &member), "the mark is gone");
        assert!(released(&authority, &member), "the release is on record");
        assert_no_change(
            "the same release made again",
            &mut authority,
            release_from_owner(&member, false, false, false),
        );
        let (verdict, refusal, attempt) = host_wake_of(&mut authority, &member);
        assert_eq!(
            (verdict, refusal, attempt.is_some()),
            (MemberWakeVerdictKind::Authorized, None, true),
            "the released member is woken"
        );
    }

    /// A release is durable in both orders. A member that reports to an
    /// owner and is released while that owner lives holds the release; when
    /// the owner ends afterwards it is not marked and is woken. A member
    /// that reports to no owner and is not marked records nothing. A
    /// conditioned release records only when it closed the registration.
    #[test]
    fn a_member_released_from_its_owner_is_not_marked_when_that_owner_ends() {
        let (mut authority, member) = dormant_member_authority("survivor");
        assert_no_change(
            "a release of a member that reports to no owner",
            &mut authority,
            release_from_owner(&member, false, false, false),
        );
        assert_no_change(
            "a conditioned release that closed nothing",
            &mut authority,
            release_from_owner(&member, true, false, true),
        );
        let releasing = MobMachineMutator::apply(
            &mut authority,
            release_from_owner(&member, true, true, true),
        )
        .expect("the conditioned release that closed the registration is taken");
        assert_eq!(
            releasing.effects(),
            [MobMachineEffect::MemberReleasedFromOperationOwner {
                agent_identity: member.identity.clone(),
            }]
            .as_slice(),
            "the release is recorded with no mark set"
        );
        assert_no_change(
            "the end of the owner after the release",
            &mut authority,
            mark_owner_ended(&member),
        );
        let (verdict, refusal, attempt) = host_wake_of(&mut authority, &member);
        assert_eq!(
            (verdict, refusal, attempt.is_some()),
            (MemberWakeVerdictKind::Authorized, None, true),
            "the member is woken although its former owner ended"
        );
    }

    /// An end that was not applied removes the mark, with its effect, and
    /// records no release: a later end marks the member again.
    #[test]
    fn an_owner_end_that_was_not_applied_removes_the_mark_and_records_no_release() {
        let (mut authority, member) = dormant_member_authority("survivor");
        let unmark = || unmark_owner_ended(&member);
        assert_no_change(
            "an unmark of a member that is not marked",
            &mut authority,
            unmark(),
        );
        MobMachineMutator::apply(&mut authority, mark_owner_ended(&member))
            .expect("the end of the owner is taken");
        let unmarking = MobMachineMutator::apply(&mut authority, unmark())
            .expect("the end that was not applied is taken");
        assert_eq!(
            unmarking.effects(),
            [MobMachineEffect::MemberOperationOwnerEndedUnmarked {
                agent_identity: member.identity.clone(),
            }]
            .as_slice(),
            "the unmark emits its one effect"
        );
        assert!(authority.state().member_operation_owner_ended.is_empty());
        assert!(
            authority.state().member_released_from_owner.is_empty(),
            "nothing is recorded as released"
        );
        let again = MobMachineMutator::apply(&mut authority, mark_owner_ended(&member))
            .expect("a later end of the owner is taken");
        assert_eq!(again.effects().len(), 1, "and marks the member again");
    }

    /// The replay follows journal order, before any member is seated: an
    /// end marks; a release removes that mark and is kept; an end replayed
    /// after the release marks nothing; an end that was not applied removes
    /// the mark of a member that holds no release.
    #[test]
    fn the_replay_of_the_operation_owner_records_follows_journal_order() {
        let member = AgentIdentity("survivor".to_string());
        let other = AgentIdentity("other".to_string());
        let ended = |identity: &AgentIdentity| MobMachineSignal::RecoverMemberOperationOwnerEnded {
            agent_identity: identity.clone(),
        };
        let mut authority = MobMachineAuthority::new();
        authority
            .apply_signal(ended(&member))
            .expect("a recorded end replays");
        assert!(
            authority
                .state()
                .member_operation_owner_ended
                .contains(&member)
        );
        authority
            .apply_signal(MobMachineSignal::RecoverMemberReleasedFromOperationOwner {
                agent_identity: member.clone(),
            })
            .expect("a recorded release replays");
        assert!(authority.state().member_operation_owner_ended.is_empty());
        assert!(
            authority
                .state()
                .member_released_from_owner
                .contains(&member)
        );
        authority
            .apply_signal(ended(&member))
            .expect("an end recorded after the release replays");
        assert!(
            authority.state().member_operation_owner_ended.is_empty(),
            "an end after the release marks nothing"
        );
        authority
            .apply_signal(ended(&other))
            .expect("an end of another member's owner replays");
        assert!(
            authority
                .state()
                .member_operation_owner_ended
                .contains(&other),
            "the release of one member does not cover another"
        );
        authority
            .apply_signal(MobMachineSignal::RecoverMemberOperationOwnerEndNotApplied {
                agent_identity: member.clone(),
            })
            .expect("a not-applied end of the released member replays");
        assert!(
            authority
                .state()
                .member_operation_owner_ended
                .contains(&other),
            "and removes nothing of the other member"
        );
        authority
            .apply_signal(MobMachineSignal::RecoverMemberOperationOwnerEndNotApplied {
                agent_identity: other.clone(),
            })
            .expect("the not-applied end of the other member replays");
        assert!(authority.state().member_operation_owner_ended.is_empty());
        assert!(
            authority
                .state()
                .member_released_from_owner
                .contains(&member),
            "the release stays on record"
        );
    }

    /// The recovery of a member's session binding is the one place every
    /// path that binds an existing member under its own session asks. For
    /// a marked member it authorizes no operation owner and says so; for a
    /// member that is not marked it authorizes one as before.
    #[test]
    fn the_recovery_of_a_marked_members_binding_authorizes_no_operation_owner() {
        let recover = |member: &SeatedMember| MobMachineSignal::RecoverMemberSessionBinding {
            agent_identity: member.identity.clone(),
            agent_runtime_id: member.runtime_id.clone(),
            bridge_session_id: member.session_id.clone(),
            replacing: Some(member.session_id.clone()),
        };
        let authorized = |effects: &[MobMachineEffect]| {
            effects.iter().any(|effect| {
                matches!(
                    effect,
                    MobMachineEffect::SessionProvisionOperationOwnerAuthorized { .. }
                )
            })
        };
        let ended = |effects: &[MobMachineEffect]| {
            effects.iter().any(|effect| {
                matches!(
                    effect,
                    MobMachineEffect::SessionProvisionOperationOwnerEnded { .. }
                )
            })
        };

        let (mut unmarked, control) = dormant_member_authority("control");
        let recovered = unmarked
            .apply_signal(recover(&control))
            .expect("the binding of a member that is not marked recovers");
        assert!(authorized(recovered.effects()) && !ended(recovered.effects()));

        let (mut authority, member) = dormant_member_authority("survivor");
        MobMachineMutator::apply(&mut authority, mark_owner_ended(&member))
            .expect("the end of the owner is taken");
        let recovered = authority
            .apply_signal(recover(&member))
            .expect("the binding of a marked member recovers");
        println!(
            "BINDING RECOVERY OF A MARKED MEMBER | operation owner authorized={} | said ended={}",
            authorized(recovered.effects()),
            ended(recovered.effects())
        );
        assert!(
            !authorized(recovered.effects()),
            "no operation owner is authorized for a marked member"
        );
        assert!(ended(recovered.effects()), "and the recovery says why");
    }

    /// Neither fact names a session, so a member moved to another session
    /// keeps both. A marked member moved to a new session stays marked,
    /// and its move authorizes no operation owner; a released member moved
    /// to a new session holds its release, so a later end marks nothing.
    #[test]
    fn a_member_moved_to_another_session_keeps_its_mark_and_its_release() {
        let moved = SessionId("moved-session".to_string());
        let replace = |member: &SeatedMember| MobMachineSignal::RecoverMemberSessionBinding {
            agent_identity: member.identity.clone(),
            agent_runtime_id: member.runtime_id.clone(),
            bridge_session_id: moved.clone(),
            replacing: Some(member.session_id.clone()),
        };
        let authorized = |effects: &[MobMachineEffect]| {
            effects.iter().any(|effect| {
                matches!(
                    effect,
                    MobMachineEffect::SessionProvisionOperationOwnerAuthorized { .. }
                )
            })
        };

        let (mut authority, member) = dormant_member_authority("survivor");
        MobMachineMutator::apply(&mut authority, mark_owner_ended(&member))
            .expect("the end of the owner is taken");
        let replaced = authority
            .apply_signal(replace(&member))
            .expect("the marked member's binding moves");
        assert!(
            !authorized(replaced.effects()),
            "the move of a marked member authorizes no operation owner"
        );
        assert_eq!(
            authority
                .state()
                .member_session_bindings
                .get(&member.identity),
            Some(&moved),
            "the member sits on the session it moved to"
        );
        assert!(marked(&authority, &member), "and is still marked there");
        let (verdicts, owner_ended) =
            wake_answer(&wake_effects_of(&mut authority, &member, false, false));
        println!(
            "WAKE OF A MARKED MEMBER ON THE SESSION IT MOVED TO | wake verdicts {verdicts:?} | \
             said operation owner ended {owner_ended}"
        );
        assert_eq!(
            (verdicts.len(), owner_ended),
            (0, 1),
            "the member is still not woken on the session it moved to"
        );

        let (mut authority, member) = dormant_member_authority("released");
        MobMachineMutator::apply(
            &mut authority,
            release_from_owner(&member, false, false, true),
        )
        .expect("the release is taken");
        let replaced = authority
            .apply_signal(replace(&member))
            .expect("the released member's binding moves");
        assert!(
            authorized(replaced.effects()),
            "the move of a released member authorizes its operation owner"
        );
        assert!(
            released(&authority, &member),
            "the release is still on record on the session it moved to"
        );
        assert_no_change(
            "the end of the owner after the move",
            &mut authority,
            mark_owner_ended(&member),
        );
    }

    /// A marked member ends, and a later member under its name starts
    /// unmarked: the end of the identity's life removes the mark and the
    /// release. The folded state, built from the records in journal order,
    /// equals the live one.
    #[test]
    fn a_marked_member_that_ends_leaves_no_fact_for_a_later_member_live_and_folded() {
        let (mut live, marked_member) = dormant_member_authority("survivor");
        MobMachineMutator::apply(&mut live, mark_owner_ended(&marked_member))
            .expect("the end of the owner is taken");
        let end_of_life = |identity: &AgentIdentity| MobMachineSignal::EndIdentityLife {
            agent_identity: identity.clone(),
        };
        live.apply_signal(end_of_life(&marked_member.identity))
            .expect("the end of the identity is taken");

        let mut folded = MobMachineAuthority::new();
        folded
            .apply_signal(MobMachineSignal::RecoverMemberOperationOwnerEnded {
                agent_identity: marked_member.identity.clone(),
            })
            .expect("the recorded end replays");
        folded
            .apply_signal(end_of_life(&marked_member.identity))
            .expect("the recorded end of the identity replays");

        let facts = |authority: &MobMachineAuthority| {
            (
                authority.state().member_operation_owner_ended.clone(),
                authority.state().member_released_from_owner.clone(),
            )
        };
        println!(
            "A MARKED MEMBER THAT ENDED | live facts {:?} | folded facts {:?}",
            facts(&live),
            facts(&folded)
        );
        assert_eq!(facts(&live), facts(&folded), "live and folded agree");
        assert!(
            live.state().member_operation_owner_ended.is_empty()
                && live.state().member_released_from_owner.is_empty(),
            "a later member under the name finds neither fact"
        );

        // The same for a release: it ends with the identity it was made for.
        let (mut live, released_member) = dormant_member_authority("released");
        MobMachineMutator::apply(
            &mut live,
            release_from_owner(&released_member, false, false, true),
        )
        .expect("the release is taken");
        live.apply_signal(end_of_life(&released_member.identity))
            .expect("the end of the identity is taken");
        assert!(
            live.state().member_released_from_owner.is_empty(),
            "a release does not outlive the identity it was made for"
        );
    }

    /// A Live member whose materialization is observed missing is not
    /// revived while it is marked: the verdict says its operation owner
    /// ended, no attempt is minted, nothing is counted as drift and the
    /// member stays Live. A member that is not marked is revived by the
    /// drift arm under a new attempt.
    #[test]
    fn a_marked_live_member_observed_missing_is_not_revived() {
        let observed_missing =
            |member: &SeatedMember| MobMachineSignal::ClassifyMemberLiveMaterialization {
                agent_identity: member.identity.clone(),
                observation: MemberLiveMaterializationObservationKind::DurableSnapshotPresent,
                reason: "observed missing".to_string(),
            };
        let verdict_of = |transition: &MobMachineTransition| {
            transition
                .effects()
                .iter()
                .find_map(|effect| match effect {
                    MobMachineEffect::MemberLiveMaterializationClassified {
                        verdict,
                        attempt,
                        ..
                    } => Some((*verdict, *attempt)),
                    _ => None,
                })
                .expect("a revival verdict")
        };

        let mut control_authority = MobMachineAuthority::new();
        let control = seat_live_member_with_endpoint(&mut control_authority, "control", 33);
        let revived = control_authority
            .apply_signal(observed_missing(&control))
            .expect("the drift arm takes a member that is not marked");
        let (verdict, attempt) = verdict_of(&revived);
        assert_eq!(
            (verdict, attempt.is_some()),
            (MemberRevivalVerdictKind::ReviveAuthorized, true),
            "a member that is not marked is revived"
        );

        let mut authority = MobMachineAuthority::new();
        let member = seat_live_member_with_endpoint(&mut authority, "survivor", 34);
        MobMachineMutator::apply(&mut authority, mark_owner_ended(&member))
            .expect("the end of the owner is taken");
        let drift_before = authority.state().member_materialization_drift_count;
        let classified = authority
            .apply_signal(observed_missing(&member))
            .expect("the observation of a marked member is taken");
        let revival_verdict = classified.effects().iter().any(|effect| {
            matches!(
                effect,
                MobMachineEffect::MemberLiveMaterializationClassified { .. }
            )
        });
        let said_ended = classified.effects().iter().any(|effect| {
            matches!(
                effect,
                MobMachineEffect::MemberLiveMaterializationOperationOwnerEnded {
                    agent_identity,
                    ..
                } if agent_identity == &member.identity
            )
        });
        println!(
            "MARKED LIVE MEMBER OBSERVED MISSING | said ended {said_ended} | \
             revival verdict {revival_verdict} | phase after {:?} | drift counted {}",
            authority
                .state()
                .member_materialization
                .get(&member.identity),
            authority.state().member_materialization_drift_count - drift_before
        );
        assert!(
            said_ended && !revival_verdict,
            "no revival is opened for a marked member, and no revival verdict is taken"
        );
        assert_eq!(
            authority
                .state()
                .member_materialization
                .get(&member.identity),
            Some(&MemberMaterializationPhase::Live),
            "the member's phase stays as it was"
        );
        assert_eq!(
            authority.state().member_materialization_drift_count,
            drift_before,
            "nothing is counted as drift"
        );
        assert!(
            !authority
                .state()
                .member_wake_attempts
                .contains_key(&member.identity),
            "no attempt is open"
        );
    }

    /// A wake refusal the last release already answers is answered before
    /// the mark: such a refusal passes, and the mark is answered when
    /// nothing else refuses, so the same sender's later try meets it. A
    /// marked member woken by a sender that is itself waking is refused as
    /// `SenderWaking`, which does not say the operation owner ended. A
    /// pending host preparation of a marked member is answered as before.
    /// The gate's last refusal, a member on a session with no residency
    /// phase, is never met by a marked member: MobMachine holds no such
    /// state (invariant `local_session_bound_member_is_live_or_wakeable`).
    #[test]
    fn a_released_wake_refusal_is_answered_before_the_mark() {
        let refused = |kind: &str| {
            (
                vec![format!("Refused refusal Some({kind}) attempt none")],
                0,
            )
        };

        let (mut authority, member) = dormant_member_authority("survivor");
        MobMachineMutator::apply(&mut authority, mark_owner_ended(&member))
            .expect("the end of the owner is taken");
        let by_a_waking_sender =
            wake_answer(&wake_effects_of(&mut authority, &member, false, true));
        let later_try = wake_answer(&wake_effects_of(&mut authority, &member, false, false));

        // A marked member on a session with no residency phase is not a
        // state MobMachine holds: the recovery of such a state is refused.
        let (seeded, phaseless) = dormant_member_authority("phaseless");
        let mut state = seeded.state().clone();
        state
            .member_operation_owner_ended
            .insert(phaseless.identity.clone());
        state.member_materialization.remove(&phaseless.identity);
        let with_no_phase = MobMachineAuthority::recover_from_state(state)
            .err()
            .map(|error| error.to_string())
            .unwrap_or_else(|| "recovered".to_string());

        let (seeded, held) = dormant_member_authority("held");
        let mut state = seeded.state().clone();
        state
            .member_operation_owner_ended
            .insert(held.identity.clone());
        state
            .member_host_preparation_causes
            .insert(held.identity.clone(), HostPreparationCause::FirstBootRow);
        let mut authority = MobMachineAuthority::recover_from_state(state)
            .expect("a marked member with a pending host preparation recovers");
        let with_host_preparation =
            wake_answer(&wake_effects_of(&mut authority, &held, false, false));

        println!(
            "A RELEASED REFUSAL AND THE MARK | by a waking sender {by_a_waking_sender:?} | the \
             later try {later_try:?} | with no phase {with_no_phase:?} | with a pending host \
             preparation {with_host_preparation:?}"
        );
        assert_eq!(
            by_a_waking_sender,
            refused("SenderWaking"),
            "a waking sender is told that it is waking"
        );
        assert_eq!(
            later_try,
            (Vec::new(), 1),
            "the sender's later try meets the mark"
        );
        assert!(
            with_no_phase.contains("local_session_bound_member_is_live_or_wakeable"),
            "a member on a session with no residency phase is refused by the invariant: \
             {with_no_phase}"
        );
        assert_eq!(
            with_host_preparation,
            refused("HostPreparationPending"),
            "a pending host preparation is answered before the mark"
        );
    }

    /// A marked member that MobMachine holds Live, and that nothing
    /// observed missing, is already live: a wake changes nothing about it
    /// and says nothing of its owner. Once it is observed missing, the wake
    /// is refused by the effect of its own, takes no wake verdict, opens no
    /// attempt and leaves the member's phase as it was.
    #[test]
    fn a_marked_live_member_is_already_live_until_it_is_observed_missing() {
        let mut authority = MobMachineAuthority::new();
        let member = seat_live_member_with_endpoint(&mut authority, "survivor", 35);
        MobMachineMutator::apply(&mut authority, mark_owner_ended(&member))
            .expect("the end of the owner is taken");
        let live = wake_answer(&wake_effects_of(&mut authority, &member, false, false));
        let observed_missing = wake_answer(&wake_effects_of(&mut authority, &member, true, false));
        println!(
            "WAKE OF A MARKED LIVE MEMBER | not observed missing {live:?} | observed missing \
             {observed_missing:?} | phase after {:?}",
            authority
                .state()
                .member_materialization
                .get(&member.identity)
        );
        assert_eq!(
            live,
            (vec!["AlreadyLive refusal None attempt none".to_string()], 0),
            "a marked member that is live stays live"
        );
        assert_eq!(
            observed_missing,
            (Vec::new(), 1),
            "observed missing, its wake is refused by the effect of its own"
        );
        assert_eq!(
            authority
                .state()
                .member_materialization
                .get(&member.identity),
            Some(&MemberMaterializationPhase::Live),
            "the member's phase stays as it was"
        );
        assert!(
            authority.state().member_wake_attempts.is_empty(),
            "no attempt is open"
        );
    }

    /// What the three operation owner inputs do to a Dormant member of a
    /// mob in `phase`, input by input: the effects each emits and the two
    /// facts after it.
    fn operation_owner_inputs_in(phase: MobPhase) -> Vec<String> {
        let (mut authority, member) = dormant_member_authority("survivor");
        enter_phase(&mut authority, phase);
        let inputs = [
            ("mark", mark_owner_ended(&member)),
            ("mark again", mark_owner_ended(&member)),
            ("unmark", unmark_owner_ended(&member)),
            ("unmark again", unmark_owner_ended(&member)),
            ("mark", mark_owner_ended(&member)),
            (
                "conditioned release that closed nothing",
                release_from_owner(&member, true, false, true),
            ),
            ("release", release_from_owner(&member, false, false, true)),
            (
                "release again",
                release_from_owner(&member, false, false, true),
            ),
            ("mark after the release", mark_owner_ended(&member)),
        ];
        inputs
            .into_iter()
            .map(|(label, input)| {
                let taken = MobMachineMutator::apply(&mut authority, input)
                    .unwrap_or_else(|error| panic!("{phase:?}: {label} is taken: {error}"));
                assert_eq!(
                    authority.state().lifecycle_phase,
                    phase,
                    "{label} keeps the phase"
                );
                format!(
                    "{label}: {:?} marked={} released={}",
                    taken.effects(),
                    marked(&authority, &member),
                    released(&authority, &member)
                )
            })
            .collect()
    }

    /// MobMachine takes a retire in a stopped mob and classifies a release
    /// in a stopped and in a completed one, so it takes the inputs for the
    /// facts those verbs cause there too: a mark, an unmark and a release
    /// change the two facts of a member of a stopped mob and of a completed
    /// mob exactly as they do in a running one, with the same effects, and
    /// the mob stays in its phase.
    #[test]
    fn the_operation_owner_inputs_are_taken_in_a_stopped_and_in_a_completed_mob() {
        let running = operation_owner_inputs_in(MobPhase::Running);
        assert!(
            running[0].contains("MemberOperationOwnerEndedMarked")
                && running[0].ends_with("marked=true released=false")
                && running[2].contains("MemberOperationOwnerEndedUnmarked")
                && running[2].ends_with("marked=false released=false")
                && running[6].contains("MemberReleasedFromOperationOwner")
                && running[6].ends_with("marked=false released=true")
                && running[8].ends_with("[] marked=false released=true"),
            "the running sequence marks, unmarks and releases: {running:?}"
        );
        for phase in [MobPhase::Stopped, MobPhase::Completed] {
            let taken = operation_owner_inputs_in(phase);
            println!(
                "OPERATION OWNER INPUTS IN A {phase:?} MOB | {}",
                taken.join(" | ")
            );
            assert_eq!(taken, running, "{phase:?}: as in a running mob");
        }
    }

    /// A member marked while its mob was stopped is not woken after the
    /// mob resumed: the wake is refused by the effect of its own. A member
    /// of the same mob that was not marked is woken.
    #[test]
    fn a_mark_made_in_a_stopped_mob_refuses_the_wake_after_the_resume() {
        let wake_after_resume = |mark: bool| {
            let (mut authority, member) = dormant_member_authority("survivor");
            enter_phase(&mut authority, MobPhase::Stopped);
            if mark {
                MobMachineMutator::apply(&mut authority, mark_owner_ended(&member))
                    .expect("the end of the owner is taken in the stopped mob");
            }
            let attempt = ResumeAttemptId("resume-after-the-mark".to_string());
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::BeginExplicitResume {
                    attempt: attempt.clone(),
                },
            )
            .expect("begin resume");
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::SettleExplicitResumePreparation { attempt },
            )
            .expect("preparation settled");
            MobMachineMutator::apply(&mut authority, MobMachineInput::Resume).expect("resume");
            assert_eq!(authority.state().lifecycle_phase, MobPhase::Running);
            wake_answer(&wake_effects_of(&mut authority, &member, false, false))
        };
        let unmarked = wake_after_resume(false);
        let marked = wake_after_resume(true);
        println!(
            "WAKE AFTER THE RESUME | not marked {unmarked:?} | marked in the stopped mob \
             {marked:?}"
        );
        assert_eq!(
            unmarked,
            (
                vec!["Authorized refusal None attempt minted".to_string()],
                0
            ),
            "a member that is not marked is woken after the resume"
        );
        assert_eq!(
            marked,
            (Vec::new(), 1),
            "the mark made in the stopped mob refuses the wake after the resume"
        );
    }

    /// What the explicit resume's member authorization answers for one
    /// member of a mob that was stopped and is resumed: a member seated
    /// Live or left Dormant by a replay, marked in the stopped mob or not
    /// (and released by its host after the mark or not), owing a host
    /// preparation or not, authorized after the durable Resume or while
    /// the mob is still Stopped. In words a row can print and compare:
    /// whether the input is taken, how many times the answer says, by the
    /// effect of its own, that the member's operation owner ended (read by
    /// its name, so the row reads the same before and after the effect
    /// exists), whether it answers the member held, the member's phase
    /// after it, the wake attempts open and whether resume work is
    /// recorded for the member.
    fn explicit_resume_answer(
        live: bool,
        mark: bool,
        release_after_the_mark: bool,
        host_preparation_owed: bool,
        while_stopped: bool,
    ) -> String {
        let (mut authority, member) = if live {
            let mut authority = MobMachineAuthority::new();
            let member = seat_live_member_with_endpoint(&mut authority, "survivor", 37);
            (authority, member)
        } else {
            dormant_member_authority("survivor")
        };
        enter_phase(&mut authority, MobPhase::Stopped);
        if mark {
            MobMachineMutator::apply(&mut authority, mark_owner_ended(&member))
                .expect("the end of the owner is taken in the stopped mob");
        }
        if release_after_the_mark {
            MobMachineMutator::apply(
                &mut authority,
                release_from_owner(&member, false, false, true),
            )
            .expect("the host's release is taken in the stopped mob");
        }
        if host_preparation_owed {
            let mut state = authority.state().clone();
            state
                .member_host_preparation_causes
                .insert(member.identity.clone(), HostPreparationCause::FirstBootRow);
            authority = MobMachineAuthority::recover_from_state(state)
                .expect("a member owing its host preparation recovers");
        }
        let attempt = ResumeAttemptId("resume-of-a-marked-member".to_string());
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::BeginExplicitResume {
                attempt: attempt.clone(),
            },
        )
        .expect("begin resume");
        if !while_stopped {
            commit_explicit_resume(&mut authority, &attempt);
        }
        explicit_resume_answer_of(&mut authority, &member, attempt)
    }

    /// The binding the explicit resume names for `member`: its current
    /// incarnation, fence and session, under the current definition.
    fn resume_member_binding(
        authority: &MobMachineAuthority,
        member: &SeatedMember,
    ) -> ResumeMemberBinding {
        let state = authority.state();
        ResumeMemberBinding {
            agent_runtime_id: member.runtime_id.clone(),
            fence_token: *state
                .identity_runtime_fence_tokens
                .get(&member.identity)
                .expect("fence"),
            session_id: state
                .member_session_bindings
                .get(&member.identity)
                .expect("session binding")
                .clone(),
            definition_epoch: state.definition_epoch,
        }
    }

    /// Applies the member authorization of the resume `attempt` for
    /// `member` and says what it answered, in the words of
    /// `explicit_resume_answer`.
    fn explicit_resume_answer_of(
        authority: &mut MobMachineAuthority,
        member: &SeatedMember,
        attempt: ResumeAttemptId,
    ) -> String {
        let binding = resume_member_binding(authority, member);
        let answered = MobMachineMutator::apply(
            authority,
            MobMachineInput::AuthorizeExplicitResumeMember {
                attempt,
                agent_identity: member.identity.clone(),
                binding,
            },
        );
        let answer = match &answered {
            Err(_) => "not taken".to_string(),
            Ok(taken) => format!(
                "taken owner_ended={} held={}",
                taken
                    .effects()
                    .iter()
                    .filter(|effect| {
                        format!("{effect:?}").starts_with("ExplicitResumeMemberOperationOwnerEnded")
                    })
                    .count(),
                taken.effects().iter().any(|effect| matches!(
                    effect,
                    MobMachineEffect::ExplicitResumeMemberHeld { .. }
                ))
            ),
        };
        let state = authority.state();
        format!(
            "{answer} phase={:?} attempts={} work={} mob={:?}",
            state.member_materialization.get(&member.identity),
            state.member_wake_attempts.len(),
            state
                .explicit_resume_member_work
                .contains_key(&member.identity),
            state.lifecycle_phase
        )
    }

    /// The explicit resume does not rebuild a member marked as one whose
    /// operation owner ended: its member authorization, for a Dormant
    /// member and for a Live one, is taken, says by an effect of its own
    /// that the member's operation owner ended, opens no wake attempt,
    /// records no resume work and leaves the member's phase as it was. A
    /// member that is not marked, and one its host released after the
    /// mark, is authorized as before: the resume opens its wake attempt.
    /// A marked member that owes a host preparation is answered held, as
    /// any member that owes one is: the held answer comes first.
    #[test]
    fn the_explicit_resume_does_not_rebuild_a_member_whose_operation_owner_ended() {
        let answers: Vec<(&str, String)> = [
            ("dormant", false, false, false, false),
            ("dormant marked", false, true, false, false),
            ("dormant marked and released", false, true, true, false),
            (
                "dormant marked owing a preparation",
                false,
                true,
                false,
                true,
            ),
            ("live", true, false, false, false),
            ("live marked", true, true, false, false),
            ("live marked and released", true, true, true, false),
            ("live marked owing a preparation", true, true, false, true),
        ]
        .into_iter()
        .map(|(label, live, mark, release, owed)| {
            (
                label,
                explicit_resume_answer(live, mark, release, owed, false),
            )
        })
        .collect();
        println!(
            "EXPLICIT RESUME OF A MARKED MEMBER | {}",
            answers
                .iter()
                .map(|(label, answer)| format!("{label}: {answer}"))
                .collect::<Vec<_>>()
                .join(" | ")
        );
        let authorized =
            "taken owner_ended=0 held=false phase=Some(Waking) attempts=1 work=true mob=Running";
        let refused = |phase: &str| {
            format!(
                "taken owner_ended=1 held=false phase=Some({phase}) attempts=0 work=false \
                 mob=Running"
            )
        };
        let held = |phase: &str| {
            format!(
                "taken owner_ended=0 held=true phase=Some({phase}) attempts=0 work=false \
                 mob=Running"
            )
        };
        let expected = [
            authorized.to_string(),
            refused("Dormant"),
            authorized.to_string(),
            held("Dormant"),
            authorized.to_string(),
            refused("Live"),
            authorized.to_string(),
            held("Live"),
        ];
        for ((label, answer), expected) in answers.iter().zip(expected) {
            assert_eq!(answer, &expected, "{label}");
        }
    }

    /// While the mob is still Stopped (the explicit resume selects and
    /// prepares its members before the durable Resume), the member
    /// authorization answers a marked member there too, by the same effect
    /// and with no change, so the preparation never acts on it. It answers
    /// no member that is not marked and owes nothing there, as before.
    #[test]
    fn the_explicit_resume_answers_a_marked_member_while_the_mob_is_stopped() {
        let answers: Vec<(&str, String)> = [
            ("dormant", false, false, false),
            ("dormant marked", false, true, false),
            ("live", true, false, false),
            ("live marked", true, true, false),
            ("live marked owing a preparation", true, true, true),
        ]
        .into_iter()
        .map(|(label, live, mark, owed)| {
            (label, explicit_resume_answer(live, mark, false, owed, true))
        })
        .collect();
        println!(
            "EXPLICIT RESUME OF A MARKED MEMBER WHILE STOPPED | {}",
            answers
                .iter()
                .map(|(label, answer)| format!("{label}: {answer}"))
                .collect::<Vec<_>>()
                .join(" | ")
        );
        let not_taken = |phase: &str| {
            format!("not taken phase=Some({phase}) attempts=0 work=false mob=Stopped")
        };
        let refused = |phase: &str| {
            format!(
                "taken owner_ended=1 held=false phase=Some({phase}) attempts=0 work=false \
                 mob=Stopped"
            )
        };
        let expected = [
            not_taken("Dormant"),
            refused("Dormant"),
            not_taken("Live"),
            refused("Live"),
            "taken owner_ended=0 held=true phase=Some(Live) attempts=0 work=false mob=Stopped"
                .to_string(),
        ];
        for ((label, answer), expected) in answers.iter().zip(expected) {
            assert_eq!(answer, &expected, "{label}");
        }
    }

    /// What the explicit resume's member authorization answers for a
    /// member that is Waking when it asks: the mob was stopped and is
    /// resumed, a wake of the member opened its attempt, and only then the
    /// member is marked (and released by its host after the mark, or owing
    /// a host preparation, or neither). In the words of
    /// `explicit_resume_answer`, with whether the wake's own attempt is
    /// still the member's open attempt.
    fn explicit_resume_answer_for_a_waking_member(
        mark: bool,
        release_after_the_mark: bool,
        host_preparation_owed: bool,
    ) -> String {
        let (mut authority, member) = dormant_member_authority("survivor");
        enter_phase(&mut authority, MobPhase::Stopped);
        let attempt = ResumeAttemptId("resume-of-a-member-marked-while-waking".to_string());
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::BeginExplicitResume {
                attempt: attempt.clone(),
            },
        )
        .expect("begin resume");
        commit_explicit_resume(&mut authority, &attempt);
        let wake_attempt = open_wake_attempt(&mut authority, &member.identity);
        assert_eq!(
            authority
                .state()
                .member_materialization
                .get(&member.identity),
            Some(&MemberMaterializationPhase::Waking),
            "the wake opened before the mark leaves the member Waking"
        );
        if mark {
            MobMachineMutator::apply(&mut authority, mark_owner_ended(&member))
                .expect("the end of the owner is taken while the member is waking");
            assert!(marked(&authority, &member), "a Waking member is marked");
        }
        if release_after_the_mark {
            MobMachineMutator::apply(
                &mut authority,
                release_from_owner(&member, false, false, true),
            )
            .expect("the host's release is taken while the member is waking");
        }
        if host_preparation_owed {
            let mut state = authority.state().clone();
            state
                .member_host_preparation_causes
                .insert(member.identity.clone(), HostPreparationCause::FirstBootRow);
            authority = MobMachineAuthority::recover_from_state(state)
                .expect("a Waking member owing its host preparation recovers");
        }
        let answer = explicit_resume_answer_of(&mut authority, &member, attempt);
        format!(
            "{answer} open_attempt_kept={}",
            authority.state().member_wake_attempts.get(&member.identity) == Some(&wake_attempt)
        )
    }

    /// The explicit resume does not take over a member that was marked
    /// while it was Waking: a wake opened its attempt, then the member's
    /// operation owner ended, then the resume asks. The authorization is
    /// taken, says by the effect of its own that the member's operation
    /// owner ended, records no resume work, and leaves the member Waking
    /// under the wake's own attempt, untouched: that attempt was opened
    /// before the mark and ends by itself. A Waking member that is not
    /// marked, and one its host released after the mark, is joined as
    /// before (resume work recorded under the open attempt). A marked
    /// Waking member that owes a host preparation is answered held: the
    /// held answer comes first.
    #[test]
    fn the_explicit_resume_answers_a_member_marked_while_waking() {
        let answers: Vec<(&str, String)> = [
            ("waking", false, false, false),
            ("waking marked", true, false, false),
            ("waking marked and released", true, true, false),
            ("waking marked owing a preparation", true, false, true),
        ]
        .into_iter()
        .map(|(label, mark, release, owed)| {
            (
                label,
                explicit_resume_answer_for_a_waking_member(mark, release, owed),
            )
        })
        .collect();
        println!(
            "EXPLICIT RESUME OF A MEMBER MARKED WHILE WAKING | {}",
            answers
                .iter()
                .map(|(label, answer)| format!("{label}: {answer}"))
                .collect::<Vec<_>>()
                .join(" | ")
        );
        let joined = "taken owner_ended=0 held=false phase=Some(Waking) attempts=1 work=true \
                      mob=Running open_attempt_kept=true";
        let expected = [
            joined,
            "taken owner_ended=1 held=false phase=Some(Waking) attempts=1 work=false mob=Running \
             open_attempt_kept=true",
            joined,
            "taken owner_ended=0 held=true phase=Some(Waking) attempts=1 work=false mob=Running \
             open_attempt_kept=true",
        ];
        for ((label, answer), expected) in answers.iter().zip(expected) {
            assert_eq!(answer, expected, "{label}");
        }
    }

    /// Stops the mob, marks `member` in the stopped mob when `mark`, and
    /// begins an explicit resume: with its durable Resume applied, or while
    /// the mob is still Stopped. Returns the open resume attempt.
    fn stop_and_begin_resume(
        authority: &mut MobMachineAuthority,
        member: &SeatedMember,
        mark: bool,
        while_stopped: bool,
    ) -> ResumeAttemptId {
        enter_phase(authority, MobPhase::Stopped);
        if mark {
            MobMachineMutator::apply(authority, mark_owner_ended(member))
                .expect("the end of the owner is taken in the stopped mob");
        }
        let attempt = ResumeAttemptId(format!("resume-that-finds-{}", member.identity.0));
        MobMachineMutator::apply(
            authority,
            MobMachineInput::BeginExplicitResume {
                attempt: attempt.clone(),
            },
        )
        .expect("begin resume");
        if !while_stopped {
            commit_explicit_resume(authority, &attempt);
        }
        attempt
    }

    /// The explicit resume's record of a member it found without a live
    /// session, under `attempt` and with `binding`.
    fn record_found_without_a_session(
        attempt: &ResumeAttemptId,
        identity: &AgentIdentity,
        binding: ResumeMemberBinding,
    ) -> MobMachineInput {
        MobMachineInput::RecordExplicitResumeMemberOperationOwnerEndedDormant {
            attempt: attempt.clone(),
            agent_identity: identity.clone(),
            binding,
        }
    }

    /// What MobMachine holds for `member`, in words a row can print and
    /// compare: its phase, whether its registration's epoch is recorded,
    /// how many of the three startup sets hold its incarnation, whether it
    /// is marked and released, the wake attempts open, whether resume work
    /// is recorded for it, and the mob's phase.
    fn held_member_facts(authority: &MobMachineAuthority, member: &SeatedMember) -> String {
        let state = authority.state();
        let startup = [
            &state.member_startup_binding_requested,
            &state.member_startup_runtime_ready,
            &state.member_startup_ready,
        ]
        .into_iter()
        .filter(|set| set.contains(&member.runtime_id))
        .count();
        format!(
            "phase={:?} epoch={} startup={startup} marked={} released={} attempts={} work={} \
             mob={:?}",
            state.member_materialization.get(&member.identity),
            state
                .member_materialization_epoch
                .contains_key(&member.identity),
            marked(authority, member),
            released(authority, member),
            state.member_wake_attempts.len(),
            state
                .explicit_resume_member_work
                .contains_key(&member.identity),
            state.lifecycle_phase
        )
    }

    /// What `input` did to `authority`, in words a row can print and
    /// compare: not taken, or taken with the number of its effects and
    /// whether anything changed.
    fn outcome_in_words(authority: &mut MobMachineAuthority, input: MobMachineInput) -> String {
        let before = authority.state().clone();
        match MobMachineMutator::apply(authority, input) {
            Err(_) => "not taken".to_string(),
            Ok(taken) => format!(
                "taken effects={} changed={}",
                taken.effects().len(),
                authority.state() != &before
            ),
        }
    }

    /// The release verdict of `member`, unscoped, as printed.
    fn release_verdict_in_words(
        authority: &mut MobMachineAuthority,
        member: &SeatedMember,
    ) -> String {
        MobMachineMutator::apply(
            authority,
            MobMachineInput::ClassifyMemberRelease {
                agent_identity: member.identity.clone(),
                scope_agent_runtime_id: None,
                scope_fence_token: None,
                scope_session_id: None,
                has_dependents_for_edit: false,
            },
        )
        .expect("the release verdict answers")
        .effects()
        .iter()
        .find_map(|effect| match effect {
            MobMachineEffect::MemberReleaseClassified { verdict, .. } => {
                Some(format!("{verdict:?}"))
            }
            _ => None,
        })
        .unwrap_or_else(|| "no verdict".to_string())
    }

    /// The explicit resume found a member marked as one whose operation
    /// owner ended, Live by MobMachine, without a live session: its record
    /// leaves the member Dormant, its registration's epoch and startup
    /// entries gone, still marked and not released, with no wake attempt
    /// and no resume work, and answers by the one effect that says the
    /// member's operation owner ended. In a running mob (after the durable
    /// Resume) and while the mob is still Stopped. The record made again
    /// changes nothing, and the host's release then lifts the hold of the
    /// recorded member as it lifts any other.
    #[test]
    fn a_marked_live_member_the_resume_found_without_a_session_is_recorded_dormant_and_stays_held()
    {
        let mut found: Vec<String> = Vec::new();
        let mut expected: Vec<String> = Vec::new();
        for while_stopped in [false, true] {
            let mob = if while_stopped { "Stopped" } else { "Running" };
            let mut authority = MobMachineAuthority::new();
            let member = seat_live_member_with_endpoint(&mut authority, "survivor", 43);
            authority
                .apply_signal(MobMachineSignal::ObserveRuntimeReady {
                    agent_runtime_id: member.runtime_id.clone(),
                    fence_token: member.fence_token,
                    runtime_epoch_id: Some(RuntimeEpochId("survivor-epoch".to_string())),
                })
                .expect("the routed binding records the registration's epoch");
            let attempt = stop_and_begin_resume(&mut authority, &member, true, while_stopped);
            let before = held_member_facts(&authority, &member);
            let authorized = explicit_resume_answer_of(&mut authority, &member, attempt.clone());
            let record = |authority: &MobMachineAuthority| {
                record_found_without_a_session(
                    &attempt,
                    &member.identity,
                    resume_member_binding(authority, &member),
                )
            };
            let input = record(&authority);
            let recorded = match MobMachineMutator::apply(&mut authority, input) {
                Ok(taken) => format!(
                    "effects={} says the owner ended={}",
                    taken.effects().len(),
                    taken.effects().iter().any(|effect| matches!(
                        effect,
                        MobMachineEffect::ExplicitResumeMemberOperationOwnerEnded { agent_identity }
                            if agent_identity == &member.identity
                    ))
                ),
                Err(_) => "not taken".to_string(),
            };
            let after = held_member_facts(&authority, &member);
            let input = record(&authority);
            let again = outcome_in_words(&mut authority, input);
            let release = outcome_in_words(
                &mut authority,
                release_from_owner(&member, false, false, true),
            );
            found.push(format!(
                "{mob} | before: {before} | the authorization: {authorized} | the record: \
                 {recorded} | after: {after} | the record again: {again} | the host's release: \
                 {release} marked={} released={}",
                marked(&authority, &member),
                released(&authority, &member)
            ));
            let held = |phase: &str, epoch: bool, startup: u8| {
                format!(
                    "phase=Some({phase}) epoch={epoch} startup={startup} marked=true \
                     released=false attempts=0 work=false mob={mob}"
                )
            };
            expected.push(format!(
                "{mob} | before: {} | the authorization: taken owner_ended=1 held=false \
                 phase=Some(Live) attempts=0 work=false mob={mob} | the record: effects=1 says \
                 the owner ended=true | after: {} | the record again: taken effects=0 \
                 changed=false | the host's release: taken effects=1 changed=true marked=false \
                 released=true",
                held("Live", true, 1),
                held("Dormant", false, 0)
            ));
        }
        for line in &found {
            println!("RECORD OF A MARKED LIVE MEMBER FOUND WITHOUT A SESSION | {line}");
        }
        assert_eq!(
            found, expected,
            "in a running and in a stopped mob the record leaves the member Dormant, marked and \
             not released, answers by the one effect, changes nothing when made again, and the \
             host's release then lifts the hold"
        );
    }

    /// Every other state takes the record and changes nothing, in a
    /// running mob and while the mob is still Stopped: a resume attempt
    /// that is not the open one, a cancelled resume, a member that is not
    /// marked, one its host released after the mark, one that owes a host
    /// preparation, a Dormant member, a binding that names another
    /// definition, incarnation, fence or session, and a name no member is
    /// seated under. In the running mob also a member the resume reserved
    /// before it was marked: it is Waking and resume work is recorded for
    /// it. A placed member has no row here: the rows of the definition
    /// hold that alternative.
    #[test]
    fn the_record_of_a_member_found_without_a_session_changes_nothing_in_any_other_state() {
        let mut found: Vec<String> = Vec::new();
        let mut expected: Vec<String> = Vec::new();
        for while_stopped in [false, true] {
            let mob = if while_stopped { "Stopped" } else { "Running" };
            let live = |mark: bool| {
                let mut authority = MobMachineAuthority::new();
                let member = seat_live_member_with_endpoint(&mut authority, "survivor", 43);
                let attempt = stop_and_begin_resume(&mut authority, &member, mark, while_stopped);
                (authority, member, attempt)
            };
            let own = |authority: &MobMachineAuthority,
                       member: &SeatedMember,
                       attempt: &ResumeAttemptId| {
                record_found_without_a_session(
                    attempt,
                    &member.identity,
                    resume_member_binding(authority, member),
                )
            };
            let mut no_change = |case: &'static str,
                                 authority: &mut MobMachineAuthority,
                                 input: MobMachineInput| {
                found.push(format!(
                    "{mob}: {case}: {}",
                    outcome_in_words(authority, input)
                ));
                expected.push(format!("{mob}: {case}: taken effects=0 changed=false"));
            };

            let (mut authority, member, _attempt) = live(true);
            let input = own(
                &authority,
                &member,
                &ResumeAttemptId("another-attempt".to_string()),
            );
            no_change("another resume attempt", &mut authority, input);

            let (mut authority, member, attempt) = live(true);
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::CancelExplicitResume {
                    attempt: attempt.clone(),
                },
            )
            .expect("the resume is cancelled");
            let input = own(&authority, &member, &attempt);
            no_change("a cancelled resume", &mut authority, input);

            let (mut authority, member, attempt) = live(false);
            let input = own(&authority, &member, &attempt);
            no_change("a member that is not marked", &mut authority, input);

            let (mut authority, member, attempt) = live(true);
            MobMachineMutator::apply(
                &mut authority,
                release_from_owner(&member, false, false, true),
            )
            .expect("the host's release is taken");
            let input = own(&authority, &member, &attempt);
            no_change(
                "a member its host released after the mark",
                &mut authority,
                input,
            );

            let (authority, member, attempt) = live(true);
            let mut state = authority.state().clone();
            state
                .member_host_preparation_causes
                .insert(member.identity.clone(), HostPreparationCause::FirstBootRow);
            let mut authority = MobMachineAuthority::recover_from_state(state)
                .expect("a marked member owing its host preparation recovers");
            let input = own(&authority, &member, &attempt);
            no_change(
                "a member that owes a host preparation",
                &mut authority,
                input,
            );

            let (mut authority, member) = dormant_member_authority("survivor");
            let attempt = stop_and_begin_resume(&mut authority, &member, true, while_stopped);
            let input = own(&authority, &member, &attempt);
            no_change("a Dormant member", &mut authority, input);

            for case in [
                "another definition",
                "another incarnation",
                "another fence",
                "another session",
            ] {
                let (mut authority, member, attempt) = live(true);
                let mut binding = resume_member_binding(&authority, &member);
                match case {
                    "another definition" => binding.definition_epoch += 1,
                    "another incarnation" => {
                        binding.agent_runtime_id = AgentRuntimeId::from("survivor:9");
                    }
                    "another fence" => {
                        binding.fence_token = FenceToken(binding.fence_token.0 + 1);
                    }
                    _ => binding.session_id = SessionId::from("another-session"),
                }
                let input = record_found_without_a_session(&attempt, &member.identity, binding);
                no_change(case, &mut authority, input);
            }

            let (mut authority, member, attempt) = live(true);
            let input = record_found_without_a_session(
                &attempt,
                &AgentIdentity::from("nobody"),
                resume_member_binding(&authority, &member),
            );
            no_change("a name no member is seated under", &mut authority, input);

            if !while_stopped {
                let (mut authority, member, attempt) = live(false);
                let reserved = explicit_resume_answer_of(&mut authority, &member, attempt.clone());
                assert_eq!(
                    reserved,
                    "taken owner_ended=0 held=false phase=Some(Waking) attempts=1 work=true \
                     mob=Running",
                    "the resume reserves the member before it is marked"
                );
                MobMachineMutator::apply(&mut authority, mark_owner_ended(&member))
                    .expect("the end of the owner is taken while the member is waking");
                let input = own(&authority, &member, &attempt);
                no_change(
                    "a member reserved before it was marked",
                    &mut authority,
                    input,
                );
            }
        }
        println!("RECORD THAT CHANGES NOTHING | {}", found.join(" | "));
        assert_eq!(
            found, expected,
            "every case is taken, emits nothing and changes nothing, in a running and in a \
             stopped mob"
        );
    }

    /// A marked Live member wired to a placed member is recorded like any
    /// other. Before the record the release verdict pins it (a live
    /// registration of a member wired to a placed member is not released);
    /// the record asks nothing of the wiring and leaves the member Dormant,
    /// marked and not released, and the wiring as it was. The verdict then
    /// says nothing is materialized. A marked Live member wired to nobody
    /// is the contrast: the same record, and the verdict before it is not
    /// the pin.
    #[test]
    fn a_marked_live_member_wired_to_a_placed_member_is_recorded_dormant_like_any_other() {
        let recorded = |wired_to_a_placed_member: bool| {
            let (mut authority, _host, _external) = placed_member_with_external_edge();
            let placed = AgentIdentity::from("placed-ext-worker");
            let member = seat_live_member_with_endpoint(&mut authority, "survivor", 43);
            let edge = WiringEdge::new(member.identity.clone(), placed.clone());
            if wired_to_a_placed_member {
                authority
                    .apply_signal(MobMachineSignal::RecoverRosterWiring { edge: edge.clone() })
                    .expect("the edge to the placed member is recovered");
            }
            let attempt = stop_and_begin_resume(&mut authority, &member, true, false);
            let placed_peer = authority.state().member_placement.contains_key(&placed);
            let verdict_before = release_verdict_in_words(&mut authority, &member);
            let record = record_found_without_a_session(
                &attempt,
                &member.identity,
                resume_member_binding(&authority, &member),
            );
            let effects = MobMachineMutator::apply(&mut authority, record)
                .expect("the record is taken")
                .effects()
                .len();
            let after = held_member_facts(&authority, &member);
            let edge_kept = authority.state().wiring_edges.contains(&edge);
            let verdict_after = release_verdict_in_words(&mut authority, &member);
            format!(
                "the peer placed={placed_peer} | the verdict before: {verdict_before} | effects \
                 {effects} | after: {after} | the edge held={edge_kept} | the verdict after: \
                 {verdict_after}"
            )
        };
        let wired = recorded(true);
        let unwired = recorded(false);
        println!(
            "RECORD OF A MARKED LIVE MEMBER WIRED TO A PLACED MEMBER | wired: {wired} | not \
             wired: {unwired}"
        );
        let after = "phase=Some(Dormant) epoch=false startup=0 marked=true released=false \
                     attempts=0 work=false mob=Running";
        assert_eq!(
            wired,
            format!(
                "the peer placed=true | the verdict before: PinnedByPlacedPeer | effects 1 | \
                 after: {after} | the edge held=true | the verdict after: NothingMaterialized"
            ),
            "a member wired to a placed member is recorded Dormant and keeps its wiring"
        );
        assert!(
            unwired.starts_with("the peer placed=true | the verdict before: ")
                && !unwired.contains("PinnedByPlacedPeer")
                && unwired.ends_with(&format!(
                    "| effects 1 | after: {after} | the edge held=false | the verdict after: \
                     NothingMaterialized"
                )),
            "the contrast: the same record for a member wired to nobody: {unwired}"
        );
    }

    /// A pin of what the mark does not do: it refuses what is opened after
    /// it, and an attempt in flight ends by itself. A wake that opened its
    /// attempt before the member was marked runs to its end: the wake's
    /// own steps close it, and the member is Live and marked. The same
    /// member marked before the wake is refused by the mark's own effect:
    /// no attempt is opened and the member stays Dormant.
    #[test]
    fn a_wake_opened_before_the_mark_runs_to_its_end() {
        let wake = |mark_first: bool| {
            let (mut authority, member) = dormant_member_authority("survivor");
            if mark_first {
                MobMachineMutator::apply(&mut authority, mark_owner_ended(&member))
                    .expect("the end of the owner is taken");
            }
            let answer = wake_answer(&wake_effects_of(&mut authority, &member, false, false));
            let attempt = authority
                .state()
                .member_wake_attempts
                .get(&member.identity)
                .copied();
            if !mark_first {
                let taken = MobMachineMutator::apply(&mut authority, mark_owner_ended(&member))
                    .expect("the end of the owner is taken while the member is waking");
                assert_eq!(taken.effects().len(), 1, "the mark is recorded");
            }
            let closed = attempt.map(|attempt| {
                let bound = authority
                    .apply_signal(MobMachineSignal::ResolveMemberRevivalBound {
                        agent_identity: member.identity.clone(),
                        attempt,
                    })
                    .is_ok();
                let succeeded = authority
                    .apply_signal(MobMachineSignal::ResolveMemberRevivalSucceeded {
                        agent_identity: member.identity.clone(),
                        attempt,
                    })
                    .is_ok();
                (bound, succeeded)
            });
            format!(
                "wake {answer:?} its steps (bound, succeeded) {closed:?} phase={:?} marked={} \
                 attempts={}",
                authority
                    .state()
                    .member_materialization
                    .get(&member.identity),
                marked(&authority, &member),
                authority.state().member_wake_attempts.len()
            )
        };
        let opened_then_marked = wake(false);
        let marked_then_woken = wake(true);
        println!(
            "A WAKE OPENED BEFORE THE MARK | opened, then marked: {opened_then_marked} | marked, \
             then woken: {marked_then_woken}"
        );
        assert_eq!(
            opened_then_marked,
            "wake ([\"Authorized refusal None attempt minted\"], 0) its steps (bound, succeeded) \
             Some((true, true)) phase=Some(Live) marked=true attempts=0",
            "an attempt opened before the mark ends by itself: the member is Live and marked"
        );
        assert_eq!(
            marked_then_woken,
            "wake ([], 1) its steps (bound, succeeded) None phase=Some(Dormant) marked=true \
             attempts=0",
            "the mark refuses the wake opened after it, by the effect of its own"
        );
    }

    /// A pin of what the mark does not do, for the explicit resume: a
    /// resume that reserved a member before it was marked (the member is
    /// Waking under the resume's own attempt, and its resume work is
    /// recorded) runs to its end. The observation of its durable session
    /// is classified revivable, the attempt's own steps close it, the
    /// rebuild's work settles, and the member is Live and marked. The same
    /// member marked before the authorization is answered by the effect of
    /// its own, and nothing is reserved.
    #[test]
    fn a_resume_that_reserved_before_the_mark_runs_to_its_end() {
        let (mut authority, member) = dormant_member_authority("survivor");
        enter_phase(&mut authority, MobPhase::Stopped);
        let attempt = ResumeAttemptId("resume-that-reserved-before-the-mark".to_string());
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::BeginExplicitResume {
                attempt: attempt.clone(),
            },
        )
        .expect("begin resume");
        commit_explicit_resume(&mut authority, &attempt);
        let binding = resume_member_binding(&authority, &member);
        let reserved = explicit_resume_answer_of(&mut authority, &member, attempt.clone());
        let wake_attempt = *authority
            .state()
            .member_wake_attempts
            .get(&member.identity)
            .expect("the resume reserved the member under an attempt of its own");
        let mark = MobMachineMutator::apply(&mut authority, mark_owner_ended(&member))
            .expect("the end of the owner is taken after the resume reserved the member");
        assert_eq!(mark.effects().len(), 1, "the mark is recorded");
        let classified = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ClassifyExplicitResumeMemberLive {
                attempt: attempt.clone(),
                agent_identity: member.identity.clone(),
                binding: binding.clone(),
                observation: MemberLiveMaterializationObservationKind::DurableSnapshotPresent,
                reason: "explicit resume rebuild".to_string(),
            },
        );
        let verdict = classified.as_ref().ok().and_then(|transition| {
            transition.effects().iter().find_map(|effect| match effect {
                MobMachineEffect::MemberLiveMaterializationClassified {
                    verdict, attempt, ..
                } => Some((*verdict, *attempt)),
                _ => None,
            })
        });
        let bound = authority
            .apply_signal(MobMachineSignal::ResolveMemberRevivalBound {
                agent_identity: member.identity.clone(),
                attempt: wake_attempt,
            })
            .is_ok();
        let succeeded = authority
            .apply_signal(MobMachineSignal::ResolveMemberRevivalSucceeded {
                agent_identity: member.identity.clone(),
                attempt: wake_attempt,
            })
            .is_ok();
        let settled = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::SettleExplicitResumeMember {
                attempt,
                agent_identity: member.identity.clone(),
                binding,
            },
        )
        .is_ok();
        let state = authority.state();
        let after = format!(
            "phase={:?} marked={} attempts={} work={}",
            state.member_materialization.get(&member.identity),
            marked(&authority, &member),
            state.member_wake_attempts.len(),
            state
                .explicit_resume_member_work
                .contains_key(&member.identity)
        );
        let marked_first = explicit_resume_answer(false, true, false, false, false);
        println!(
            "A RESUME THAT RESERVED BEFORE THE MARK | reserved: {reserved} | then marked, \
             classified {verdict:?} | its steps (bound, succeeded, settled) ({bound}, \
             {succeeded}, {settled}) | after: {after} | marked before the authorization: \
             {marked_first}"
        );
        assert_eq!(
            reserved,
            "taken owner_ended=0 held=false phase=Some(Waking) attempts=1 work=true mob=Running",
            "the resume reserves a member that is not marked"
        );
        assert_eq!(
            verdict,
            Some((
                MemberRevivalVerdictKind::ReviveAuthorized,
                Some(wake_attempt)
            )),
            "the reserved member's revival is authorized under the resume's own attempt"
        );
        assert_eq!(
            (bound, succeeded, settled),
            (true, true, true),
            "the attempt's own steps close it and the resume's work settles"
        );
        assert_eq!(
            after, "phase=Some(Live) marked=true attempts=0 work=false",
            "a resume that reserved before the mark ends by itself: the member is Live and marked"
        );
        assert_eq!(
            marked_first,
            "taken owner_ended=1 held=false phase=Some(Dormant) attempts=0 work=false mob=Running",
            "marked before the authorization, the member is answered and nothing is reserved"
        );
    }

    /// An identity entry's member whose seat ended, seated again by a
    /// dormant seat under the entry's custody, after `before_the_seat_ends`
    /// was applied to the first seat.
    fn entry_member_seated_again(
        name: &str,
        before_the_seat_ends: Option<fn(&SeatedMember) -> MobMachineInput>,
    ) -> (MobMachineAuthority, SeatedMember) {
        let (mut authority, member) = dormant_member_authority(name);
        authority
            .apply_signal(recover_entry_signal(&member.identity, &member.runtime_id))
            .expect("the replay records the entry");
        if let Some(input) = before_the_seat_ends {
            let taken = MobMachineMutator::apply(&mut authority, input(&member))
                .expect("the operation owner input is taken");
            assert_eq!(taken.effects().len(), 1, "and records its fact");
        }
        retire_and_archive(&mut authority, &member);
        let next = SeatedMember {
            identity: member.identity.clone(),
            runtime_id: AgentRuntimeId::from(format!("{name}:1").as_str()),
            session_id: member.session_id.clone(),
            fence_token: FenceToken(8),
        };
        open_custody_seat_ladder(&mut authority, &next, Generation(1));
        MobMachineMutator::apply(
            &mut authority,
            seat_on(&next, Generation(1), &next.session_id, true, false),
        )
        .expect("the entry's member is seated again");
        (authority, next)
    }

    /// A seat never ends a mark. A marked member of an identity entry
    /// whose seat ended and that is seated again is still marked: its wake
    /// is refused by the effect of its own until its host releases it, and
    /// then it is woken. A member that was not marked is woken at once.
    #[test]
    fn a_marked_entry_member_seated_again_keeps_its_mark_until_its_host_releases_it() {
        let (mut control, unmarked) = entry_member_seated_again("control-desk", None);
        let unmarked_wake = wake_answer(&wake_effects_of(&mut control, &unmarked, false, false));

        let (mut authority, member) = entry_member_seated_again(
            "desk",
            Some(|member: &SeatedMember| mark_owner_ended(member)),
        );
        let marked_after_the_seat = marked(&authority, &member);
        let wake = wake_answer(&wake_effects_of(&mut authority, &member, false, false));
        let releasing = MobMachineMutator::apply(
            &mut authority,
            release_from_owner(&member, false, false, false),
        )
        .expect("the host's release is taken");
        let wake_after_the_release =
            wake_answer(&wake_effects_of(&mut authority, &member, false, false));
        println!(
            "A MARKED ENTRY MEMBER SEATED AGAIN | marked after the seat {marked_after_the_seat} | \
             wake {wake:?} | release {:?} | wake after the release {wake_after_the_release:?} | \
             a member that was not marked {unmarked_wake:?}",
            releasing.effects()
        );
        let woken = (
            vec!["Authorized refusal None attempt minted".to_string()],
            0,
        );
        assert_eq!(
            unmarked_wake, woken,
            "a member that was not marked is woken"
        );
        assert!(marked_after_the_seat, "the seat keeps the mark");
        assert_eq!(
            wake,
            (Vec::new(), 1),
            "the member seated again is not woken"
        );
        assert_eq!(
            releasing.effects(),
            [MobMachineEffect::MemberReleasedFromOperationOwner {
                agent_identity: member.identity.clone(),
            }]
            .as_slice(),
            "the host's release ends the mark"
        );
        assert_eq!(
            wake_after_the_release, woken,
            "and the member is woken after it"
        );
    }

    /// A seat of an identity entry's member ends the release of the seat
    /// before it: the member seated again holds no release, so the end of
    /// its new operation owner marks it.
    #[test]
    fn a_released_entry_member_seated_again_holds_no_release_and_is_marked_again() {
        let (mut authority, member) = entry_member_seated_again(
            "desk",
            Some(|member: &SeatedMember| release_from_owner(member, false, false, true)),
        );
        let released_after_the_seat = released(&authority, &member);
        let marking = MobMachineMutator::apply(&mut authority, mark_owner_ended(&member))
            .expect("the end of the new owner is taken");
        println!(
            "A RELEASED ENTRY MEMBER SEATED AGAIN | released after the seat \
             {released_after_the_seat} | mark {:?} | marked {}",
            marking.effects(),
            marked(&authority, &member)
        );
        assert!(
            !released_after_the_seat,
            "the new seat holds no release of the seat before it"
        );
        assert!(
            marked(&authority, &member) && marking.effects().len() == 1,
            "and the end of its new owner marks the member"
        );
    }

    /// The release of `member` from its operation owner, aimed at the
    /// incarnation `runtime_id` with `fence_token` on `session_id`.
    fn release_aimed_at(
        member: &SeatedMember,
        runtime_id: &AgentRuntimeId,
        fence_token: FenceToken,
        session_id: &SessionId,
    ) -> MobMachineInput {
        MobMachineInput::ReleaseMemberOperationOwner {
            agent_identity: member.identity.clone(),
            conditioned: false,
            closed_live_registration: false,
            reports_to_owner: true,
            agent_runtime_id: runtime_id.clone(),
            fence_token,
            session_id: session_id.clone(),
        }
    }

    /// The unmark of an end that was not applied for `member`, aimed at the
    /// incarnation `runtime_id` with `fence_token` on `session_id`.
    fn unmark_aimed_at(
        member: &SeatedMember,
        runtime_id: &AgentRuntimeId,
        fence_token: FenceToken,
        session_id: Option<&SessionId>,
    ) -> MobMachineInput {
        MobMachineInput::UnmarkMemberOperationOwnerEnded {
            agent_identity: member.identity.clone(),
            agent_runtime_id: runtime_id.clone(),
            fence_token,
            session_id: session_id.cloned(),
        }
    }

    /// A Dormant member marked in a running mob, which then enters `phase`.
    /// A Dormant marked member keeps its runtime id, fence and session
    /// binding.
    fn marked_member_in(phase: MobPhase, name: &str) -> (MobMachineAuthority, SeatedMember) {
        let (mut authority, member) = dormant_member_authority(name);
        MobMachineMutator::apply(&mut authority, mark_owner_ended(&member))
            .expect("the end of the owner is taken");
        enter_phase(&mut authority, phase);
        let state = authority.state();
        assert_eq!(
            (
                state.identity_to_runtime.get(&member.identity),
                state.identity_runtime_fence_tokens.get(&member.identity),
                state.member_session_bindings.get(&member.identity),
            ),
            (
                Some(&member.runtime_id),
                Some(&member.fence_token),
                Some(&member.session_id)
            ),
            "{phase:?}: the marked member keeps its runtime id, fence and session binding"
        );
        assert!(
            marked(&authority, &member) && !released(&authority, &member),
            "{phase:?}: the member is marked and not released"
        );
        (authority, member)
    }

    /// A lift that leaves the hold: `input` is taken by `authority`, emits
    /// nothing and changes nothing, so `member` is still marked and not
    /// released. Returns what the row prints for the case.
    fn assert_lift_leaves_the_hold(
        case: &str,
        authority: &mut MobMachineAuthority,
        member: &SeatedMember,
        input: MobMachineInput,
    ) -> String {
        let before = authority.state().clone();
        let facts_before = (marked(authority, member), released(authority, member));
        let taken = MobMachineMutator::apply(authority, input)
            .unwrap_or_else(|error| panic!("{case}: the lift is taken: {error}"));
        let facts_after = (marked(authority, member), released(authority, member));
        let printed = format!(
            "{case}: effects {:?} marked {} -> {} released {} -> {}",
            taken.effects(),
            facts_before.0,
            facts_after.0,
            facts_before.1,
            facts_after.1
        );
        assert!(taken.effects().is_empty(), "no effect: {printed}");
        assert_eq!(
            (facts_before, facts_after),
            ((true, false), (true, false)),
            "the member is still marked and not released: {printed}"
        );
        assert_eq!(authority.state(), &before, "nothing changes: {printed}");
        printed
    }

    /// The three phases the two lifts are taken in.
    const LIFT_PHASES: [MobPhase; 3] = [MobPhase::Running, MobPhase::Stopped, MobPhase::Completed];

    /// A release that names the member's own incarnation on its own session
    /// lifts the hold: the mark is removed and the release is recorded,
    /// with its one effect, in a running, a stopped and a completed mob. A
    /// Dormant marked member keeps its runtime id, fence and session
    /// binding, so the release of a member that holds nothing live can
    /// always name them.
    #[test]
    fn a_release_aimed_at_the_incarnation_that_sits_now_lifts_the_hold() {
        for phase in LIFT_PHASES {
            let (mut authority, member) = marked_member_in(phase, "survivor");
            let taken = MobMachineMutator::apply(
                &mut authority,
                release_aimed_at(
                    &member,
                    &member.runtime_id,
                    member.fence_token,
                    &member.session_id,
                ),
            )
            .expect("the release is taken");
            println!(
                "RELEASE AIMED AT THE INCARNATION THAT SITS | {phase:?}: effects {:?} marked {} \
                 released {}",
                taken.effects(),
                marked(&authority, &member),
                released(&authority, &member)
            );
            assert_eq!(
                taken.effects(),
                [MobMachineEffect::MemberReleasedFromOperationOwner {
                    agent_identity: member.identity.clone(),
                }]
                .as_slice(),
                "{phase:?}: the release emits its one effect"
            );
            assert!(
                !marked(&authority, &member) && released(&authority, &member),
                "{phase:?}: the hold is lifted and the release is on record"
            );
        }
    }

    /// A release that names another runtime id, another fence token or
    /// another session than the member's own is taken and leaves the hold:
    /// no effect, and the member is still marked and not released. One case
    /// for each of the three, in a running, a stopped and a completed mob.
    /// A Dormant marked member keeps its runtime id, fence and session
    /// binding, so each case differs from the member in exactly one of them.
    #[test]
    fn a_release_aimed_at_another_incarnation_or_session_leaves_the_hold() {
        let other_runtime = AgentRuntimeId::from("another-incarnation:7");
        let other_session = SessionId("another-session".to_string());
        for phase in LIFT_PHASES {
            let (mut authority, member) = marked_member_in(phase, "survivor");
            let other_fence = FenceToken(member.fence_token.0 + 1);
            let cases = [
                (
                    "another runtime id",
                    release_aimed_at(
                        &member,
                        &other_runtime,
                        member.fence_token,
                        &member.session_id,
                    ),
                ),
                (
                    "another fence token",
                    release_aimed_at(&member, &member.runtime_id, other_fence, &member.session_id),
                ),
                (
                    "another session",
                    release_aimed_at(
                        &member,
                        &member.runtime_id,
                        member.fence_token,
                        &other_session,
                    ),
                ),
            ];
            let printed: Vec<String> = cases
                .into_iter()
                .map(|(case, input)| {
                    assert_lift_leaves_the_hold(case, &mut authority, &member, input)
                })
                .collect();
            println!(
                "RELEASE AIMED AT ANOTHER INCARNATION OR SESSION | {phase:?}: {}",
                printed.join(" | ")
            );
        }
    }

    /// An unmark that names another runtime id, another fence token or
    /// another session than the member's own is taken and leaves the hold:
    /// no effect, and the member is still marked. One case for each of the
    /// three, in a running, a stopped and a completed mob. A Dormant marked
    /// member keeps its runtime id, fence and session binding.
    #[test]
    fn an_unmark_aimed_at_another_incarnation_or_session_leaves_the_hold() {
        let other_runtime = AgentRuntimeId::from("another-incarnation:7");
        let other_session = SessionId("another-session".to_string());
        for phase in LIFT_PHASES {
            let (mut authority, member) = marked_member_in(phase, "survivor");
            let other_fence = FenceToken(member.fence_token.0 + 1);
            let cases = [
                (
                    "another runtime id",
                    unmark_aimed_at(
                        &member,
                        &other_runtime,
                        member.fence_token,
                        Some(&member.session_id),
                    ),
                ),
                (
                    "another fence token",
                    unmark_aimed_at(
                        &member,
                        &member.runtime_id,
                        other_fence,
                        Some(&member.session_id),
                    ),
                ),
                (
                    "another session",
                    unmark_aimed_at(
                        &member,
                        &member.runtime_id,
                        member.fence_token,
                        Some(&other_session),
                    ),
                ),
            ];
            let printed: Vec<String> = cases
                .into_iter()
                .map(|(case, input)| {
                    assert_lift_leaves_the_hold(case, &mut authority, &member, input)
                })
                .collect();
            println!(
                "UNMARK AIMED AT ANOTHER INCARNATION OR SESSION | {phase:?}: {}",
                printed.join(" | ")
            );
        }
    }

    /// An unmark that names no session, for a member that sits on one, is
    /// taken and leaves the hold: the session is compared as it is given,
    /// and no session is not the member's session. It is the one partial
    /// shape the unmark can be built in.
    #[test]
    fn an_unmark_without_the_session_the_member_sits_on_leaves_the_hold() {
        let (mut authority, member) = marked_member_in(MobPhase::Running, "survivor");
        let printed = assert_lift_leaves_the_hold(
            "no session",
            &mut authority,
            &member,
            unmark_aimed_at(&member, &member.runtime_id, member.fence_token, None),
        );
        println!("UNMARK WITHOUT THE SESSION THE MEMBER SITS ON | {printed}");
        let unmarking = MobMachineMutator::apply(&mut authority, unmark_owner_ended(&member))
            .expect("the unmark that names the member's session is taken");
        assert_eq!(
            unmarking.effects().len(),
            1,
            "the contrast: the unmark that names the session the member sits on removes the mark"
        );
        assert!(!marked(&authority, &member));
    }

    /// A live entry member is marked and then rotated on its own session:
    /// the next incarnation sits on the kept session under another runtime
    /// id and fence token, and is still marked (a rotation never ends a
    /// mark).
    /// Returns the machine, the member as it sat before the rotation and
    /// as it sits after it.
    fn marked_member_rotated_on_its_session(
        name: &str,
    ) -> (MobMachineAuthority, SeatedMember, SeatedMember) {
        let mut authority = MobMachineAuthority::new();
        let before = seat_live_entry_member(&mut authority, name, 41);
        MobMachineMutator::apply(&mut authority, mark_owner_ended(&before))
            .expect("the end of the owner is taken");
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::BeginMemberRotation {
                agent_identity: before.identity.clone(),
                agent_runtime_id: before.runtime_id.clone(),
                fence_token: before.fence_token,
                generation: Generation(0),
                session_id: before.session_id.clone(),
                peer_endpoint: None,
                session_archived: false,
                target: RotationTarget::SameSession,
                profile_name: "test".to_string(),
            },
        )
        .expect("the rotation of the marked member starts");
        authorize_rotation_profile(&mut authority, &before);
        let next = AgentRuntimeId::from(format!("{name}:1"));
        MobMachineMutator::apply(
            &mut authority,
            same_session_commit(&before, &next, MemberSessionDisposal::KeptForSuccessor),
        )
        .expect("the rotation puts the next incarnation on the kept session");
        let state = authority.state();
        let after = SeatedMember {
            identity: before.identity.clone(),
            runtime_id: state
                .identity_to_runtime
                .get(&before.identity)
                .cloned()
                .expect("the identity is seated after the rotation"),
            session_id: state
                .member_session_bindings
                .get(&before.identity)
                .cloned()
                .expect("the next incarnation sits on a session"),
            fence_token: state
                .identity_runtime_fence_tokens
                .get(&before.identity)
                .copied()
                .expect("the next incarnation has a fence token"),
        };
        assert_eq!(after.runtime_id, next, "the next incarnation sits");
        assert_ne!(
            (&after.runtime_id, after.fence_token),
            (&before.runtime_id, before.fence_token),
            "under another runtime id and fence token"
        );
        assert_eq!(after.session_id, before.session_id, "on the kept session");
        assert!(
            marked(&authority, &after) && !released(&authority, &after),
            "and is still marked"
        );
        (authority, before, after)
    }

    /// A release pinned to the incarnation that sat when it was admitted
    /// leaves the hold when the member rotated before it applies: the
    /// release names the incarnation before the rotation, the next
    /// incarnation sits, and the release is taken, emits nothing and
    /// changes nothing. It is never applied to the incarnation that
    /// happens to sit.
    #[test]
    fn a_release_pinned_at_admission_leaves_the_hold_when_the_member_rotated_before_it_applies() {
        let (mut authority, before, after) = marked_member_rotated_on_its_session("pinned-entry");
        let printed = assert_lift_leaves_the_hold(
            "the incarnation before the rotation",
            &mut authority,
            &after,
            release_aimed_at(
                &before,
                &before.runtime_id,
                before.fence_token,
                &before.session_id,
            ),
        );
        println!("RELEASE PINNED BEFORE A ROTATION | {printed}");
    }

    /// An unmark that names the incarnation the mark was sent for leaves
    /// the mark when the member rotated since: it is taken, emits nothing
    /// and changes nothing, so the member stays held until its host
    /// releases it.
    #[test]
    fn a_stale_unmark_after_a_rotation_leaves_the_mark() {
        let (mut authority, before, after) = marked_member_rotated_on_its_session("unmarked-entry");
        let printed = assert_lift_leaves_the_hold(
            "the incarnation before the rotation",
            &mut authority,
            &after,
            unmark_owner_ended(&before),
        );
        println!("STALE UNMARK AFTER A ROTATION | {printed}");
    }

    /// After a rotation the release that names the incarnation sitting now
    /// lifts the hold: the stale unmark before it left the mark, and the
    /// release of the next incarnation on its session is recorded with its
    /// one effect.
    #[test]
    fn a_release_with_the_new_incarnations_scope_lifts_the_hold_after_a_rotation() {
        let (mut authority, before, after) = marked_member_rotated_on_its_session("released-entry");
        assert_lift_leaves_the_hold(
            "the stale unmark",
            &mut authority,
            &after,
            unmark_owner_ended(&before),
        );
        let taken = MobMachineMutator::apply(
            &mut authority,
            release_aimed_at(
                &after,
                &after.runtime_id,
                after.fence_token,
                &after.session_id,
            ),
        )
        .expect("the release of the incarnation that sits is taken");
        println!(
            "RELEASE OF THE NEXT INCARNATION AFTER A ROTATION | effects {:?} marked {} released {}",
            taken.effects(),
            marked(&authority, &after),
            released(&authority, &after)
        );
        assert_eq!(
            taken.effects(),
            [MobMachineEffect::MemberReleasedFromOperationOwner {
                agent_identity: after.identity.clone(),
            }]
            .as_slice(),
            "the release emits its one effect"
        );
        assert!(
            !marked(&authority, &after) && released(&authority, &after),
            "the member is no longer held"
        );
    }

    /// A fresh machine that holds `member` as it sat, Dormant, and its mark
    /// brought back by the replay signal of a recorded end: what a load
    /// rebuilds from a journal in which no lift of the hold was recorded.
    fn marked_member_replayed(member: &SeatedMember) -> MobMachineAuthority {
        let (mut replayed, same) = dormant_member_authority(&member.identity.0);
        assert_eq!(
            (
                &same.identity,
                &same.runtime_id,
                same.fence_token,
                &same.session_id
            ),
            (
                &member.identity,
                &member.runtime_id,
                member.fence_token,
                &member.session_id
            ),
            "the fresh machine holds the same incarnation on the same session"
        );
        replayed
            .apply_signal(MobMachineSignal::RecoverMemberOperationOwnerEnded {
                agent_identity: member.identity.clone(),
            })
            .expect("the recorded end replays");
        assert!(
            marked(&replayed, member) && !released(&replayed, member),
            "the replay brings the mark back and no release"
        );
        replayed
    }

    /// A release aimed at another incarnation leaves the hold before and
    /// after a replay of the mark. The release is taken and changes
    /// nothing, so nothing of it is recorded; a fresh machine that holds
    /// the member and the replayed mark still holds the member, and takes
    /// the same release without a change again. The release that names the
    /// member's own incarnation and session then lifts the hold.
    #[test]
    fn a_release_aimed_at_another_incarnation_leaves_the_hold_across_a_replay_of_the_mark() {
        let other_runtime = AgentRuntimeId::from("another-incarnation:7");
        let (mut authority, member) = marked_member_in(MobPhase::Running, "survivor");
        let aimed_elsewhere = || {
            release_aimed_at(
                &member,
                &other_runtime,
                member.fence_token,
                &member.session_id,
            )
        };
        let before = assert_lift_leaves_the_hold(
            "before the replay",
            &mut authority,
            &member,
            aimed_elsewhere(),
        );
        let mut replayed = marked_member_replayed(&member);
        let after = assert_lift_leaves_the_hold(
            "after the replay",
            &mut replayed,
            &member,
            aimed_elsewhere(),
        );
        let lifted = MobMachineMutator::apply(
            &mut replayed,
            release_aimed_at(
                &member,
                &member.runtime_id,
                member.fence_token,
                &member.session_id,
            ),
        )
        .expect("the release that names the member's own incarnation is taken");
        println!(
            "RELEASE AIMED AT ANOTHER INCARNATION ACROSS A REPLAY | {before} | {after} | the \
             release of its own incarnation: effects {:?} marked {} released {}",
            lifted.effects(),
            marked(&replayed, &member),
            released(&replayed, &member)
        );
        assert_eq!(
            lifted.effects(),
            [MobMachineEffect::MemberReleasedFromOperationOwner {
                agent_identity: member.identity.clone(),
            }]
            .as_slice(),
            "the release of the member's own incarnation emits its one effect"
        );
        assert!(
            !marked(&replayed, &member) && released(&replayed, &member),
            "and lifts the hold"
        );
    }

    /// An unmark aimed at another incarnation leaves the hold before and
    /// after a replay of the mark. The unmark is taken and changes
    /// nothing, so nothing of it is recorded; a fresh machine that holds
    /// the member and the replayed mark still holds the member, and takes
    /// the same unmark without a change again. The unmark that names the
    /// member's own incarnation and session then removes the mark.
    #[test]
    fn an_unmark_aimed_at_another_incarnation_leaves_the_hold_across_a_replay_of_the_mark() {
        let other_runtime = AgentRuntimeId::from("another-incarnation:7");
        let (mut authority, member) = marked_member_in(MobPhase::Running, "survivor");
        let aimed_elsewhere = || {
            unmark_aimed_at(
                &member,
                &other_runtime,
                member.fence_token,
                Some(&member.session_id),
            )
        };
        let before = assert_lift_leaves_the_hold(
            "before the replay",
            &mut authority,
            &member,
            aimed_elsewhere(),
        );
        let mut replayed = marked_member_replayed(&member);
        let after = assert_lift_leaves_the_hold(
            "after the replay",
            &mut replayed,
            &member,
            aimed_elsewhere(),
        );
        let lifted = MobMachineMutator::apply(&mut replayed, unmark_owner_ended(&member))
            .expect("the unmark that names the member's own incarnation is taken");
        println!(
            "UNMARK AIMED AT ANOTHER INCARNATION ACROSS A REPLAY | {before} | {after} | the \
             unmark of its own incarnation: effects {:?} marked {} released {}",
            lifted.effects(),
            marked(&replayed, &member),
            released(&replayed, &member)
        );
        assert_eq!(
            lifted.effects(),
            [MobMachineEffect::MemberOperationOwnerEndedUnmarked {
                agent_identity: member.identity.clone(),
            }]
            .as_slice(),
            "the unmark of the member's own incarnation emits its one effect"
        );
        assert!(
            !marked(&replayed, &member) && !released(&replayed, &member),
            "and removes the mark, with no release on record"
        );
    }

    /// The fence a spawn without the entry's custody meets (an agent's
    /// spawn has none): `BeginSpawnExec` for a name MobMachine holds an
    /// entry for is refused by the guard `entry_name_free` of
    /// `BeginSpawnExecFresh`, so no such spawn seats the entry's member, and
    /// neither operation owner fact changes.
    #[test]
    fn a_spawn_without_custody_does_not_seat_an_entrys_member() {
        let (mut authority, member) = dormant_member_authority("desk");
        authority
            .apply_signal(recover_entry_signal(&member.identity, &member.runtime_id))
            .expect("the replay records the entry");
        MobMachineMutator::apply(&mut authority, mark_owner_ended(&member))
            .expect("the end of the owner is taken");
        retire_and_archive(&mut authority, &member);
        let profile_material_digest = "agent-spawn-profile-digest".to_string();
        MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::AuthorizeSpawnProfile {
                agent_identity: member.identity.clone(),
                profile_name: "test".to_string(),
                model: "test-model".to_string(),
                profile_material_digest: profile_material_digest.clone(),
                tool_config_digest: "test-tool-config-digest".to_string(),
                skills_digest: "test-skills-digest".to_string(),
                provider_params_digest: None,
                output_schema_digest: None,
                external_addressable: false,
                resolved_spec_digest: None,
            },
        )
        .expect("the spawn's profile is authorized");
        let before = authority.state().clone();
        let refused = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::BeginSpawnExec {
                agent_identity: member.identity.clone(),
                agent_runtime_id: AgentRuntimeId::from("desk:1"),
                fence_token: FenceToken(8),
                generation: Generation(1),
                profile_material_digest,
                external_addressable: false,
                runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                bridge_session_id: Some(SessionId::from("agent-spawn-session")),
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
            },
        )
        .err()
        .map(|error| error.to_string());
        println!(
            "A SPAWN WITHOUT CUSTODY FOR AN ENTRY'S NAME | refused {} | marked {} | seated {}",
            refused.is_some(),
            marked(&authority, &member),
            authority
                .state()
                .identity_to_runtime
                .contains_key(&member.identity)
        );
        assert!(refused.is_some(), "the ladder without custody is refused");
        assert_eq!(authority.state(), &before, "and nothing changes");
        assert!(marked(&authority, &member), "the mark stands");
    }

    /// The replay of the keep sets it again on a recovered binding, is
    /// idempotent, leaves a later replay of the binding current, and is
    /// refused where the binding owes no cleanup.
    #[test]
    fn recover_owner_archive_cleanup_cleared_replays_the_keep() {
        let recover_owner = |destroy_on_owner_archive: bool, implicit: bool| {
            MobMachineSignal::RecoverOwnerBridgeSession {
                bridge_session_id: SessionId("owner-session".to_string()),
                destroy_on_owner_archive,
                implicit_delegation_mob: implicit,
            }
        };
        let mut authority = MobMachineAuthority::new();
        authority
            .apply_signal(recover_owner(true, false))
            .expect("recover the owner binding");
        for replay in ["first", "second"] {
            authority
                .apply_signal(MobMachineSignal::RecoverOwnerArchiveCleanupCleared)
                .unwrap_or_else(|error| panic!("{replay} replay of the keep: {error}"));
            assert!(authority.state().owner_archive_cleanup_cleared, "{replay}");
        }
        authority
            .apply_signal(recover_owner(true, false))
            .expect("a later replay of the binding finds it current");
        assert!(authority.state().owner_archive_cleanup_cleared);
        assert!(authority.state().owner_bridge_destroy_on_archive);

        let recovered = |destroy_on_owner_archive: bool, implicit: bool| {
            let mut authority = MobMachineAuthority::new();
            authority
                .apply_signal(recover_owner(destroy_on_owner_archive, implicit))
                .expect("recover the owner binding");
            authority
        };
        assert_keep_does_not_replay("no owner", &mut MobMachineAuthority::new());
        assert_keep_does_not_replay("no cleanup owed", &mut recovered(false, false));
        assert_keep_does_not_replay("implicit delegation mob", &mut recovered(true, true));
    }

    /// A running mob that owes the owner-archive cleanup takes the host's
    /// keep without clearing it while a placed-completion lifecycle quiesce
    /// is open (`ClearOwnerArchiveCleanupLifecycleQuiescing`): the input is
    /// taken, has no effect and changes nothing, so the cleanup stays owed.
    /// Every lifecycle intent opens that quiesce.
    #[test]
    fn clear_owner_archive_cleanup_is_taken_without_a_keep_while_a_lifecycle_quiesce_is_open() {
        // Every lifecycle intent opens the same quiesce.
        for intent in [
            PlacedCompletionLifecycleIntentKind::Stop,
            PlacedCompletionLifecycleIntentKind::Reset,
            PlacedCompletionLifecycleIntentKind::Complete,
            PlacedCompletionLifecycleIntentKind::RetireAll,
            PlacedCompletionLifecycleIntentKind::Destroy,
        ] {
            let mut authority = bound_to_owner(true, false);
            MobMachineMutator::apply(
                &mut authority,
                MobMachineInput::BeginPlacedCompletionLifecycleQuiesce { intent },
            )
            .expect("the lifecycle quiesce opens");
            let quiescing = authority.state().clone();
            assert!(
                quiescing.placed_completion_lifecycle_quiescing,
                "{intent:?}"
            );
            assert!(quiescing.owner_bridge_destroy_on_archive, "{intent:?}");
            assert!(!quiescing.owner_archive_cleanup_cleared, "{intent:?}");

            let answer =
                MobMachineMutator::apply(&mut authority, MobMachineInput::ClearOwnerArchiveCleanup);
            let shown = match &answer {
                Ok(taken) => format!("taken, effects {:?}", taken.effects()),
                Err(error) => format!("refused ({error})"),
            };
            println!(
                "KEEP WHILE A LIFECYCLE QUIESCE IS OPEN | intent {intent:?} | phase {:?} | \
                 quiescing={} | cleanup owed={} cleared={} | ClearOwnerArchiveCleanup answered: \
                 {shown} | cleared after it={}",
                quiescing.lifecycle_phase,
                quiescing.placed_completion_lifecycle_quiescing,
                quiescing.owner_bridge_destroy_on_archive,
                quiescing.owner_archive_cleanup_cleared,
                authority.state().owner_archive_cleanup_cleared,
            );
            let taken = answer.expect("a quiescing mob that owes the cleanup takes the input");
            assert!(
                taken.effects().is_empty(),
                "{intent:?}: and records no keep"
            );
            assert_eq!(authority.state(), &quiescing, "{intent:?}: nothing changes");
        }
    }

    /// The replay of the keep is refused by `authority`, by the guard of the
    /// one transition that takes it, and changes nothing.
    fn assert_keep_does_not_replay(case: &str, authority: &mut MobMachineAuthority) {
        let refused = authority
            .apply_signal(MobMachineSignal::RecoverOwnerArchiveCleanupCleared)
            .expect_err("a keep without an owed cleanup does not replay");
        assert_eq!(
            refused.to_string(),
            "guard rejected transition from phase Running for \
             signal::RecoverOwnerArchiveCleanupCleared",
            "{case}"
        );
        assert!(!authority.state().owner_archive_cleanup_cleared, "{case}");
    }

    // -----------------------------------------------------------------
    // Replay only: the records of a member's operation owner, of a seat's
    // beginning and of the kept mob, after the seal of the member plan.
    // The binding recovery of a marked member is not replay only.
    // -----------------------------------------------------------------

    /// One replay signal of the records, named by what its row recorded.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum RecordReplay {
        OwnerEnded,
        Released,
        OwnerEndNotApplied,
        SeatBegan,
        KeepCleared,
    }

    const REPLAYED_MEMBER: &str = "survivor";

    fn record_replay_signal(replay: RecordReplay) -> MobMachineSignal {
        let agent_identity = AgentIdentity(REPLAYED_MEMBER.to_string());
        match replay {
            RecordReplay::OwnerEnded => {
                MobMachineSignal::RecoverMemberOperationOwnerEnded { agent_identity }
            }
            RecordReplay::Released => {
                MobMachineSignal::RecoverMemberReleasedFromOperationOwner { agent_identity }
            }
            RecordReplay::OwnerEndNotApplied => {
                MobMachineSignal::RecoverMemberOperationOwnerEndNotApplied { agent_identity }
            }
            RecordReplay::SeatBegan => MobMachineSignal::RecoverMemberSeatBegan { agent_identity },
            RecordReplay::KeepCleared => MobMachineSignal::RecoverOwnerArchiveCleanupCleared,
        }
    }

    /// A machine in `phase` on which the replay of `replay` has something
    /// to change, built by the machine's own inputs and signals: a Dormant
    /// member that is not marked (an end), that is marked (a release, an
    /// end that was not applied), or that an identity entry holds and its
    /// host released (a seat's beginning); a mob that owes its
    /// owner-archive cleanup (the keep). With `sealed` the member plan is
    /// sealed while the mob is Running, before the mob enters `phase`.
    fn machine_a_record_replay_changes(
        replay: RecordReplay,
        phase: MobPhase,
        sealed: bool,
    ) -> MobMachineAuthority {
        let mut authority = if replay == RecordReplay::KeepCleared {
            bound_to_owner(true, false)
        } else {
            let (mut authority, member) = dormant_member_authority(REPLAYED_MEMBER);
            match replay {
                RecordReplay::OwnerEnded | RecordReplay::KeepCleared => {}
                RecordReplay::Released | RecordReplay::OwnerEndNotApplied => {
                    MobMachineMutator::apply(&mut authority, mark_owner_ended(&member))
                        .expect("the end of the owner is taken");
                }
                RecordReplay::SeatBegan => {
                    authority
                        .apply_signal(recover_entry_signal(&member.identity, &member.runtime_id))
                        .expect("the replay records the member's identity entry");
                    MobMachineMutator::apply(
                        &mut authority,
                        release_from_owner(&member, false, false, true),
                    )
                    .expect("the release is taken");
                }
            }
            authority
        };
        if sealed {
            MobMachineMutator::apply(&mut authority, MobMachineInput::SealBootMaterializationPlan)
                .expect("the member plan is sealed");
        }
        enter_phase(&mut authority, phase);
        assert_eq!(
            authority.state().boot_plan_sealed,
            sealed,
            "{replay:?} in a {phase:?} mob: the seal is as asked"
        );
        authority
    }

    /// Whether `state` holds what the replay of `replay` leaves behind on
    /// the machine `machine_a_record_replay_changes` builds for it.
    fn record_replay_applied(replay: RecordReplay, state: &MobMachineState) -> bool {
        let member = AgentIdentity(REPLAYED_MEMBER.to_string());
        let marked = state.member_operation_owner_ended.contains(&member);
        let released = state.member_released_from_owner.contains(&member);
        match replay {
            RecordReplay::OwnerEnded => marked && !released,
            RecordReplay::Released => !marked && released,
            RecordReplay::OwnerEndNotApplied | RecordReplay::SeatBegan => !marked && !released,
            RecordReplay::KeepCleared => state.owner_archive_cleanup_cleared,
        }
    }

    /// The replay of `replay` in a mob in `phase`. While the member plan is
    /// not sealed the signal is taken and makes the change it records. Once
    /// the plan is sealed the same signal, on a machine that differs by the
    /// seal alone, is refused by a guard and the whole state is as it was.
    fn assert_record_replay_is_taken_only_before_the_seal(replay: RecordReplay, phase: MobPhase) {
        let shown = |answer: &Result<(), String>| match answer {
            Ok(()) => "taken".to_string(),
            Err(error) => format!("refused ({error})"),
        };

        let mut open = machine_a_record_replay_changes(replay, phase, false);
        let applied_before = record_replay_applied(replay, open.state());
        let open_answer = open
            .apply_signal(record_replay_signal(replay))
            .map(|_| ())
            .map_err(|error| error.to_string());
        let applied = record_replay_applied(replay, open.state());

        let mut sealed = machine_a_record_replay_changes(replay, phase, true);
        let sealed_before = sealed.state().clone();
        let sealed_answer = sealed
            .apply_signal(record_replay_signal(replay))
            .map(|_| ())
            .map_err(|error| error.to_string());
        let unchanged = sealed.state() == &sealed_before;

        println!(
            "RECORD REPLAY AND THE SEAL | {replay:?} in a {phase:?} mob | plan not sealed: {} \
             applied={applied} | plan sealed: {} state unchanged={unchanged}",
            shown(&open_answer),
            shown(&sealed_answer)
        );
        assert!(
            !applied_before,
            "the machine holds something for the replay to change"
        );
        assert_eq!(
            open_answer,
            Ok(()),
            "while the member plan is not sealed the replay is taken"
        );
        assert!(applied, "and makes the change it records");
        assert_eq!(open.state().lifecycle_phase, phase, "in the mob's phase");
        let refusal = match sealed_answer {
            Ok(()) => panic!("{replay:?} in a {phase:?} mob: the replay is taken after the seal"),
            Err(refusal) => refusal,
        };
        assert!(
            refusal.starts_with(&format!(
                "guard rejected transition from phase {phase:?} for signal::"
            )),
            "after the seal a guard refuses the replay: {refusal}"
        );
        assert_eq!(
            sealed.state(),
            &sealed_before,
            "and the whole state is as it was"
        );
    }

    #[test]
    fn the_replay_of_an_owner_end_is_taken_only_before_the_seal_in_a_running_mob() {
        assert_record_replay_is_taken_only_before_the_seal(
            RecordReplay::OwnerEnded,
            MobPhase::Running,
        );
    }

    #[test]
    fn the_replay_of_an_owner_end_is_taken_only_before_the_seal_in_a_completed_mob() {
        assert_record_replay_is_taken_only_before_the_seal(
            RecordReplay::OwnerEnded,
            MobPhase::Completed,
        );
    }

    #[test]
    fn the_replay_of_an_owner_release_is_taken_only_before_the_seal_in_a_running_mob() {
        assert_record_replay_is_taken_only_before_the_seal(
            RecordReplay::Released,
            MobPhase::Running,
        );
    }

    #[test]
    fn the_replay_of_an_owner_release_is_taken_only_before_the_seal_in_a_completed_mob() {
        assert_record_replay_is_taken_only_before_the_seal(
            RecordReplay::Released,
            MobPhase::Completed,
        );
    }

    #[test]
    fn the_replay_of_an_owner_end_not_applied_is_taken_only_before_the_seal_in_a_running_mob() {
        assert_record_replay_is_taken_only_before_the_seal(
            RecordReplay::OwnerEndNotApplied,
            MobPhase::Running,
        );
    }

    #[test]
    fn the_replay_of_an_owner_end_not_applied_is_taken_only_before_the_seal_in_a_completed_mob() {
        assert_record_replay_is_taken_only_before_the_seal(
            RecordReplay::OwnerEndNotApplied,
            MobPhase::Completed,
        );
    }

    #[test]
    fn the_replay_of_a_seat_beginning_is_taken_only_before_the_seal_in_a_running_mob() {
        assert_record_replay_is_taken_only_before_the_seal(
            RecordReplay::SeatBegan,
            MobPhase::Running,
        );
    }

    #[test]
    fn the_replay_of_a_seat_beginning_is_taken_only_before_the_seal_in_a_completed_mob() {
        assert_record_replay_is_taken_only_before_the_seal(
            RecordReplay::SeatBegan,
            MobPhase::Completed,
        );
    }

    /// The keep is recorded for a running mob only: its replay has no arm
    /// in another phase.
    #[test]
    fn the_replay_of_the_keep_is_taken_only_before_the_seal_in_a_running_mob() {
        assert_record_replay_is_taken_only_before_the_seal(
            RecordReplay::KeepCleared,
            MobPhase::Running,
        );
    }

    /// Two Dormant members as a replay leaves them, in a running mob whose
    /// member plan is sealed: the first is marked as one whose operation
    /// owner ended, the second holds its host's release.
    fn sealed_mob_with_a_marked_and_a_released_member()
    -> (MobMachineAuthority, SeatedMember, SeatedMember) {
        let mut seeded = MobMachineAuthority::new();
        let marked_member = seat_live_member_with_endpoint(&mut seeded, "survivor", 63);
        let released_member = seat_live_member_with_endpoint(&mut seeded, "released", 64);
        let replayed = as_replayed_dormant(
            as_replayed_dormant(
                seeded.state().clone(),
                &marked_member.identity,
                &marked_member.runtime_id,
            ),
            &released_member.identity,
            &released_member.runtime_id,
        );
        let mut authority = MobMachineAuthority::recover_from_state(replayed)
            .expect("two replay-shaped Dormant members recover");
        MobMachineMutator::apply(&mut authority, mark_owner_ended(&marked_member))
            .expect("the end of the owner is taken");
        MobMachineMutator::apply(
            &mut authority,
            release_from_owner(&released_member, false, false, true),
        )
        .expect("the release is taken");
        MobMachineMutator::apply(&mut authority, MobMachineInput::SealBootMaterializationPlan)
            .expect("the member plan is sealed");
        assert!(authority.state().boot_plan_sealed);
        assert!(marked(&authority, &marked_member) && !released(&authority, &marked_member));
        assert!(released(&authority, &released_member) && !marked(&authority, &released_member));
        (authority, marked_member, released_member)
    }

    fn recover_binding(
        member: &SeatedMember,
        runtime_id: &AgentRuntimeId,
        session_id: &SessionId,
        replacing: Option<&SessionId>,
    ) -> MobMachineSignal {
        MobMachineSignal::RecoverMemberSessionBinding {
            agent_identity: member.identity.clone(),
            agent_runtime_id: runtime_id.clone(),
            bridge_session_id: session_id.clone(),
            replacing: replacing.cloned(),
        }
    }

    /// Whether a step's effects authorize an operation owner, lift a mark
    /// or record a release.
    fn authorizes_an_owner_or_lifts_a_mark(effects: &[MobMachineEffect]) -> bool {
        effects.iter().any(|effect| {
            matches!(
                effect,
                MobMachineEffect::SessionProvisionOperationOwnerAuthorized { .. }
                    | MobMachineEffect::MemberOperationOwnerEndedUnmarked { .. }
                    | MobMachineEffect::MemberReleasedFromOperationOwner { .. }
            )
        })
    }

    /// The binding recovery of a marked member is not replay only: the
    /// running actor sends it after the seal. On a sealed mob the move of a
    /// marked member to another session is taken, and what it does is
    /// bounded by the arm: the binding is the session the signal names,
    /// the other member's binding is untouched, the marks and the releases
    /// are as they were, and the step authorizes no operation owner and
    /// lifts no mark; it says the member's operation owner ended.
    #[test]
    fn the_binding_recovery_of_a_marked_member_after_the_seal_authorizes_no_owner() {
        let (mut authority, member, other) = sealed_mob_with_a_marked_and_a_released_member();
        let moved = SessionId("moved-session".to_string());
        let before = authority.state().clone();
        let taken = authority
            .apply_signal(recover_binding(
                &member,
                &member.runtime_id,
                &moved,
                Some(&member.session_id),
            ))
            .expect("the binding recovery of a marked member is taken on a sealed mob");
        let authorized_or_lifted = authorizes_an_owner_or_lifts_a_mark(taken.effects());
        let said_ended = taken.effects().iter().any(|effect| {
            matches!(
                effect,
                MobMachineEffect::SessionProvisionOperationOwnerEnded { agent_identity, session_id }
                    if agent_identity == &member.identity && session_id == &moved
            )
        });
        let said_moved = taken.effects().iter().any(|effect| {
            matches!(
                effect,
                MobMachineEffect::MemberSessionBindingChanged {
                    agent_identity,
                    old_session_id,
                    new_session_id,
                    ..
                } if agent_identity == &member.identity
                    && old_session_id.as_ref() == Some(&member.session_id)
                    && new_session_id.as_ref() == Some(&moved)
            )
        });
        let state = authority.state();
        let marks_unchanged =
            state.member_operation_owner_ended == before.member_operation_owner_ended;
        let releases_unchanged =
            state.member_released_from_owner == before.member_released_from_owner;
        println!(
            "BINDING RECOVERY OF A MARKED MEMBER AFTER THE SEAL | taken | binding {:?} | other \
             member's binding {:?} | marks unchanged={marks_unchanged} | releases \
             unchanged={releases_unchanged} | authorizes an owner or lifts a mark=\
             {authorized_or_lifted} | said ended={said_ended} | said moved={said_moved} | \
             sealed={}",
            state.member_session_bindings.get(&member.identity),
            state.member_session_bindings.get(&other.identity),
            state.boot_plan_sealed
        );
        assert_eq!(
            state.member_session_bindings.get(&member.identity),
            Some(&moved),
            "the binding is the session the signal names"
        );
        assert_eq!(
            state.member_session_bindings.get(&other.identity),
            Some(&other.session_id),
            "the other member's binding is untouched"
        );
        assert!(
            marks_unchanged && marked(&authority, &member),
            "the mark is still there and no other mark is set"
        );
        assert!(
            releases_unchanged && released(&authority, &other) && !released(&authority, &member),
            "the releases are as they were"
        );
        assert!(
            !authorized_or_lifted,
            "the step authorizes no operation owner and lifts no mark"
        );
        assert!(
            said_ended && said_moved,
            "it says the binding moved and the operation owner ended"
        );
        assert!(state.boot_plan_sealed, "the member plan stays sealed");
    }

    /// On the same sealed mob the same signal under another runtime id is
    /// refused and changes nothing: a runtime id nobody holds, and the live
    /// runtime id of the other member (the arm's identity and runtime
    /// guard, the only one of its guards that case fails).
    #[test]
    fn the_binding_recovery_of_a_marked_member_under_another_runtime_is_refused_after_the_seal() {
        let (mut authority, member, other) = sealed_mob_with_a_marked_and_a_released_member();
        let moved = SessionId("moved-session".to_string());
        let before = authority.state().clone();
        let nobodys = AgentRuntimeId("survivor:9".to_string());
        let mut answers = Vec::new();
        for (case, runtime_id) in [
            ("a runtime id nobody holds", &nobodys),
            ("the other member's runtime id", &other.runtime_id),
        ] {
            let answer = authority
                .apply_signal(recover_binding(
                    &member,
                    runtime_id,
                    &moved,
                    Some(&member.session_id),
                ))
                .map(|_| ())
                .map_err(|error| error.to_string());
            answers.push(format!(
                "{case}: {} state unchanged={}",
                match &answer {
                    Ok(()) => "taken".to_string(),
                    Err(error) => format!("refused ({error})"),
                },
                authority.state() == &before
            ));
            assert!(answer.is_err(), "{case}: the recovery is refused");
            assert_eq!(authority.state(), &before, "{case}: nothing changes");
        }
        println!(
            "BINDING RECOVERY UNDER ANOTHER RUNTIME AFTER THE SEAL | {}",
            answers.join(" | ")
        );
        assert!(marked(&authority, &member), "the mark stands");
    }

    /// On the same sealed mob the signal in a binding state the three arms
    /// of a marked member do not admit is refused and changes nothing: a
    /// first binding where the member holds one, and a move that names
    /// another session than the member's as the one it replaces. A signal
    /// that names the member's own session, as a move that changes nothing
    /// or with nothing replaced, is the already-current arm's: it is taken,
    /// changes nothing and says only that the operation owner ended. The
    /// mark is unchanged in every case.
    #[test]
    fn the_binding_recovery_of_a_marked_member_outside_its_arms_changes_nothing_after_the_seal() {
        let (mut authority, member, _other) = sealed_mob_with_a_marked_and_a_released_member();
        let moved = SessionId("moved-session".to_string());
        let stale = SessionId("stale-session".to_string());
        let before = authority.state().clone();
        let mut answers = Vec::new();

        for (case, session_id, replacing) in [
            ("a first binding where one is present", &moved, None),
            (
                "a move that replaces another session than the member's",
                &moved,
                Some(&stale),
            ),
        ] {
            let answer = authority
                .apply_signal(recover_binding(
                    &member,
                    &member.runtime_id,
                    session_id,
                    replacing,
                ))
                .map(|_| ())
                .map_err(|error| error.to_string());
            answers.push(format!(
                "{case}: {} state unchanged={}",
                match &answer {
                    Ok(()) => "taken".to_string(),
                    Err(error) => format!("refused ({error})"),
                },
                authority.state() == &before
            ));
            assert!(answer.is_err(), "{case}: the recovery is refused");
            assert_eq!(authority.state(), &before, "{case}: nothing changes");
        }

        for (case, replacing) in [
            (
                "a move to the member's own session",
                Some(&member.session_id),
            ),
            ("the member's own session with nothing replaced", None),
        ] {
            let taken = authority
                .apply_signal(recover_binding(
                    &member,
                    &member.runtime_id,
                    &member.session_id,
                    replacing,
                ))
                .unwrap_or_else(|error| {
                    panic!("{case}: the already-current arm takes it: {error}")
                });
            let only_says_ended = taken.effects()
                == [MobMachineEffect::SessionProvisionOperationOwnerEnded {
                    agent_identity: member.identity.clone(),
                    session_id: member.session_id.clone(),
                }]
                .as_slice();
            answers.push(format!(
                "{case}: taken, only says the operation owner ended={only_says_ended} state \
                 unchanged={}",
                authority.state() == &before
            ));
            assert!(
                only_says_ended,
                "{case}: the step only says the operation owner ended"
            );
            assert_eq!(authority.state(), &before, "{case}: nothing changes");
        }
        println!(
            "BINDING RECOVERY IN A STATE THE ARMS DO NOT ADMIT AFTER THE SEAL | {}",
            answers.join(" | ")
        );
        assert!(marked(&authority, &member), "the mark stands");
    }
}

#[cfg(test)]
mod peer_id_invariant_rows;
