//! Mob RPC wire contracts.

use super::connection::WireAuthBindingRef;
use super::runtime::WireTurnMetadataOverride;
use super::session::WireContentInput;
use super::supervisor_bridge::BridgeBootstrapToken;
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use meerkat_core::OutputSchema;
use meerkat_core::{
    HandlingMode,
    types::{RenderClass, RenderMetadata, RenderSalience},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

use meerkat_core::{SurfaceMetadata, SurfaceMetadataError};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireMobBackendKind {
    #[default]
    Session,
    External,
}

/// Runtime binding for spawn requests.
///
/// First step toward identity-first mobs. Carries backend-specific binding
/// details at spawn time. `External` requires typed process identity; callers
/// do not supply raw comms peer IDs.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WireRuntimeBinding {
    Session,
    External {
        address: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bootstrap_token: Option<BridgeBootstrapToken>,
        /// Typed Ed25519 signing identity for the external process. The
        /// canonical comms `PeerId` is derived from this key after the wire
        /// boundary, so callers cannot spoof an unrelated raw peer id.
        identity: WireTrustedPeerIdentity,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireMobRuntimeMode {
    #[default]
    AutonomousHost,
    TurnDriven,
}

/// Whether a spawned member's kickoff phases are told to its wired peers:
/// `kickoff_notices` of `mob/spawn` and of a `mob/spawn_many` spec.
///
/// The host states it per spawn. It is recorded with the member, and the
/// member's respawn keeps it. The kickoff itself is the same for both
/// values: the first message runs once, also after a process death, and the
/// member's own status holds the phase.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireMobKickoffNotices {
    /// Each phase of the member's kickoff is sent to every peer wired to it
    /// as a lifecycle notice the receiving agent is shown. The default.
    #[default]
    WiredPeers,
    /// No peer is sent a notice of the member's kickoff.
    Off,
}

/// How a mob member should be launched by `mob/spawn`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum WireMemberLaunchMode {
    Fresh,
    Resume {
        bridge_session_id: String,
    },
    Fork {
        source_member_id: String,
        #[serde(default)]
        fork_context: WireForkContext,
    },
}

/// Conversation history scope used when forking a mob member.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WireForkContext {
    #[default]
    FullHistory,
    LastMessages {
        count: u32,
    },
}

/// Public tool access policy for a spawned member or delegated session fork.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum WireToolAccessPolicy {
    #[default]
    Inherit,
    AllowList(Vec<String>),
    DenyList(Vec<String>),
    /// Read-only intent: only tools their owning dispatcher declares
    /// read-only may execute. Name-independent and fail-closed, so tools that
    /// appear after the launch cannot widen it. The guarantee covers only
    /// dispatcher-traversing tools (see
    /// `meerkat_core::tool_execution_policy`).
    ReadOnly,
}

impl WireToolAccessPolicy {
    /// Lower the closed public wire vocabulary into the core session policy.
    ///
    /// Keeping this conversion at the contract boundary lets schemas and
    /// generated SDKs retain the discriminated union instead of widening the
    /// fork request field to an untyped JSON object.
    #[must_use]
    pub fn into_core(self) -> meerkat_core::ops::ToolAccessPolicy {
        match self {
            Self::Inherit => meerkat_core::ops::ToolAccessPolicy::Inherit,
            Self::AllowList(names) => {
                meerkat_core::ops::ToolAccessPolicy::AllowList(names.into_iter().collect())
            }
            Self::DenyList(names) => {
                meerkat_core::ops::ToolAccessPolicy::DenyList(names.into_iter().collect())
            }
            Self::ReadOnly => meerkat_core::ops::ToolAccessPolicy::ReadOnly,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WireDesiredLocalCallbackTool {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(
    tag = "kind",
    content = "tools",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum WireCallbackToolSetDeclaration {
    Inherit,
    Set(Vec<WireDesiredLocalCallbackTool>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(
    tag = "kind",
    content = "names",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum WireMemberToolAccessConstraint {
    AllowNames(Vec<String>),
    DenyNames(Vec<String>),
    ReadOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(
    tag = "kind",
    content = "constraints",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum WireMemberToolAccessDeclaration {
    Inherit,
    Unrestricted,
    Constraints(Vec<WireMemberToolAccessConstraint>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WireMemberToolDeclaration {
    pub category_overrides: meerkat_core::ToolCategoryOverrides,
    pub callback_tools: WireCallbackToolSetDeclaration,
    pub execution: WireMemberToolAccessDeclaration,
    pub application_policy: meerkat_core::ApplicationToolPolicyBinding,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireIdentityAdoptionPrecondition {
    ExpectedAbsent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireDesiredSessionAuthorityPolicy {
    RequireExisting,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WireDesiredSessionTarget {
    pub session_id: String,
    pub lineage_id: String,
    pub lineage_generation: u64,
    pub authority_policy: WireDesiredSessionAuthorityPolicy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "execution", rename_all = "snake_case", deny_unknown_fields)]
pub enum WireDesiredExecution {
    ControllingSession,
    AnyBoundHostSession,
    PlacedSession {
        host_id: String,
    },
    External {
        address: String,
        identity: WireTrustedPeerIdentity,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WireIdentityProfileMemberDeclaration {
    pub profile_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_override: Option<super::portable_spec::PortableProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_override: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_addressable_override: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<super::supervisor_bridge::WireOpaqueJson>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_instructions: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt_override: Option<super::portable_spec::PortableSystemPrompt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_access_policy: Option<super::portable_spec::WireResolvedToolAccessPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_binding: Option<WireAuthBindingRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_limits: Option<meerkat_core::BudgetLimits>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_mode: Option<WireMobRuntimeMode>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required_env_keys: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required_local_callback_tools: Vec<WireDesiredLocalCallbackTool>,
    pub execution: WireDesiredExecution,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WireDesiredIdentityEdge {
    pub a: String,
    pub b: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireIdentityWiringCustody {
    #[default]
    ExternalManaged,
    IdentityOwned,
}

impl WireIdentityWiringCustody {
    pub const fn is_external_managed(&self) -> bool {
        matches!(self, Self::ExternalManaged)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobAdoptMemberIdentityDeclarationParams {
    pub mob_id: String,
    pub agent_identity: String,
    pub request_id: String,
    pub precondition: WireIdentityAdoptionPrecondition,
    pub declaration_scope: String,
    pub declaration_revision: u64,
    pub session: WireDesiredSessionTarget,
    pub member: WireIdentityProfileMemberDeclaration,
    #[serde(
        default,
        skip_serializing_if = "WireIdentityWiringCustody::is_external_managed"
    )]
    pub wiring_custody: WireIdentityWiringCustody,
    pub owned_wiring: BTreeSet<WireDesiredIdentityEdge>,
    pub convergence: WireIdentityConvergenceMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "outcome", rename_all = "snake_case", deny_unknown_fields)]
pub enum WireIdentityAdoptionOutcome {
    Adopted { desired_revision: u64 },
    PreconditionConflict { actual_revision: u64 },
    RequestConflict { request_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobAdoptMemberIdentityDeclarationResult {
    pub adoption: WireIdentityAdoptionOutcome,
    pub convergence: WireIdentityConvergenceStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WireIdentityConvergenceMode {
    Drain { max_wait_ms: u64 },
    CancelActive,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobMemberToolDeclarationParams {
    pub mob_id: String,
    pub agent_identity: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobApplyMemberToolDeclarationParams {
    pub mob_id: String,
    pub agent_identity: String,
    pub request_id: String,
    pub expected_intent_revision: u64,
    pub declaration: WireMemberToolDeclaration,
    pub convergence: WireIdentityConvergenceMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobResolveIdentityConvergenceBlockParams {
    pub mob_id: String,
    pub agent_identity: String,
    pub request_id: String,
    pub expected_desired_revision: u64,
    pub observed_active_revision: u64,
    pub convergence: WireIdentityConvergenceMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireIdentityConvergenceCondition {
    Pending,
    Reconciling,
    Converged,
    Backoff,
    RepairBlocked,
    Quarantined,
    Tombstoned,
    Suspended,
    DrainBlocked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireIdentityReconcileDecision {
    Backoff,
    RepairBlocked,
    AcquireLease,
    AwaitLease,
    CloseMemberAdmission,
    AwaitMemberDrain,
    DrainBlocked,
    CancelActiveMember,
    SealRetirementProven,
    SealSessionCreationConsumed,
    EnsureSessionAuthority,
    EnsureRuntimeRegistration,
    AwaitExternalBindingCeremony,
    EnsureExternalBindingReceipt,
    EnsureExternalBinding,
    EnsureMemberMaterialization,
    EnsureInitialDeliveryReceipt,
    EnsureInitialDelivery,
    AwaitInitialDelivery,
    ReconcileWiring,
    RetireMemberMaterialization,
    RetireRuntimeRegistration,
    ReleaseSessionAuthority,
    Converged,
    Tombstoned,
    Quarantined,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WireIdentityConvergenceStatus {
    pub agent_identity: String,
    pub desired_intent_revision: Option<u64>,
    pub active_intent_revision: Option<u64>,
    pub decision: Option<WireIdentityReconcileDecision>,
    pub condition: WireIdentityConvergenceCondition,
    pub observed_at_ms: u64,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "outcome", rename_all = "snake_case", deny_unknown_fields)]
pub enum WireMemberToolCommitOutcome {
    Committed { desired_revision: u64 },
    NoChange { desired_revision: u64 },
    RevisionConflict { expected: u64, actual: u64 },
    RequestConflict { request_id: String },
    MemberAbsent,
    InvalidDeclaration { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "outcome", rename_all = "snake_case", deny_unknown_fields)]
pub enum WireIdentityConvergenceResolutionOutcome {
    Resolved {
        desired_revision: u64,
        active_revision: u64,
    },
    DesiredRevisionConflict {
        expected: u64,
        actual: u64,
    },
    ActiveRevisionConflict {
        expected: u64,
        actual: u64,
    },
    NotBlocked,
    MemberAbsent,
    RequestConflict {
        request_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobMemberToolDeclarationResult {
    pub mob_id: String,
    pub agent_identity: String,
    pub desired_intent_revision: u64,
    pub declaration: WireMemberToolDeclaration,
    pub convergence: WireIdentityConvergenceStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobApplyMemberToolDeclarationResult {
    pub commit: WireMemberToolCommitOutcome,
    pub convergence: WireIdentityConvergenceStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobResolveIdentityConvergenceBlockResult {
    pub outcome: WireIdentityConvergenceResolutionOutcome,
    pub convergence: WireIdentityConvergenceStatus,
}

/// Pre-resolved tool filter inherited by a spawned mob member.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum WireToolFilter {
    #[default]
    All,
    Allow(Vec<String>),
    Deny(Vec<String>),
}

/// Tool configuration embedded in a wire mob profile override.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WireMobToolConfig {
    #[serde(default)]
    pub builtins: bool,
    #[serde(default)]
    pub shell: bool,
    #[serde(default)]
    pub comms: bool,
    #[serde(default)]
    pub memory: bool,
    #[serde(default)]
    pub workgraph: bool,
    #[serde(default)]
    pub mob: bool,
    #[serde(default)]
    pub schedule: bool,
    #[serde(default)]
    pub image_generation: bool,
    /// The profile's web search choice: `true` enables web search for its
    /// members' builds, `false` disables it, unset leaves it to the build.
    /// Omitted when unset, for the compatibility reason `read_only` states.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_search: Option<bool>,
    /// Declare the profile read-only: the execution gate admits only tools
    /// their owning dispatcher declares read-only, and a spawn cannot widen
    /// it. Enforcement, not prompt guidance.
    ///
    /// Omitted when false, unlike its sibling toggles: this struct is
    /// `deny_unknown_fields`, so a projection that always carried the key would
    /// be rejected by clients built before the field existed. Emitting it only
    /// when a profile actually declares read-only keeps old clients working and
    /// makes the new-intent case fail closed and loudly instead of silently.
    #[serde(default, skip_serializing_if = "read_only_is_false")]
    pub read_only: bool,
    /// Tool names members of the profile may not execute although their
    /// families are enabled. Enforcement like `read_only`; omitted when empty
    /// for the same compatibility reason.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deny: Vec<String>,
    #[serde(default)]
    pub mcp: Vec<String>,
    /// The member tool grant gate: the built-in tool families and tool
    /// names members of the profile mount hidden and refused until a live
    /// scoped tool grant opens them. Omitted when empty, for the same
    /// compatibility reason as `read_only`: a gated profile sent to an older
    /// server is refused there, never read ungated.
    #[serde(
        default,
        skip_serializing_if = "crate::wire::WireGrantGatedTools::is_empty"
    )]
    pub grant_gated: crate::wire::WireGrantGatedTools,
    /// Whether the profile gives its members that are placed on another host
    /// the four work order tools of a placed member. Omitted when false, for
    /// the same compatibility reason as `read_only`.
    #[serde(default, skip_serializing_if = "read_only_is_false")]
    pub placed_work_orders: bool,
}

fn read_only_is_false(value: &bool) -> bool {
    !*value
}

/// Profile fields that win over durable session metadata on resume.
///
/// Wire twin of `meerkat_mob::ResumeOverrideField`; closed snake_case
/// vocabulary, parsed fail-closed at the wire boundary.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireMobResumeOverrideField {
    Model,
    Provider,
    ProviderParams,
    // The profile decides a resumed member's provider-neutral reasoning
    // effort level: the level its `provider_params` name, or none.
    ReasoningEffort,
}

/// Profile override for `mob/spawn`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WireMobProfile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_fallback: Option<meerkat_core::config::ModelFallbackConfig>,
    pub model: String,
    /// Explicit typed provider for the profile model (closed vocabulary,
    /// fail-closed at the wire boundary).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<meerkat_core::Provider>,
    /// Durable self-hosted server binding for configured self-hosted aliases.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub self_hosted_server_id: Option<String>,
    /// Configured default provider for `Auto` image-generation targets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_generation_provider: Option<meerkat_core::Provider>,
    /// Per-profile auto-compaction threshold override (tokens, non-zero).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_compact_threshold: Option<std::num::NonZeroU64>,
    /// Profile fields that win over durable session metadata on resume.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resume_overrides: Vec<WireMobResumeOverrideField>,
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub tools: WireMobToolConfig,
    #[serde(default)]
    pub peer_description: String,
    #[serde(default)]
    pub external_addressable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<WireMobBackendKind>,
    #[serde(default)]
    pub runtime_mode: WireMobRuntimeMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_inline_peer_notifications: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_params: Option<crate::wire::runtime::WireProviderParamsOverride>,
    /// Spawn this profile's members as durable workers, which a mob without
    /// persistent sessions refuses. Omitted means false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub durable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobOrchestratorInput {
    pub profile: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum MobSkillSourceInput {
    Inline { content: String },
    Path { path: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobRoleWiringRuleInput {
    pub a: String,
    pub b: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobWiringRulesInput {
    #[serde(default)]
    pub auto_wire_orchestrator: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub role_wiring: Vec<MobRoleWiringRuleInput>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobToolConfigInput {
    #[serde(default)]
    pub builtins: bool,
    #[serde(default)]
    pub shell: bool,
    #[serde(default)]
    pub comms: bool,
    #[serde(default)]
    pub memory: bool,
    #[serde(default)]
    pub workgraph: bool,
    #[serde(default)]
    pub mob: bool,
    #[serde(default)]
    pub schedule: bool,
    #[serde(default)]
    pub image_generation: bool,
    /// Web search for members of the profile: `true` enables it for their
    /// builds (the provider's own search where it serves the member, else
    /// the ordinary `web_search` tool, or a failed build where that tool is
    /// needed and cannot be provided), `false` disables it, and unset leaves
    /// it to the build as before the key existed. A spawn's own web search
    /// override wins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_search: Option<bool>,
    /// Declare the profile read-only: the execution gate admits only tools
    /// their owning dispatcher declares read-only, and a spawn cannot widen
    /// it. Enforcement, not prompt guidance.
    #[serde(default)]
    pub read_only: bool,
    /// Tool names members of the profile may not execute although their
    /// families are enabled. Enforcement like `read_only`; each name must
    /// belong to the profile's composed tool families.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deny: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp: Vec<String>,
    /// Host tool bundles this profile opts into. Only an inline profile of a
    /// child mob (one a member creates with `mob_create`) may name them, and
    /// only bundles the host offers to child mobs; any other name, an empty
    /// name or a repeated one is refused as an argument error. The opt-in is
    /// kept with the definition. Each build mounts the opted bundles the host
    /// still offers and withholds the rest.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bundles: Vec<String>,
    /// The member tool grant gate: the built-in tool families and tool
    /// names members of the profile mount hidden and refused until a live
    /// scoped tool grant opens them. A member's gate is its own profile's
    /// joined with its role's current gate. Leave a gated family's switch
    /// off: the gate mounts it, and an older server keeps it off.
    #[serde(
        default,
        skip_serializing_if = "crate::wire::WireGrantGatedTools::is_empty"
    )]
    pub grant_gated: crate::wire::WireGrantGatedTools,
    /// Give the members of the profile that are placed on another host the
    /// four work order tools of a placed member (`workgraph_order_pending`,
    /// `workgraph_order_get`, `workgraph_order_accept` and
    /// `workgraph_order_decline`). The role's profile in the mob's
    /// definition decides: a spawn's own profile is not asked, and can
    /// switch the tools neither on nor off. It
    /// changes nothing for a member on the controlling host; the member host
    /// has to serve the tools as well, and the mob needs a WorkGraph
    /// service. Omitted when false: an older server refuses a profile that
    /// states it, and never reads it as off.
    #[serde(default, skip_serializing_if = "read_only_is_false")]
    pub placed_work_orders: bool,
}

/// Profile binding input: either an inline profile or a realm profile reference.
///
/// Not `Eq`: `Inline(MobProfileInput)` transitively carries float provider
/// params (`temperature`, `top_p`) so `Eq` cannot be derived without
/// losing fidelity.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[allow(clippy::large_enum_variant)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged, deny_unknown_fields)]
pub enum MobProfileBindingInput {
    /// Reference to a realm-scoped profile.
    RealmRef {
        /// Name of the realm profile.
        realm_profile: String,
    },
    /// Inline profile definition.
    Inline(MobProfileInput),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobProfileInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_fallback: Option<meerkat_core::config::ModelFallbackConfig>,
    pub model: String,
    /// Explicit typed provider for the profile model (closed vocabulary,
    /// fail-closed at the wire boundary).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<meerkat_core::Provider>,
    /// Durable self-hosted server binding for configured self-hosted aliases.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub self_hosted_server_id: Option<String>,
    /// Configured default provider for `Auto` image-generation targets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_generation_provider: Option<meerkat_core::Provider>,
    /// Per-profile auto-compaction threshold override (tokens, non-zero).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_compact_threshold: Option<std::num::NonZeroU64>,
    /// Profile fields that win over durable session metadata on resume.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resume_overrides: Vec<WireMobResumeOverrideField>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<String>,
    #[serde(default)]
    pub tools: MobToolConfigInput,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub peer_description: String,
    #[serde(default)]
    pub external_addressable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<WireMobBackendKind>,
    #[serde(default)]
    pub runtime_mode: WireMobRuntimeMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_inline_peer_notifications: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<OutputSchema>,
    /// Non-`Eq` field: `WireProviderParamsOverride` contains float scalars
    /// (`temperature`, `top_p`) so the struct can't derive `Eq` without
    /// losing fidelity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_params: Option<crate::wire::runtime::WireProviderParamsOverride>,
    /// Spawn this profile's members as durable workers, which a mob without
    /// persistent sessions refuses. Omitted means false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub durable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobExternalBackendConfigInput {
    pub address_base: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supervisor_bridge: Option<MobSupervisorBridgeEndpointConfigInput>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobSupervisorBridgeEndpointConfigInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bind_address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advertised_address: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobBackendConfigInput {
    #[serde(default)]
    pub default: WireMobBackendKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external: Option<MobExternalBackendConfigInput>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MobDispatchModeInput {
    #[default]
    FanOut,
    OneToOne,
    FanIn,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MobCollectionPolicyInput {
    #[default]
    All,
    Any,
    Quorum {
        n: u8,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MobDependencyModeInput {
    #[default]
    All,
    Any,
}

/// Explicit step output format. Omitting `output_format` on a step is
/// meaningful — the definition layer resolves a schema-aware default (`json`
/// when the step declares `expected_schema_ref`, `text` otherwise) — so the
/// wire shape keeps "omitted" representable instead of baking in a default.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MobStepOutputFormatInput {
    Json,
    Text,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum MobConditionExprInput {
    Eq { path: String, value: Value },
    In { path: String, values: Vec<Value> },
    Gt { path: String, value: Value },
    Lt { path: String, value: Value },
    And { exprs: Vec<MobConditionExprInput> },
    Or { exprs: Vec<MobConditionExprInput> },
    Not { expr: Box<MobConditionExprInput> },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobFrameSpecInput {
    pub nodes: BTreeMap<String, MobFlowNodeInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MobFlowNodeInput {
    Step(MobFrameStepInput),
    RepeatUntil(MobRepeatUntilInput),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobFrameStepInput {
    pub step_id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub depends_on_mode: MobDependencyModeInput,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Tolerance for this node's failure; omitted means `escalate`.
    #[serde(default)]
    pub failure_policy: MobFlowNodeFailurePolicyInput,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobRepeatUntilInput {
    pub loop_id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub depends_on_mode: MobDependencyModeInput,
    pub body: MobFrameSpecInput,
    pub until: MobConditionExprInput,
    pub max_iterations: u32,
    /// Tolerance for this loop node's failure; omitted means `escalate`.
    #[serde(default)]
    pub failure_policy: MobFlowNodeFailurePolicyInput,
}

/// Authored tolerance for a flow node's failure.
///
/// `Escalate` (the default) classifies the enclosing frame Failed when the node
/// fails. `Continue` keeps the recorded node/step failure but lets the frame
/// classify on the remaining nodes.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MobFlowNodeFailurePolicyInput {
    #[default]
    Escalate,
    Continue,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobFlowStepInput {
    pub role: String,
    pub message: WireContentInput,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub dispatch_mode: MobDispatchModeInput,
    #[serde(default)]
    pub collection_policy: MobCollectionPolicyInput,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<MobConditionExprInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_schema_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default)]
    pub depends_on_mode: MobDependencyModeInput,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_tools: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_tools: Option<Vec<String>>,
    /// Tolerance for this step's failure once compiled into the root frame;
    /// omitted means `escalate`.
    #[serde(default)]
    pub failure_policy: MobFlowNodeFailurePolicyInput,
    /// Explicit output format; omitted resolves schema-aware at the
    /// definition layer (`json` with `expected_schema_ref`, `text` without).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_format: Option<MobStepOutputFormatInput>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobFlowSpecInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub steps: BTreeMap<String, MobFlowStepInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<MobFrameSpecInput>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MobPolicyModeInput {
    #[default]
    Advisory,
    Strict,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobTopologyRuleInput {
    pub from_role: String,
    pub to_role: String,
    pub allowed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobTopologySpecInput {
    pub mode: MobPolicyModeInput,
    pub rules: Vec<MobTopologyRuleInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobSupervisorSpecInput {
    pub role: String,
    pub escalation_threshold: u32,
    /// Declared escalation turn timeout in milliseconds. Absent means the
    /// runtime default applies (mirrors the domain `SupervisorSpec` owner).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escalation_turn_timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobLimitsSpecInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_flow_duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_step_retries: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_orphaned_turns: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel_grace_timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_active_nodes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_active_frames: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_frame_depth: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum MobSpawnPolicyInput {
    None,
    Auto {
        profile_map: BTreeMap<String, String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobEventRouterConfigInput {
    #[serde(default = "default_event_router_buffer_size")]
    pub buffer_size: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_patterns: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclude_patterns: Option<Vec<String>>,
}

const fn default_event_router_buffer_size() -> usize {
    256
}

/// Public mob definition input for `mob/create`.
///
/// This mirrors the public creation contract shape. Runtime-owned lifecycle and
/// bookkeeping fields such as internal owner/runtime bindings,
/// `session_cleanup_policy`, `is_implicit`, and internal-only profile tool
/// bundles are intentionally not part of this schema.
///
/// Not `Eq`: `profiles` transitively carries float provider params.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobDefinitionInput {
    #[serde(default)]
    pub runtime: WireMobRuntimeConfig,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orchestrator: Option<MobOrchestratorInput>,
    pub profiles: BTreeMap<String, MobProfileBindingInput>,
    /// Mob-scoped custom model registry entries (`[models.<id>]`). Reuses the
    /// typed config owner so one definition feeds provider inference,
    /// compaction scaling, capability gates, and call timeouts.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub models: BTreeMap<String, meerkat_core::config::CustomModelConfig>,
    /// Mob-level default provider for `Auto` image-generation targets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_generation_provider: Option<meerkat_core::Provider>,
    #[serde(default)]
    pub wiring: MobWiringRulesInput,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub skills: BTreeMap<String, MobSkillSourceInput>,
    #[serde(default)]
    pub backend: MobBackendConfigInput,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub flows: BTreeMap<String, MobFlowSpecInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topology: Option<MobTopologySpecInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supervisor: Option<MobSupervisorSpecInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<MobLimitsSpecInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spawn_policy: Option<MobSpawnPolicyInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_router: Option<MobEventRouterConfigInput>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct WireMobRuntimeConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_fallback: Option<meerkat_core::config::ModelFallbackConfig>,
}

/// Request payload for `mob/create`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobCreateParams {
    pub definition: MobDefinitionInput,
}

/// Response payload for `mob/create`.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobCreateResult {
    pub mob_id: String,
    /// The mob's callback claim token, returned once, to the mob's creator:
    /// another connection takes the mob's callback route
    /// (`mob/claim_callback_route`) only by presenting it, and the mob keeps
    /// only its SHA-256. Bearer authority: keep it secret and never log it.
    pub claim_token: String,
}

impl std::fmt::Debug for MobCreateResult {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MobCreateResult")
            .field("mob_id", &self.mob_id)
            .field("claim_token", &"[REDACTED]")
            .finish()
    }
}

/// Shared request payload for mob methods that address a mob by id.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobIdParams {
    pub mob_id: String,
}

/// Shared request payload for mob methods that address one member by identity.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobMemberParams {
    pub mob_id: String,
    pub agent_identity: String,
}

/// Lifecycle status of a mob on the wire. Mirrors
/// `meerkat_mob::runtime::MobState` so surfaces report mob lifecycle through a
/// closed type rather than re-deriving meaning from free-form status text.
///
/// Variants serialize to their PascalCase names (`"Creating"`, `"Running"`,
/// ...) to match the canonical `MobState::as_str()` projection that producers
/// emit on the wire.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum WireMobLifecycleStatus {
    Creating,
    Running,
    Stopped,
    Completed,
    Destroyed,
}

/// One active mob row returned by `mob/list`.
///
/// `failure` present means the mob's actor has stopped; `status` is the last
/// machine phase. The actor admits no command until a restart recovers the
/// mob from its durable state.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobStatusResult {
    pub mob_id: String,
    /// The last machine phase the mob's actor published.
    pub status: WireMobLifecycleStatus,
    /// Present means the mob's actor has stopped; `status` is the last
    /// machine phase. Why the actor stopped, typed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<WireMobLifecycleFailure>,
}

/// Why a mob's actor has stopped, on a `mob/list` row: the fields a failed
/// `mob/spawn_many` row carries.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireMobLifecycleFailure {
    /// The mob failure cause, as the mob's machine classifies it.
    pub cause: MobSpawnManyFailureCause,
    pub message: String,
    /// Stable classification supplied by the canonical failure owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<crate::ErrorCode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_data: Option<Value>,
}

/// Response payload for `mob/list`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobListResult {
    pub mobs: Vec<MobStatusResult>,
    /// The persisted mobs whose stores did not restore, kept quarantined.
    /// A mob id is in `mobs` or here, never in both. Absent when there are
    /// none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quarantined: Vec<WireQuarantinedMob>,
}

/// One quarantined persisted mob on `mob/list`: its store did not restore
/// and is kept exactly as found, with no actor. A lookup of its id answers
/// the `mob_quarantined` refusal this row carries (`message`, `code`,
/// `structured_data`); `mob/restore_retry` re-attempts its restore.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireQuarantinedMob {
    pub mob_id: String,
    /// Why the store is quarantined.
    pub class: WireMobQuarantineClass,
    /// Whether a later attempt may restore it with no repair (a store that
    /// could not serve now): the next call that addresses the mob by id
    /// re-attempts its restore.
    pub retryable: bool,
    /// A re-attempt of its restore is in flight.
    #[serde(default)]
    pub retrying: bool,
    /// Re-attempts of its restore that ended since the server quarantined
    /// it.
    #[serde(default)]
    pub attempts: u64,
    /// The refusal a lookup of the mob answers, with the failure its last
    /// restore attempt met.
    pub message: String,
    /// The code a lookup of the mob answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<crate::ErrorCode>,
    /// The structured data a lookup of the mob answers
    /// (`kind: "mob_quarantined"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_data: Option<Value>,
}

/// Why a persisted mob store is quarantined. The vocabulary may grow: a
/// class this version does not know reads as [`Self::Unknown`] with the
/// value as it was sent, and is written back the same.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(from = "String", into = "String")]
#[non_exhaustive]
pub enum WireMobQuarantineClass {
    /// A store could not serve a read the restore needed now; a later
    /// attempt may pass with no repair.
    StoreUnavailable,
    /// The mob's store, or stored state its restore needs, cannot be
    /// opened, read or decoded.
    StoreUnreadable,
    /// The restore refused the store for another typed reason, such as
    /// records that disagree among themselves.
    ResumeRefused,
    /// A class this version does not know, as it was sent.
    Unknown(String),
}

impl WireMobQuarantineClass {
    /// The value on the wire.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::StoreUnavailable => "store_unavailable",
            Self::StoreUnreadable => "store_unreadable",
            Self::ResumeRefused => "resume_refused",
            Self::Unknown(raw) => raw,
        }
    }
}

impl From<String> for WireMobQuarantineClass {
    fn from(raw: String) -> Self {
        match raw.as_str() {
            "store_unavailable" => Self::StoreUnavailable,
            "store_unreadable" => Self::StoreUnreadable,
            "resume_refused" => Self::ResumeRefused,
            _ => Self::Unknown(raw),
        }
    }
}

impl From<WireMobQuarantineClass> for String {
    fn from(class: WireMobQuarantineClass) -> Self {
        match class {
            WireMobQuarantineClass::Unknown(raw) => raw,
            known => known.as_str().to_owned(),
        }
    }
}

/// The schema of the quarantine class vocabulary: the values this version
/// knows. A reader accepts any other string as unknown.
#[cfg(feature = "schema")]
mod quarantine_class_schema {
    /// Why a persisted mob store is quarantined. The vocabulary may grow: a
    /// reader surfaces a class it does not know instead of refusing it.
    #[derive(schemars::JsonSchema)]
    #[schemars(rename_all = "snake_case")]
    #[allow(dead_code)]
    pub(super) enum WireMobQuarantineClass {
        /// A store could not serve a read the restore needed now; a later
        /// attempt may pass with no repair.
        StoreUnavailable,
        /// The mob's store, or stored state its restore needs, cannot be
        /// opened, read or decoded.
        StoreUnreadable,
        /// The restore refused the store for another typed reason.
        ResumeRefused,
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for WireMobQuarantineClass {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "WireMobQuarantineClass".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        <quarantine_class_schema::WireMobQuarantineClass as schemars::JsonSchema>::json_schema(
            generator,
        )
    }
}

/// How a `mob/restore_retry` ended. A re-attempt that fails answers the
/// `mob_quarantined` refusal instead.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireMobRestoreRetryOutcome {
    /// The mob resumed and is managed.
    Restored,
    /// The mob is a child held before activation until its owner resolves.
    Held,
    /// The store held no mob any more and was swept, or the child was torn
    /// down with its archived owner.
    Settled,
    /// The mob was not quarantined: it is managed or held.
    NotQuarantined,
}

/// Response payload for `mob/restore_retry`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobRestoreRetryResult {
    pub mob_id: String,
    /// How the re-attempt of the mob's restore ended.
    pub outcome: WireMobRestoreRetryOutcome,
}

/// The open form of a growing vocabulary's schema: the words the derived
/// schema lists, and any other string. A known word matches its own
/// alternative and the plain string one, so the alternatives are `anyOf`.
/// A derived schema that lists its words in another way is left as it was
/// derived: no vocabulary of the macro below has one.
#[cfg(feature = "schema")]
fn open_vocabulary_schema(mut known: schemars::Schema) -> schemars::Schema {
    let object = known.ensure_object();
    if let Some(serde_json::Value::Array(mut words)) = object.remove("oneOf") {
        words.push(serde_json::json!({
            "description": "A word this version does not know, as it was sent.",
            "type": "string"
        }));
        object.insert("anyOf".to_owned(), serde_json::Value::Array(words));
    }
    known
}

/// A vocabulary of the wire that may grow: a closed list of the words this
/// version knows, and a carrier for any other word. A word this version
/// does not know decodes as `Unrecognized` with the value as it was sent
/// and is written back the same, so a reader built on an older version
/// keeps the answer instead of failing it. The schema lists the known words
/// and accepts any other string, so a reader generated from it keeps such a
/// word too.
macro_rules! tolerant_wire_vocabulary {
    (
        $(#[$meta:meta])*
        pub enum $name:ident, schema $schema_mod:ident {
            $( $(#[$variant_meta:meta])* $variant:ident => $word:literal, )+
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
        #[serde(from = "String", into = "String")]
        #[non_exhaustive]
        pub enum $name {
            $( $(#[$variant_meta])* $variant, )+
            /// A word this version does not know, as it was sent.
            Unrecognized(String),
        }

        impl $name {
            /// The value on the wire.
            #[must_use]
            pub fn as_str(&self) -> &str {
                match self {
                    $( Self::$variant => $word, )+
                    Self::Unrecognized(raw) => raw,
                }
            }
        }

        impl From<String> for $name {
            fn from(raw: String) -> Self {
                match raw.as_str() {
                    $( $word => Self::$variant, )+
                    _ => Self::Unrecognized(raw),
                }
            }
        }

        impl From<$name> for String {
            fn from(word: $name) -> Self {
                match word {
                    $name::Unrecognized(raw) => raw,
                    known => known.as_str().to_owned(),
                }
            }
        }

        // The schema of the vocabulary: the words this version knows, and
        // any other string, which a reader keeps as a word it does not know.
        #[cfg(feature = "schema")]
        mod $schema_mod {
            $(#[$meta])*
            #[derive(schemars::JsonSchema)]
            #[schemars(rename_all = "snake_case")]
            #[allow(dead_code)]
            pub(super) enum $name {
                $( $(#[$variant_meta])* $variant, )+
            }
        }

        #[cfg(feature = "schema")]
        impl schemars::JsonSchema for $name {
            fn schema_name() -> std::borrow::Cow<'static, str> {
                stringify!($name).into()
            }

            fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
                open_vocabulary_schema(
                    <$schema_mod::$name as schemars::JsonSchema>::json_schema(generator),
                )
            }
        }
    };
}

tolerant_wire_vocabulary! {
    /// Where a mob stands, as `mob/standing` answers it. The first six words
    /// are a served mob's, from what its actor observed; the others say why
    /// the mob is not served, and none of them means idle. Two of the first
    /// six are also given without counts from the host's own record of a
    /// mob that has no actor to ask: see `finished` and `stopped`. Only
    /// `idle` says idle: a quiet running mob whose evidence was not all read
    /// reads `unknown`. The vocabulary may grow: a reader keeps a word it
    /// does not know and treats it as unknown, never as idle.
    pub enum WireMobStanding, schema mob_standing_schema {
        /// Work is in flight or owed in the mob.
        Busy => "busy",
        /// A running mob with admission open in which nothing is in flight:
        /// every piece of evidence the observation reads was read, was
        /// empty, and held still while it was read. It covers the mob's own
        /// admission and nothing outside it (a schedule that is due, a
        /// delivery another owner holds for a member, the mobs its members
        /// created), and the mob may be busy again when the caller next
        /// acts. An answer that carries `composed` covers the mobs the
        /// mob's members own on the same host too.
        Idle => "idle",
        /// The mob has finished and takes no more work; `reason` says how.
        /// Also given, with `destroyed` and no counts, for an id whose mob
        /// this host process destroyed, until the process restarts.
        Finished => "finished",
        /// The mob's admission is closed and this actor takes no more work;
        /// `reason` says why. Closed is not finished.
        Closed => "closed",
        /// The mob is stopped: paused until it is resumed. Also given, with
        /// no counts, for a mob that is not loaded when the host's record of
        /// it says it is stopped.
        Stopped => "stopped",
        /// Nothing was counted in flight, but the read cannot say that the
        /// mob is idle; `causes` names each piece of evidence it could not
        /// read, could not validate or found lost.
        Unknown => "unknown",
        /// The mob's idle unload is admitted and not answered yet: its actor
        /// may still answer busy.
        Unloading => "unloading",
        /// A child mob held before activation, until its owner resolves.
        Held => "held",
        /// The mob's store did not restore and is kept quarantined.
        Quarantined => "quarantined",
        /// The mob is known and not loaded; this read loads nothing. A mob
        /// that completed and was then unloaded reads this: finished is told
        /// only while the mob is loaded or, for a destroy, until the host
        /// process restarts. A stopped mob reads this until the host has
        /// read its store's stop.
        Dormant => "dormant",
        /// The mob's one load is in flight.
        Loading => "loading",
        /// Another actor serves the mob by now: ask again.
        Changed => "changed",
        /// The host has not read every mob it holds yet: a mob of this id
        /// may exist.
        SetIncomplete => "set_incomplete",
        /// The host has no mob of this id. An id whose create is in flight
        /// reads this until the mob is there, and so does a mob that was
        /// destroyed before the host process last started.
        Absent => "absent",
    }
}

tolerant_wire_vocabulary! {
    /// How a mob finished (`completed`, `destroyed`) or why its admission
    /// closed (every other word). The vocabulary may grow: a reader keeps a
    /// word it does not know.
    pub enum WireMobStandingReason, schema mob_standing_reason_schema {
        /// Finished: the mob completed.
        Completed => "completed",
        /// Finished: the mob was destroyed. Closed: its destroy is admitted
        /// and not complete yet.
        Destroyed => "destroyed",
        /// Closed: an explicit idle close found the mob idle.
        IdleClose => "idle_close",
        /// Closed: the last public owner released the mob and it was then
        /// idle.
        LastOwnerReleased => "last_owner_released",
        /// Closed: the embedder stood the mob down.
        StandDown => "stand_down",
        /// Closed: the mob admitted a shutdown.
        Shutdown => "shutdown",
        /// Closed: the actor stopped because a durable write's outcome
        /// stayed uncertain or its recovery failed.
        DurabilityFailStop => "durability_fail_stop",
        /// Closed: the actor task ended without its loop returning.
        ActorLost => "actor_lost",
        /// Closed: a dispatch failure stopped the actor.
        DispatchFailed => "dispatch_failed",
    }
}

tolerant_wire_vocabulary! {
    /// One piece of evidence an observation of a quiet mob could not read,
    /// could not validate or found lost, so that it answers `unknown`
    /// instead of idle. An `unknown` an observation gives names at least
    /// one. The vocabulary may grow: a reader keeps a cause it does not
    /// know.
    pub enum WireMobUnknownCause, schema mob_unknown_cause_schema {
        /// The mob has no runtime to ask about its members' work.
        NoRuntimeAdapter => "no_runtime_adapter",
        /// Members are placed on another host, whose work is not read.
        MembersPlaced => "members_placed",
        /// A member's session is not registered with the runtime of this
        /// process, and its store did not say in time whether it holds
        /// durable work.
        SessionsNotReadable => "sessions_not_readable",
        /// A member's inbox could not be read.
        MemberInboxUnread => "member_inbox_unread",
        /// The mob handed an item to a member's inbox (a peer message, a
        /// notice, an injected event) and what became of it can no longer
        /// be read.
        PeerDeliveryUnconfirmed => "peer_delivery_unconfirmed",
        /// The evidence moved while it was read, on every attempt of the
        /// observation.
        Unstable => "unstable",
        /// A member's runtime work could not be read without waiting, or
        /// was not complete.
        MemberWorkUnvalidated => "member_work_unvalidated",
        /// A task the mob owned ended without settling its work: what it
        /// carried is lost from view.
        DetachedWorkLost => "detached_work_lost",
        /// The mob aborted a task of its own while it kept running, and
        /// what that task had started in a member's runtime is not held by
        /// anything the observation reads.
        AbortedTaskLeftWork => "aborted_task_left_work",
        /// Which removed session actors are still exiting could not be
        /// read, or one is still exiting under a session this mob never
        /// bound.
        SessionExitUnread => "session_exit_unread",
        /// A member's live channel work is not vouched for: the replay of
        /// the rows a closed live channel left did not end cleanly (a row
        /// of the closed channel is not in the transcript, or whether
        /// every row landed is not known), or that replay is still
        /// outstanding for a member that has gone dormant. While a live
        /// channel is open, or its replay runs under a member hosted
        /// here, the mob reads busy. A live channel that closed cleanly
        /// leaves no cause. The cause follows the live channel admitted
        /// last on the session: a replay that did not end cleanly stands
        /// until another live channel is admitted there (what that
        /// channel's own close leaves then decides) or the session is
        /// registered anew.
        LiveChannelUnread => "live_channel_unread",
        /// The last scan of the remote turn intents could not read its
        /// store.
        RemoteTurnIntentsUnread => "remote_turn_intents_unread",
        /// A member's previous attachment was still stopping when this
        /// actor took the member over.
        PreviousAttachmentCleanup => "previous_attachment_cleanup",
        /// A member's resume failed after its inputs were requeued, and its
        /// run state has not been read again since.
        InputsOwedToNoRegistration => "inputs_owed_to_no_registration",
        /// The observation did not make its full read of the members: the
        /// mob was not quiet when the observation began. Ask again.
        ScanNotRun => "scan_not_run",
        /// A session of this mob seats a member of another mob (one a
        /// member of this mob created or owns), whose work is not read.
        OwnedMobMembersUnread => "owned_mob_members_unread",
        /// The mob holds a member as seated whose operation its owner's
        /// registry does not hold as running or in flight.
        MemberOperationMissing => "member_operation_missing",
        /// The mob's actor did not answer the observation within the
        /// surface's bound: it may be inside a long command.
        ObservationTimedOut => "observation_timed_out",
        /// The mob's actor refused the observation or could not be asked
        /// (it is shutting down, or it is gone). `mob/standing` answers an
        /// error only for the read's own refusals: a caller without the
        /// list scope, or a host that is standing down.
        ObservationFailed => "observation_failed",
        /// The surface does not tell this caller where the mob stands:
        /// the caller is not entitled to every member a mob's standing
        /// is read from (the mob's own members, or those of a mob its
        /// members own). Answered only by a host surface that tells its
        /// callers apart, as the one cause and without counts, whatever
        /// those members are doing. Such a surface may give it to a
        /// whole class of callers, whatever the mob holds. Core's own
        /// surfaces (`mob/standing` and the agent tools) never answer it.
        MembersNotVisible => "members_not_visible",
    }
}

/// The four counts an idle close reads, as diagnostics of a `mob/standing`
/// answer. All four at zero is not by itself idle: `standing` says.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WireMobStandingCounts {
    /// Roster changes in flight: spawns, retirements, respawns.
    pub roster_transitions: u64,
    /// Member turns and flow runs in flight or accepted.
    pub runs: u64,
    /// Commands parked before their admission.
    pub parked_admission: u64,
    /// Foreground owners of the mob.
    pub foreground_owners: u64,
}

impl WireMobStandingCounts {
    /// The four counts, member by member. The struct may gain members:
    /// outside this crate it is built here, never by a literal.
    #[must_use]
    pub fn new(
        roster_transitions: u64,
        runs: u64,
        parked_admission: u64,
        foreground_owners: u64,
    ) -> Self {
        Self {
            roster_transitions,
            runs,
            parked_admission,
            foreground_owners,
        }
    }
}

/// The mark of a standing the host composed, and the mob's own answer
/// beside it.
///
/// A mob's actor reads its own members and nothing outside them: while a
/// member of the mob owns a mob with seated members, the actor answers
/// `unknown` with the one cause `owned_mob_members_unread`. A host that
/// serves the mob can read it together with the mobs its members own or
/// created and answer `idle` or `busy` over all of them. Such an answer
/// carries this mark, and an answer that is the mob's own, as its actor
/// observed it, never does. The mark holds what the mob's own observation
/// said, so the answer keeps both: `unknown` with that cause, or `idle`
/// once the sessions that seated those members were registered anew (the
/// mob was unloaded and loaded again, or the host restarted). It stands
/// only beside a composed `idle` or `busy`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WireMobStandingComposed {
    /// Where the mob stands by its own actor's observation alone.
    pub own_standing: WireMobStanding,
    /// The causes of that own answer. They are not causes of the answer
    /// that carries the mark: a composed answer has no `causes` of its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub own_causes: Vec<WireMobUnknownCause>,
}

impl WireMobStandingComposed {
    /// The mark, member by member. The struct may gain members: outside
    /// this crate it is built here, never by a literal.
    #[must_use]
    pub fn new(own_standing: WireMobStanding, own_causes: Vec<WireMobUnknownCause>) -> Self {
        Self {
            own_standing,
            own_causes,
        }
    }
}

/// Response payload for `mob/standing`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct MobStandingResult {
    pub mob_id: String,
    /// Where the mob stands.
    pub standing: WireMobStanding,
    /// For `finished`, how; for `closed`, why. Absent otherwise, and for a
    /// reason this vocabulary does not name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<WireMobStandingReason>,
    /// For `unknown`: each piece of evidence the observation could not
    /// read, could not validate or found lost.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub causes: Vec<WireMobUnknownCause>,
    /// The idle close's four counts. Present when the mob's actor answered.
    /// They are the asked mob's own, also in a composed answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counts: Option<WireMobStandingCounts>,
    /// Present exactly when the host composed `standing` over the mobs the
    /// mob's members own or created. Absent otherwise: `standing` is then
    /// the mob's own answer, with one exception. `unknown` with the one
    /// cause `owned_mob_members_unread` is also the host's word for a mob
    /// that reads `idle` by itself while a mob one of its members created
    /// could not be read together with it (it is not loaded, for one); it
    /// has the form of the mob's own answer and no mark.
    /// A reader that does not know this member reads the answer without
    /// it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composed: Option<WireMobStandingComposed>,
}

impl MobStandingResult {
    /// The answer, member by member. The struct may gain members: outside
    /// this crate it is built here, never by a literal.
    #[must_use]
    pub fn new(
        mob_id: String,
        standing: WireMobStanding,
        reason: Option<WireMobStandingReason>,
        causes: Vec<WireMobUnknownCause>,
        counts: Option<WireMobStandingCounts>,
        composed: Option<WireMobStandingComposed>,
    ) -> Self {
        Self {
            mob_id,
            standing,
            reason,
            causes,
            counts,
            composed,
        }
    }
}

/// Request payload for `mob/spawn`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobSpawnParams {
    pub mob_id: String,
    pub profile: String,
    pub agent_identity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_message: Option<WireContentInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_mode: Option<WireMobRuntimeMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<WireMobBackendKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_instructions: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<WireRuntimeBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_env: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_wire_parent: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_mode: Option<WireMemberLaunchMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_access_policy: Option<WireToolAccessPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inherited_tool_filter: Option<WireToolFilter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub override_profile: Option<WireMobProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_override: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_binding: Option<WireAuthBindingRef>,
    /// Requested placement host ref (comms `PeerId` string — the
    /// `MemberOperatorSpawnSpec.placement` representation); `None` places
    /// on the controlling host (§7.3 default). Admission is machine-owned
    /// (`ResolveSpawnMemberAdmission` host-bound/capability arms), never a
    /// surface-side check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<String>,
    /// Whether the phases of the member's kickoff are told to its wired
    /// peers. Omitted means `wired_peers`, as before this member existed.
    /// `off` sends them nothing; the first message is still recorded with
    /// the membership and run once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kickoff_notices: Option<WireMobKickoffNotices>,
}

/// Response payload for `mob/spawn`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobSpawnResult {
    pub mob_id: String,
    pub agent_identity: String,
    pub member_ref: WireMemberRef,
}

/// Per-member request payload inside `mob/spawn_many`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobSpawnSpecParams {
    pub profile: String,
    pub agent_identity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_message: Option<WireContentInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_mode: Option<WireMobRuntimeMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<WireMobBackendKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_instructions: Option<Vec<String>>,
    /// Bound host peer ID for placed execution; omit for the controlling host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<WireHostRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_override: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_binding: Option<WireAuthBindingRef>,
    /// Whether the phases of this member's kickoff are told to its wired
    /// peers (see `mob/spawn`). Omitted means `wired_peers`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kickoff_notices: Option<WireMobKickoffNotices>,
}

/// Request payload for `mob/spawn_many`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobSpawnManyParams {
    pub mob_id: String,
    pub specs: Vec<MobSpawnSpecParams>,
}

/// Typed status for one `mob/spawn_many` row.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MobSpawnManyResultStatus {
    Spawned,
    Failed,
}

/// Successful per-member `mob/spawn_many` result payload.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobSpawnManySpawnedResult {
    pub agent_identity: String,
    pub member_ref: WireMemberRef,
}

/// Typed failure cause for one failed `mob/spawn_many` member row.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MobSpawnManyFailureCause {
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

/// Failed per-member `mob/spawn_many` result payload.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobSpawnManyFailedResult {
    pub cause: MobSpawnManyFailureCause,
    pub message: String,
    /// Stable classification supplied by the canonical failure owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<crate::ErrorCode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_data: Option<Value>,
}

/// Typed payload for one `mob/spawn_many` row.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum MobSpawnManyResultPayload {
    Spawned(MobSpawnManySpawnedResult),
    Failed(MobSpawnManyFailedResult),
}

/// One typed result entry in a `mob/spawn_many` response.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(try_from = "MobSpawnManyResultEntryRaw")]
pub struct MobSpawnManyResultEntry {
    pub status: MobSpawnManyResultStatus,
    pub result: MobSpawnManyResultPayload,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
struct MobSpawnManyResultEntryRaw {
    status: MobSpawnManyResultStatus,
    result: MobSpawnManyResultPayload,
}

impl TryFrom<MobSpawnManyResultEntryRaw> for MobSpawnManyResultEntry {
    type Error = String;

    fn try_from(raw: MobSpawnManyResultEntryRaw) -> Result<Self, Self::Error> {
        let entry = Self {
            status: raw.status,
            result: raw.result,
        };
        entry.validate().map_err(str::to_owned)?;
        Ok(entry)
    }
}

impl MobSpawnManyResultEntry {
    pub fn spawned(agent_identity: impl Into<String>, member_ref: WireMemberRef) -> Self {
        Self {
            status: MobSpawnManyResultStatus::Spawned,
            result: MobSpawnManyResultPayload::Spawned(MobSpawnManySpawnedResult {
                agent_identity: agent_identity.into(),
                member_ref,
            }),
        }
    }

    pub fn failed(cause: MobSpawnManyFailureCause, message: impl Into<String>) -> Self {
        Self::failed_with_structured_data(cause, message, None)
    }

    pub fn failed_with_structured_data(
        cause: MobSpawnManyFailureCause,
        message: impl Into<String>,
        structured_data: Option<Value>,
    ) -> Self {
        Self::failed_with_error_details(cause, message, None, structured_data)
    }

    pub fn failed_with_error_details(
        cause: MobSpawnManyFailureCause,
        message: impl Into<String>,
        code: Option<crate::ErrorCode>,
        structured_data: Option<Value>,
    ) -> Self {
        Self {
            status: MobSpawnManyResultStatus::Failed,
            result: MobSpawnManyResultPayload::Failed(MobSpawnManyFailedResult {
                cause,
                message: message.into(),
                code,
                structured_data,
            }),
        }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        match (&self.status, &self.result) {
            (MobSpawnManyResultStatus::Spawned, MobSpawnManyResultPayload::Spawned(_))
            | (MobSpawnManyResultStatus::Failed, MobSpawnManyResultPayload::Failed(_)) => Ok(()),
            (MobSpawnManyResultStatus::Spawned, MobSpawnManyResultPayload::Failed(_)) => {
                Err("mob spawn_many result status spawned requires spawned result")
            }
            (MobSpawnManyResultStatus::Failed, MobSpawnManyResultPayload::Spawned(_)) => {
                Err("mob spawn_many result status failed requires failed result")
            }
        }
    }
}

/// Response payload for `mob/spawn_many`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobSpawnManyResult {
    pub results: Vec<MobSpawnManyResultEntry>,
}

/// A member whose dispatched work reported to the session of a member that
/// was retired or released: one that member seated with its member tools.
/// Its dispatches are refused from then on, until the host releases it
/// (`mob/release_member`) and its next delivery wakes it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobReportingMember {
    pub mob_id: String,
    pub agent_identity: String,
}

// The doc line below is the released one, word for word: it is also the
// description of this type in the schema and the docstring of the generated
// SDK class, which stay what the last release had. The type is kept in
// exactly its released shape (one member, `retired`), and the typed contract
// of `mob/retire` names it. The answer of the call carries one more member,
// `reporting_members`: [`MobRetireMemberResult`] types the whole answer, and
// this type reads such an answer and ignores the list.
/// Response payload for `mob/retire`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobRetireResult {
    pub retired: bool,
}

/// The whole answer of `mob/retire`: `retired`, as the released
/// `MobRetireResult` carries it, plus `reporting_members`.
///
/// The typed contract of the method (the RPC method catalog and the
/// generated SDK contracts) names `MobRetireResult`, as the last release
/// did; that type reads this answer and ignores the list. This type is what
/// the call answers on the wire, and what the SDKs' `with_result` retire
/// methods return.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct MobRetireMemberResult {
    pub retired: bool,
    /// The members whose dispatched work reported to the retired member's
    /// session when the call was made, and that were not retired with it.
    /// Their dispatches are refused from now until the host releases each.
    /// Information for the host: the retire released and re-owned none of
    /// them. Only members of mobs the caller may list are named; an answer
    /// from a host before this member existed decodes as an empty list.
    #[serde(default)]
    pub reporting_members: Vec<MobReportingMember>,
}

impl MobRetireMemberResult {
    /// The answer of a member retire: whether the member was retired, and
    /// the members that reported their work to it. The type is
    /// non-exhaustive, so that a later member is not a source break: code
    /// outside this crate builds it here and not with a struct literal.
    pub fn new(retired: bool, reporting_members: Vec<MobReportingMember>) -> Self {
        Self {
            retired,
            reporting_members,
        }
    }
}

/// Request payload for `mob/release_member`: the member to release, and
/// optionally the session the caller expects that member to be on.
///
/// Without `expected_session_id` the call is the ordinary release of the
/// member that holds the seat when the call is handled. With it the call
/// releases that member only while the seat's occupant is on exactly that
/// session; when it is not (another member holds the identity now, or the
/// seat is empty) the call releases nobody and does nothing else
/// (`release: "stale"` in the answer). A match is no evidence of an earlier
/// release: a matching call is a release in its own right, of the member
/// that holds the seat now. A caller that sends the `session_id` of an
/// earlier answer here cannot act on a member seated since.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobReleaseMemberParams {
    pub mob_id: String,
    pub agent_identity: String,
    /// The session the caller expects the member to be on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_session_id: Option<String>,
}

/// Optional request body of the REST release route
/// (`POST /mob/{id}/members/{agent_identity}/release`): the expectation of
/// [`MobReleaseMemberParams`], for a member the path names.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobReleaseMemberRequest {
    /// The session the caller expects the member to be on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_session_id: Option<String>,
}

/// What a release of a member did to the member ([`MobReleaseMemberResult`]).
/// A closed set.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MobReleaseOutcome {
    /// The release was applied to the member that held the seat: its live
    /// session in this process was closed, or the release set out to close
    /// it and found it already gone or being closed by another call.
    Released,
    /// This call released nothing: the member that holds the seat held
    /// nothing live to release, or this host closes no member (a host that
    /// keeps no durable sessions keeps every member live).
    NothingToRelease,
    /// This call released nobody and did nothing else: the session the
    /// caller expected (`expected_session_id`) is not the seat's current
    /// one, or the seat is empty.
    Stale,
}

impl MobReleaseOutcome {
    /// The outcome's wire word.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Released => "released",
            Self::NothingToRelease => "nothing_to_release",
            Self::Stale => "stale",
        }
    }
}

/// Why a release did not record that the host keeps the member's mob
/// ([`MobKeepNotRecorded`]). A closed set.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MobKeepNotRecordedReason {
    /// The write of the record failed and the mob's journal, read back,
    /// does not hold it. The mob keeps serving, and the ordinary release
    /// made again records it.
    RecordFailed,
    /// The write of the record failed and the mob's journal could not be
    /// read back: this call does not know whether the record is there.
    RecordOutcomeUnknown,
    /// A lifecycle change of the mob (a stop, a reset, a completion, a
    /// retire of every member, a destroy) is in progress, during which the
    /// mob takes no keep.
    LifecycleQuiesceOpen,
    /// The mob is not running; a mob that is not running takes no keep.
    MobNotRunning,
}

impl MobKeepNotRecordedReason {
    /// The reason's wire word.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RecordFailed => "record_failed",
            Self::RecordOutcomeUnknown => "record_outcome_unknown",
            Self::LifecycleQuiesceOpen => "lifecycle_quiesce_open",
            Self::MobNotRunning => "mob_not_running",
        }
    }
}

/// What a release of a member did not record, and why: the call went on to
/// the keep, the member's mob was created by a member whose session is
/// archived, and this call did not record that the host keeps the mob.
///
/// It says what this call did not record. It says nothing of what a later
/// start of the host does with the mob.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobKeepNotRecorded {
    pub reason: MobKeepNotRecordedReason,
}

/// Response payload for `mob/release_member`: the member the release was
/// asked for, and what the call did. Two facts, answered apart: what the
/// call did to the member (`release`), and whether the call recorded that
/// the host keeps the member's mob (`mob_kept`, `keep_not_recorded`). A
/// refusal of the release is an error, with nothing released and nothing
/// recorded. A released member stays seated on its session and its next
/// delivery wakes it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobReleaseMemberResult {
    pub mob_id: String,
    pub agent_identity: String,
    /// What the call did to the member: `released`, `nothing_to_release`
    /// or `stale` ([`MobReleaseOutcome`]).
    pub release: MobReleaseOutcome,
    /// The session of the member the call addressed, present when `release`
    /// is `released` or `nothing_to_release` and the caller may list the
    /// mob's members. Absent when `release` is `stale`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// The members whose dispatched work reported to the released member's
    /// session when the call was made. Their dispatches are refused from
    /// now until the host releases each. Information for the host: this
    /// release released and re-owned none of them. Only members of mobs the
    /// caller may list are named. Empty on a host that keeps no durable
    /// sessions, where a release closes nothing, and when `release` is
    /// `stale`.
    #[serde(default)]
    pub reporting_members: Vec<MobReportingMember>,
    /// True when this release recorded that the member's mob stands
    /// although the session of the member that created it is archived: such
    /// a mob would otherwise be destroyed at the host's next start. False
    /// in every other answer: there was nothing to record (the mob was not
    /// created by a member, its creator's session is not archived, or an
    /// earlier release recorded it already), the call did not go on to the
    /// keep (`release` is `stale`, or a call that carried
    /// `expected_session_id` found nothing to release), or the call did not
    /// record it (`keep_not_recorded` then says why).
    #[serde(default)]
    pub mob_kept: bool,
    /// Present when the call went on to the keep, the member's mob was
    /// created by a member whose session is archived, and this call did not
    /// record that the host keeps the mob: why. `mob_kept` is then false.
    /// Absent in every other answer. It says what this call did not record,
    /// and nothing of what a later start of the host does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_not_recorded: Option<MobKeepNotRecorded>,
}

/// Request payload for `mob/respawn`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobRespawnParams {
    pub mob_id: String,
    pub agent_identity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_message: Option<WireContentInput>,
}

/// Identity-native respawn receipt returned inside `MobRespawnResult`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobRespawnReceipt {
    pub identity: String,
    pub member_ref: WireMemberRef,
}

/// Outcome of a `mob/respawn` call. Mirrors the success vs
/// `MobRespawnError::TopologyRestoreFailed` distinction as a closed type so SDK
/// consumers branch on a typed variant instead of re-deriving meaning from a
/// free-form status string.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireMobRespawnOutcome {
    Completed,
    TopologyRestoreFailed,
}

/// Response payload for `mob/respawn`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobRespawnResult {
    pub status: WireMobRespawnOutcome,
    pub receipt: MobRespawnReceipt,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_peer_ids: Vec<String>,
}

/// Response payload for `mob/members`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobMembersResult {
    pub mob_id: String,
    pub members: Vec<MobMemberListEntryWire>,
}

/// Request payload for `mob/events`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobEventsParams {
    pub mob_id: String,
    #[serde(default)]
    pub after_cursor: u64,
    #[serde(default = "default_mob_events_limit")]
    pub limit: usize,
    #[serde(default)]
    pub strict: bool,
}

const fn default_mob_events_limit() -> usize {
    100
}

/// Response payload for `mob/events`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobEventsResult {
    pub events: Vec<Value>,
}

/// Typed external peer identity for public mob wiring surfaces.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WireTrustedPeerIdentity {
    /// Recoverable Ed25519 public key string in `ed25519:<base64>` form.
    Ed25519PublicKey { public_key: String },
}

/// Resolved external peer identity atoms used after the wire boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedWireTrustedPeerIdentity {
    pub peer_id: meerkat_core::comms::PeerId,
    pub pubkey: [u8; 32],
}

/// Failure modes for resolving a typed external peer identity.
#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum WireTrustedPeerIdentityError {
    #[error("external peer identity public_key must start with 'ed25519:'")]
    MissingEd25519Prefix,
    #[error("external peer identity public_key is not valid base64: {0}")]
    InvalidBase64(String),
    #[error("external peer identity public_key must decode to 32 bytes, got {actual}")]
    InvalidLength { actual: usize },
    #[error("external peer identity public_key must be non-zero")]
    ZeroPublicKey,
}

impl WireTrustedPeerIdentity {
    pub fn resolve(&self) -> Result<ResolvedWireTrustedPeerIdentity, WireTrustedPeerIdentityError> {
        match self {
            Self::Ed25519PublicKey { public_key } => {
                let pubkey = parse_ed25519_public_key(public_key)?;
                if pubkey == [0u8; 32] {
                    return Err(WireTrustedPeerIdentityError::ZeroPublicKey);
                }
                Ok(ResolvedWireTrustedPeerIdentity {
                    peer_id: meerkat_core::comms::PeerId::from_ed25519_pubkey(&pubkey),
                    pubkey,
                })
            }
        }
    }
}

fn parse_ed25519_public_key(raw: &str) -> Result<[u8; 32], WireTrustedPeerIdentityError> {
    const PREFIX: &str = "ed25519:";
    let encoded = raw
        .strip_prefix(PREFIX)
        .ok_or(WireTrustedPeerIdentityError::MissingEd25519Prefix)?;
    let bytes = BASE64
        .decode(encoded)
        .map_err(|err| WireTrustedPeerIdentityError::InvalidBase64(err.to_string()))?;
    let actual = bytes.len();
    let pubkey: [u8; 32] = bytes
        .try_into()
        .map_err(|_| WireTrustedPeerIdentityError::InvalidLength { actual })?;
    Ok(pubkey)
}

/// Minimal trusted peer spec for public mob wiring surfaces.
///
/// `identity` is required and resolves to the Ed25519 signing public key
/// plus the canonical comms `PeerId` derived from that key. MCP callers do
/// not provide raw peer IDs, and missing key material fails at the boundary.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WireTrustedPeerSpec {
    pub name: String,
    pub address: String,
    pub identity: WireTrustedPeerIdentity,
}

/// Target for a mob wire/unwire call.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MobPeerTarget {
    Local(String),
    External(WireTrustedPeerSpec),
}

/// Request payload for `mob/wire`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobWireParams {
    pub mob_id: String,
    pub member: String,
    pub peer: MobPeerTarget,
}

/// Response payload for `mob/wire`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobWireResult {
    pub wired: bool,
}

/// One local-member edge in `mob/wire_members_batch`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobWireMembersBatchEdge {
    pub a: String,
    pub b: String,
}

/// Request payload for `mob/wire_members_batch`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobWireMembersBatchParams {
    pub mob_id: String,
    pub edges: Vec<MobWireMembersBatchEdge>,
}

/// Response payload for `mob/wire_members_batch`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobWireMembersBatchResult {
    pub requested: usize,
    pub wired: Vec<MobWireMembersBatchEdge>,
    pub already_wired: Vec<MobWireMembersBatchEdge>,
}

/// Request payload for `mob/unwire`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobUnwireParams {
    pub mob_id: String,
    pub member: String,
    pub peer: MobPeerTarget,
}

/// Response payload for `mob/unwire`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobUnwireResult {
    pub unwired: bool,
}

/// Request payload for host-side mob member delivery.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobMemberSendParams {
    pub mob_id: String,
    pub agent_identity: String,
    pub content: WireContentInput,
    #[serde(default)]
    pub handling_mode: WireHandlingMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render_metadata: Option<WireRenderMetadata>,
    /// Optional caller idempotency key, deduplicated for the member identity
    /// (it survives a respawn). A keyed send is committed as a member
    /// continuation and answered with a receipt and a delivery status
    /// (`continuation`), not a turn: the member's delivery owner admits it
    /// with system origin, it is ordered only among keyed sends, it refuses
    /// `render_metadata`, and a governed runtime refuses it. A replay keeps
    /// `delivery_id` and `committed_at_ms`; its status may advance. Other
    /// content under a used key is refused as `input_idempotency_conflict`.
    /// Canonical text: non-empty, no surrounding whitespace, no control
    /// characters, at most 256 bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
}

/// Response payload for host-side mob member delivery.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireAgentRuntimeId {
    pub identity: String,
    pub generation: u64,
}

/// Response payload for host-side mob member delivery.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobMemberSendResult {
    pub mob_id: String,
    /// Identity-native member identity (0.6).
    pub agent_identity: String,
    /// Server-resolved opaque handle for subsequent member-targeted calls.
    /// App code routes through `member_ref`; the binding-era
    /// `{identity, generation}` pair carried by `WireAgentRuntimeId` is
    /// retired from app-facing responses per dogma #10.
    pub member_ref: WireMemberRef,
    pub handling_mode: WireHandlingMode,
    /// The receipt and current delivery status of a keyed send; absent for an
    /// unkeyed send.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuation: Option<WireContinuationReceipt>,
    /// The input the member's runtime admitted for an unkeyed send, named
    /// before the send answered: match `input_id` against
    /// `boundary_append_applied.input_id` and
    /// `boundary_appends_discarded.input_ids`, or read it with
    /// `session/input_status`. Absent for a keyed send (its `continuation`
    /// status names its input), when the answer precedes runtime admission
    /// (an autonomous member's inbox delivery), for a member that is not
    /// served by a local runtime (not runtime-backed, peer-only or hosted
    /// elsewhere), and from a server older than contract 0.9.12.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admission: Option<WireMemberInputAdmission>,
}

/// The member session's admission of a sent input: the same pair a keyed
/// send's `admitted` status names. `input_id` is the id the runtime
/// admitted, never a requested one.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireMemberInputAdmission {
    /// The member session that admitted the input.
    pub session_id: String,
    /// The admitted input's id.
    pub input_id: String,
}

/// The receipt of a keyed member send: the durable continuation it was
/// committed as, and that continuation's delivery status when answered.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireContinuationReceipt {
    /// The committed delivery; identical on every replay of the key.
    pub delivery_id: String,
    /// When the key was first committed, in Unix milliseconds; identical on
    /// every replay of the key.
    pub committed_at_ms: u64,
    /// The delivery status read for this answer; it may advance between
    /// replays.
    pub status: WireContinuationStatus,
}

/// Delivery status of a keyed member send. `stranded` is final and means the
/// content was never admitted: resend it under a new key. A `pending` that
/// survives a gateway restart is not proof of loss; do not resend it under a
/// new key.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum WireContinuationStatus {
    // Committed and not admitted yet.
    Pending,
    // Admitted as an input of `session_id`: queued in that session's ledger,
    // not proof that a turn ran. Follow it with `session/input_status`.
    Admitted {
        session_id: String,
        input_id: String,
    },
    // Committed and never admitted: the member incarnation it was bound to
    // was replaced.
    Stranded,
    // Settled as refused, never admitted.
    Refused {
        reason: String,
    },
}

/// Request payload for `mob/ingress_interaction`.
///
/// This is the ergonomic "ensure an ingress member, then deliver user input"
/// path. It composes the existing declarative roster and member-send
/// semantics without introducing a separate thread/project runtime.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobIngressInteractionParams {
    pub mob_id: String,
    pub spec: MobMemberSpecWire,
    pub content: WireContentInput,
    #[serde(default)]
    pub handling_mode: WireHandlingMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render_metadata: Option<WireRenderMetadata>,
}

/// Response payload for `mob/ingress_interaction`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobIngressInteractionResult {
    pub mob_id: String,
    pub agent_identity: String,
    pub member_ref: WireMemberRef,
    pub ensure_outcome: MobEnsureMemberOutcomeWire,
    pub delivery: MobMemberSendResult,
    /// Cursor observed immediately before the ensure/send composition.
    pub events_after_cursor: u64,
    /// Cursor observed after delivery was accepted.
    pub latest_event_cursor: u64,
}

/// Public handling mode for mob member delivery.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireHandlingMode {
    #[default]
    Queue,
    Steer,
}

impl From<WireHandlingMode> for HandlingMode {
    fn from(mode: WireHandlingMode) -> Self {
        match mode {
            WireHandlingMode::Queue => HandlingMode::Queue,
            WireHandlingMode::Steer => HandlingMode::Steer,
        }
    }
}

impl From<HandlingMode> for WireHandlingMode {
    fn from(mode: HandlingMode) -> Self {
        match mode {
            HandlingMode::Queue => WireHandlingMode::Queue,
            HandlingMode::Steer => WireHandlingMode::Steer,
        }
    }
}

/// Public render class contract for mob member delivery.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireRenderClass {
    UserPrompt,
    PeerMessage,
    PeerRequest,
    PeerResponse,
    ExternalEvent,
    FlowStep,
    Continuation,
    SystemNotice,
    ToolScopeNotice,
    OpsProgress,
}

impl From<WireRenderClass> for RenderClass {
    fn from(class: WireRenderClass) -> Self {
        match class {
            WireRenderClass::UserPrompt => RenderClass::UserPrompt,
            WireRenderClass::PeerMessage => RenderClass::PeerMessage,
            WireRenderClass::PeerRequest => RenderClass::PeerRequest,
            WireRenderClass::PeerResponse => RenderClass::PeerResponse,
            WireRenderClass::ExternalEvent => RenderClass::ExternalEvent,
            WireRenderClass::FlowStep => RenderClass::FlowStep,
            WireRenderClass::Continuation => RenderClass::Continuation,
            WireRenderClass::SystemNotice => RenderClass::SystemNotice,
            WireRenderClass::ToolScopeNotice => RenderClass::ToolScopeNotice,
            WireRenderClass::OpsProgress => RenderClass::OpsProgress,
        }
    }
}

impl From<RenderClass> for WireRenderClass {
    fn from(class: RenderClass) -> Self {
        match class {
            RenderClass::UserPrompt => WireRenderClass::UserPrompt,
            RenderClass::PeerMessage => WireRenderClass::PeerMessage,
            RenderClass::PeerRequest => WireRenderClass::PeerRequest,
            RenderClass::PeerResponse => WireRenderClass::PeerResponse,
            RenderClass::ExternalEvent => WireRenderClass::ExternalEvent,
            RenderClass::FlowStep => WireRenderClass::FlowStep,
            RenderClass::Continuation => WireRenderClass::Continuation,
            RenderClass::SystemNotice => WireRenderClass::SystemNotice,
            RenderClass::ToolScopeNotice => WireRenderClass::ToolScopeNotice,
            RenderClass::OpsProgress => WireRenderClass::OpsProgress,
        }
    }
}

/// Public render salience contract for mob member delivery.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireRenderSalience {
    Background,
    Normal,
    Important,
    Urgent,
}

impl From<WireRenderSalience> for RenderSalience {
    fn from(salience: WireRenderSalience) -> Self {
        match salience {
            WireRenderSalience::Background => RenderSalience::Background,
            WireRenderSalience::Normal => RenderSalience::Normal,
            WireRenderSalience::Important => RenderSalience::Important,
            WireRenderSalience::Urgent => RenderSalience::Urgent,
        }
    }
}

impl From<RenderSalience> for WireRenderSalience {
    fn from(salience: RenderSalience) -> Self {
        match salience {
            RenderSalience::Background => WireRenderSalience::Background,
            RenderSalience::Normal => WireRenderSalience::Normal,
            RenderSalience::Important => WireRenderSalience::Important,
            RenderSalience::Urgent => WireRenderSalience::Urgent,
        }
    }
}

/// Public render metadata contract for mob member delivery.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireRenderMetadata {
    pub class: WireRenderClass,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub salience: Option<WireRenderSalience>,
}

impl From<WireRenderMetadata> for RenderMetadata {
    fn from(metadata: WireRenderMetadata) -> Self {
        Self {
            class: metadata.class.into(),
            salience: metadata
                .salience
                .unwrap_or(WireRenderSalience::Normal)
                .into(),
        }
    }
}

impl From<RenderMetadata> for WireRenderMetadata {
    fn from(metadata: RenderMetadata) -> Self {
        Self {
            class: metadata.class.into(),
            salience: Some(metadata.salience.into()),
        }
    }
}

// ---------------------------------------------------------------------------
// Declarative roster API (`mob/ensure_member`, `mob/reconcile`,
// `mob/list_members_matching`). These methods compose over spawn / retire /
// list_members; they introduce no new lifecycle.
// ---------------------------------------------------------------------------

/// Per-member spec for `mob/ensure_member` and the `desired` entries of
/// `mob/reconcile`.
///
/// Mirrors the essential, codegen-friendly fields of
/// `meerkat_mob::SpawnMemberSpec`. Complex sub-types (tool access policy,
/// budget split, inherited tool filter, override profile) are not on this
/// wire surface - callers that need that parity should use the non-declarative
/// `mob/spawn` method.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobMemberSpecWire {
    /// Profile name (role) in the mob definition.
    pub profile: String,
    /// Stable member identity within the mob.
    pub agent_identity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_message: Option<WireContentInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_mode: Option<WireMobRuntimeMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<WireMobBackendKind>,
    /// Bound host peer ID for placed execution; omit for the controlling host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<WireHostRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<WireRuntimeBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_instructions: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_wire_parent: Option<bool>,
}

impl MobMemberSpecWire {
    /// Compose the existing member `labels` and opaque `context` fields into
    /// the shared surface metadata contract without changing the JSON shape.
    #[must_use]
    pub fn surface_metadata(&self) -> SurfaceMetadata {
        SurfaceMetadata::from_optional_parts(self.labels.clone(), self.context.clone())
    }

    /// Validate caller-supplied metadata for public member create surfaces.
    pub fn validate_public_surface_metadata(&self) -> Result<(), SurfaceMetadataError> {
        self.surface_metadata().validate_public()
    }
}

/// Request payload for `mob/ensure_member`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobEnsureMemberParams {
    pub mob_id: String,
    pub spec: MobMemberSpecWire,
}

/// Server-resolved opaque handle for a mob member.
///
/// Encodes `{mob_id, agent_identity}` as a single base64url-encoded token
/// that callers treat as opaque. The server resolves the current
/// `AgentRuntimeId` and fence token against the live mob roster on every
/// dispatch — clients never reason about `generation` or `fence_token`
/// directly.
///
/// Use [`WireMemberRef::encode`] to produce a token and
/// [`WireMemberRef::decode`] inside an RPC handler to recover the
/// `(mob_id, agent_identity)` pair before resolving against the runtime.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct WireMemberRef(String);

impl WireMemberRef {
    /// Construct a handle from its components. The `mob_id` and
    /// `agent_identity` together form the resolution key the server uses to
    /// look up the member's current incarnation.
    #[must_use]
    pub fn encode(mob_id: &str, agent_identity: &str) -> Self {
        // Single-letter keys keep the encoded payload short so the token
        // remains compact in URLs and JSON payloads.
        // `Value::to_string` on a two-field object is infallible.
        let payload = serde_json::json!({ "m": mob_id, "a": agent_identity });
        Self(base64_url_encode(payload.to_string().as_bytes()))
    }

    /// Borrow the raw token string for transport.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Construct a handle from a raw token string without validation. Used
    /// when forwarding an opaque token received from the wire.
    #[must_use]
    pub fn from_token(token: impl Into<String>) -> Self {
        Self(token.into())
    }

    /// Decode the handle into `(mob_id, agent_identity)`. Returns `Err` when
    /// the token is malformed.
    pub fn decode(&self) -> Result<(String, String), WireMemberRefError> {
        let bytes = base64_url_decode(&self.0).map_err(|_| WireMemberRefError::Malformed)?;
        let value: Value =
            serde_json::from_slice(&bytes).map_err(|_| WireMemberRefError::Malformed)?;
        let mob_id = value
            .get("m")
            .and_then(Value::as_str)
            .ok_or(WireMemberRefError::Malformed)?;
        let agent_identity = value
            .get("a")
            .and_then(Value::as_str)
            .ok_or(WireMemberRefError::Malformed)?;
        Ok((mob_id.to_string(), agent_identity.to_string()))
    }
}

/// Failure modes for [`WireMemberRef::decode`].
#[derive(Debug, thiserror::Error)]
pub enum WireMemberRefError {
    /// Token is not valid base64url or its decoded payload is not the
    /// expected `{m, a}` shape.
    #[error("malformed member ref token")]
    Malformed,
}

fn base64_url_encode(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn base64_url_decode(input: &str) -> Result<Vec<u8>, base64::DecodeError> {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(input)
}

/// Identity-native payload for `EnsureMemberOutcome::Spawned`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobSpawnReceiptWire {
    pub agent_identity: String,
    /// Server-resolved opaque handle for subsequent member-targeted calls
    /// (work submission, cancellation, lifecycle). Replaces the binding-era
    /// `generation` / `fence_token` pair on app-facing surfaces.
    pub member_ref: WireMemberRef,
}

/// Execution status mirroring `meerkat_mob::runtime::MobMemberStatus`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireMobMemberStatus {
    Active,
    Retiring,
    Broken,
    Completed,
    Unknown,
}

/// Public roster entry returned by `mob/ensure_member`'s `Existed` outcome
/// (and other surfaces that want a typed snapshot of a single member). Mirrors
/// the public-facing fields of `meerkat_mob::runtime::MobMemberListEntry`
/// without leaking bridge-internal fields.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobMemberListEntryWire {
    pub agent_identity: String,
    pub member_ref: WireMemberRef,
    pub role: String,
    pub runtime_mode: WireMobRuntimeMode,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wired_to: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
    pub status: WireMobMemberStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub is_final: bool,
}

/// Outcome of a `mob/ensure_member` call.
///
/// `Existed` returns the typed [`MobMemberListEntryWire`] roster snapshot so
/// public consumers do not need out-of-band knowledge of the Rust domain
/// `MobMemberListEntry` shape.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum MobEnsureMemberOutcomeWire {
    #[serde(rename = "spawned")]
    Spawned(MobSpawnReceiptWire),
    #[serde(rename = "existed")]
    Existed(MobMemberListEntryWire),
}

/// Response payload for `mob/ensure_member`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobEnsureMemberResult {
    pub outcome: MobEnsureMemberOutcomeWire,
}

/// Options controlling a `mob/reconcile` pass.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobReconcileOptionsWire {
    /// When `true`, members on the roster whose identity is not in the
    /// `desired` set are retired.
    #[serde(default)]
    pub retire_stale: bool,
}

/// Closed wire stage for a per-identity `mob/reconcile` failure.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireMobReconcileStage {
    Spawn,
    Retire,
}

/// Request payload for `mob/reconcile`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobReconcileParams {
    pub mob_id: String,
    #[serde(default)]
    pub desired: Vec<MobMemberSpecWire>,
    #[serde(default)]
    pub options: MobReconcileOptionsWire,
}

/// Typed mob error projection for wire surfaces. Carries the closed failure
/// class alongside the human-readable message so consumers branch on the typed
/// `code` rather than parsing the free-form `message`. Reuses
/// [`MobSpawnManyFailureCause`] as the canonical closed mob-error vocabulary.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireMobError {
    pub code: MobSpawnManyFailureCause,
    pub message: String,
}

/// Per-identity failure in a `mob/reconcile` pass.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobReconcileFailureWire {
    pub agent_identity: String,
    pub stage: WireMobReconcileStage,
    /// Typed mob error: closed failure `code` plus human-readable `message`.
    pub error: WireMobError,
}

/// Summary produced by a `mob/reconcile` pass.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobReconcileReportWire {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub desired: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retained: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spawned: Vec<MobSpawnReceiptWire>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retired: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failures: Vec<MobReconcileFailureWire>,
}

/// Response payload for `mob/reconcile`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobReconcileResult {
    pub report: MobReconcileReportWire,
}

/// Typed lifecycle action for `mob/lifecycle`. Replaces the prior
/// `action: String` discriminator with an exhaustive enum so callers and
/// handlers reason about lifecycle transitions through the type system
/// rather than string folklore.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireMobLifecycleAction {
    Stop,
    Resume,
    Complete,
    Reset,
    Destroy,
}

/// Typed wire/unwire action for the `mob_wire` agent tool. Replaces the prior
/// `action: String` discriminator with an exhaustive enum so the agent-tool
/// surface reasons about the wire/unwire distinction through the type system
/// rather than string folklore (mirrors [`WireMobLifecycleAction`]).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireMobWireAction {
    Wire,
    Unwire,
}

/// Request payload for `mob/lifecycle`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobLifecycleParams {
    pub mob_id: String,
    pub action: WireMobLifecycleAction,
}

/// Response payload for `mob/lifecycle`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobLifecycleResult {
    pub mob_id: String,
    pub action: WireMobLifecycleAction,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destroy_report: Option<WireMobDestroyReport>,
    /// For `stop`: what the stop did to each member's run and whether its
    /// run starts are held (#1500). A member reported `not_holdable` may
    /// still start a turn while the mob is stopped. A member reported
    /// `reload_required` needs a durability reload: it starts no turn until
    /// it is reloaded, and the reloaded member stays held until resume.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_report: Option<Value>,
}

/// Request payload for `mob/append_system_context`.
///
/// Appends one ordinary durable ordered System message to the member session
/// at the admitted transcript boundary. The text is preserved exactly.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobAppendSystemContextParams {
    pub mob_id: String,
    pub agent_identity: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
}

/// Outcome of a `mob/append_system_context` call on the wire. Mirrors
/// `meerkat_core::AppendSystemContextStatus` so consumers reason about the
/// applied/duplicate distinction through a closed type rather than a free-form
/// status string.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireAppendSystemContextStatus {
    Applied,
    Duplicate,
}

impl From<meerkat_core::AppendSystemContextStatus> for WireAppendSystemContextStatus {
    fn from(status: meerkat_core::AppendSystemContextStatus) -> Self {
        match status {
            meerkat_core::AppendSystemContextStatus::Applied => Self::Applied,
            meerkat_core::AppendSystemContextStatus::Duplicate => Self::Duplicate,
        }
    }
}

/// Response payload for `mob/append_system_context`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobAppendSystemContextResult {
    pub mob_id: String,
    pub agent_identity: String,
    pub status: WireAppendSystemContextStatus,
}

/// Response payload for `mob/flows`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobFlowsResult {
    pub mob_id: String,
    pub flows: Vec<String>,
}

/// Request payload for `mob/flow_run`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobFlowRunParams {
    pub mob_id: String,
    pub flow_id: String,
    #[serde(default)]
    pub params: Value,
}

/// Request payload for `mob/run`.
///
/// Starts the pack's callable flow. `flow_id` defaults to `main`; `prompt` is
/// sugar for `params.prompt` when the caller does not provide that key.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobRunParams {
    pub mob_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default)]
    pub params: Value,
}

/// Response payload for `mob/flow_run`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobFlowRunResult {
    pub run_id: String,
}

/// Request payload for `mob/flow_status`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobFlowStatusParams {
    pub mob_id: String,
    pub run_id: String,
}

/// Lifecycle status of a flow run on the wire. Mirrors
/// `meerkat_mob::MobRunStatus` so consumers branch on a closed type rather than
/// re-deriving meaning from a free-form status string.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireMobRunStatus {
    Pending,
    Running,
    Completed,
    Failed,
    Canceled,
}

impl WireMobRunStatus {
    /// Whether the run has reached a terminal lifecycle state.
    ///
    /// Owned here so every surface that gates work on terminality (run-result
    /// accounting collection, for one) branches on the same closed set instead
    /// of each re-listing the variants.
    #[must_use]
    pub fn is_terminal(self) -> bool {
        match self {
            Self::Pending | Self::Running => false,
            Self::Completed | Self::Failed | Self::Canceled => true,
        }
    }
}

/// Typed public projection of a single flow run for `mob/flow_status`.
///
/// The canonical identity and lifecycle fields (`run_id`, `mob_id`, `flow_id`,
/// `status`) are typed; the remaining kernel-owned step/loop projection rides
/// along as the `kernel` map. Producers project a domain `MobRun` into this
/// shape so consumers never re-derive run identity or lifecycle from a free
/// `serde_json::Value`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireMobRun {
    pub run_id: String,
    pub mob_id: String,
    pub flow_id: String,
    pub status: WireMobRunStatus,
    /// Remaining kernel-owned run projection (step ledger, frame/loop outputs,
    /// flow state) after the typed identity/lifecycle fields are lifted out.
    #[serde(flatten)]
    pub kernel: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireWorkExecutionLifecyclePhase {
    Absent,
    LaunchRequested,
    LaunchUncertain,
    LaunchQuarantined,
    Running,
    EvidenceProjectionRequested,
    FailureEvidenceProjectionRequested,
    CancellationEvidenceProjectionRequested,
    LaunchFailureEvidenceProjectionRequested,
    WorkClosureRequested,
    FlowFailed,
    FlowCanceled,
    EvidenceProjected,
    WorkClosed,
    LaunchFailed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WireWorkGraphFlowWorkRef {
    pub realm_id: String,
    pub namespace: String,
    pub item_id: String,
}

/// Redacted, typed reverse linkage from one canonical Mob Flow run to its
/// durable WorkGraph execution attempt. Activation parameters and execution
/// principals are intentionally absent from this public projection.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WireWorkGraphFlowExecutionBinding {
    pub binding_id: String,
    pub work_ref: WireWorkGraphFlowWorkRef,
    pub mob_id: String,
    pub flow_id: String,
    pub flow_config_digest: String,
    pub run_id: String,
    pub lifecycle_phase: WireWorkExecutionLifecyclePhase,
    pub binding_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<String>,
    pub evidence_id: String,
    pub created_at: String,
}

/// Response payload for `mob/flow_status`.
///
/// `run` is `None` when the requested run id has no persisted run.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobFlowStatusResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<WireMobRun>,
    /// Redacted durable WorkGraph execution linkage when this run was launched
    /// through the WorkGraph-Flow bridge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_binding: Option<WireWorkGraphFlowExecutionBinding>,
}

/// Request payload for `mob/run_result`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobRunResultParams {
    pub mob_id: String,
    pub run_id: String,
}

/// Typed output envelope for a completed or in-flight mob flow run.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WireMobRunResultEnvelope {
    pub run_id: String,
    pub mob_id: String,
    pub flow_id: String,
    pub status: WireMobRunStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub outputs: BTreeMap<String, Value>,
    /// Token accounting and transcript pointers for the mob that ran this
    /// flow. Absent when the surface did not collect it (the run projection
    /// itself owns no usage: see [`WireMobRunAccounting`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accounting: Option<WireMobRunAccounting>,
}

/// How a usage number in [`WireMobRunAccounting`] was attributed.
///
/// A closed vocabulary rather than a doc comment because the difference is
/// load-bearing for an auditor: nothing in the mob run projection records
/// per-run token usage, so these numbers come from the members' bridge
/// sessions.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireMobRunUsageAttribution {
    /// Each number is the lifetime total of the member's current bridge
    /// session, which is the run's usage only when that session served this
    /// run alone. On a mob that has executed more than one run, or whose
    /// members took turns outside a flow, the totals include those turns.
    ///
    /// The member set is scoped the same way: it is the mob's current roster
    /// at collection time, not the run's participant set (the run aggregate
    /// records no participation). A member that took no part in this run is
    /// still listed, and its session id still rides in
    /// `member_session_ids`, so an auditor exporting that pointer set may get
    /// transcripts unrelated to this run.
    SessionCumulative,
}

/// Per-member token accounting and the session pointer an auditor exports.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WireMobRunMemberAccounting {
    pub agent_identity: String,
    pub role: String,
    /// Session id to feed `rkat session export-atif` for this member's full
    /// transcript. Absent when the member has no current bridge session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<meerkat_core::Provider>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_count: Option<u64>,
    /// Session-cumulative usage, present only when the session was readable
    /// from this host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<crate::wire::WireUsage>,
    /// Why `usage` is absent, when it is (remote member, archived session).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_unavailable: Option<String>,
}

/// Token accounting projection attached to a mob run envelope.
///
/// This is deliberately NOT a second transcript authority. Full messages,
/// tool calls, tool results, and per-turn usage live in the session event
/// stream and are exported by `rkat session export-atif <session_id>` (or the
/// `--export-atif` flag on a run); `member_session_ids` is the pointer set for
/// that export. What rides here is only what is cheap and canonical at the
/// point a run terminalizes: the per-member session usage totals and their
/// attribution.
///
/// Cost is structurally absent: the model catalog carries no price data, so
/// no truthful monetary number can be produced in-tree. `unpriced_reason`
/// states that instead of emitting a zero or a guess.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WireMobRunAccounting {
    pub attribution: WireMobRunUsageAttribution,
    /// The mob's current member roster, not this run's participants: see
    /// [`WireMobRunUsageAttribution::SessionCumulative`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<WireMobRunMemberAccounting>,
    /// Sum of the per-member usage that was readable. Members with
    /// `usage_unavailable` contribute nothing, so this is a floor, not a
    /// claim of completeness.
    ///
    /// Cache and reasoning counters are summed too. Member usage is already
    /// session-cumulative and provider-normalized, so on every provider the
    /// cache counters are subsets of `input_tokens` and reasoning is a subset
    /// of `output_tokens`, and the sums keep that relation.
    pub usage_total: crate::wire::WireUsage,
    /// Number of members whose usage could not be read.
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub members_usage_unavailable: usize,
    /// Session ids for `rkat session export-atif`, in member order. Scoped to
    /// the current roster, so this may include members that took no part in
    /// this run (see [`WireMobRunUsageAttribution::SessionCumulative`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub member_session_ids: Vec<String>,
    /// Why no monetary cost is reported.
    pub unpriced_reason: String,
}

fn is_zero_usize(value: &usize) -> bool {
    *value == 0
}

/// Stable reason string for the absent cost fields.
pub const MOB_RUN_ACCOUNTING_UNPRICED_REASON: &str =
    "no price data in the model catalog; token counts are exact, monetary cost is not computed";

/// Response payload for `mob/run_result`.
///
/// `run` is `None` when the requested run id has no persisted run.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobRunResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<WireMobRunResultEnvelope>,
}

/// Request payload for `mob/flow_cancel`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobFlowCancelParams {
    pub mob_id: String,
    pub run_id: String,
}

/// Response payload for `mob/flow_cancel`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobFlowCancelResult {
    pub canceled: bool,
}

/// Request payload for `mob/spawn_helper`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobSpawnHelperParams {
    pub mob_id: String,
    pub prompt: String,
    pub result_label: String,
    pub max_text_bytes: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_identity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_override: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_binding: Option<WireAuthBindingRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_mode: Option<WireMobRuntimeMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<WireMobBackendKind>,
}

/// Request payload for `mob/fork_helper`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobForkHelperParams {
    pub mob_id: String,
    pub source_member_id: String,
    pub prompt: String,
    pub result_label: String,
    pub max_text_bytes: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_identity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_override: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_binding: Option<WireAuthBindingRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_context: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_mode: Option<WireMobRuntimeMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<WireMobBackendKind>,
}

/// Request payload for `mob/fork_member`: fork a member's session at a
/// message boundary and seat the fork as a new member.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobForkMemberParams {
    pub mob_id: String,
    /// The member whose session is forked.
    pub source_member_id: String,
    /// The new member's identity.
    pub agent_identity: String,
    /// Where the copied prefix ends, as on `session/fork_at`: the new
    /// member's transcript is the source's messages before this index.
    /// Absent takes the source's committed transcript end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_index: Option<usize>,
    /// The new member's profile. Absent takes the source member's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// The new member's runtime mode. Absent takes the source member's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_mode: Option<WireMobRuntimeMode>,
}

/// Response payload for `mob/fork_member`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobForkMemberResult {
    pub agent_identity: String,
    pub member_ref: WireMemberRef,
    /// The new member's session: the committed fork.
    pub session_id: String,
    /// The session the fork was cut from.
    pub source_session_id: String,
    /// Messages in the new member's transcript after the fork, as
    /// `session/fork_at` counts them.
    pub message_count: usize,
}

/// Typed terminal/truncation state for a bounded helper projection.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MobBoundedHelperResultStatus {
    Completed,
    CompletedTruncated,
    Failed,
    FailedTruncated,
    InProgress,
    InProgressTruncated,
    Unavailable,
    UnavailableTruncated,
}

/// Receiver-bounded helper payload with explicit truncation state.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobBoundedHelperResult {
    pub label: String,
    pub status: MobBoundedHelperResultStatus,
    pub text: String,
}

/// Response payload for `mob/spawn_helper` and `mob/fork_helper`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobHelperResult {
    pub output: String,
    pub tokens_used: u64,
    pub agent_identity: String,
    pub member_ref: WireMemberRef,
    /// Exact receiver-bounded result for this helper operation.
    pub bounded_result: MobBoundedHelperResult,
    pub session_id: String,
    pub usage: meerkat_core::Usage,
    pub turns: u32,
    pub tool_calls: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retirement_error: Option<String>,
}

/// Response payload for `mob/force_cancel`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobForceCancelResult {
    pub cancelled: bool,
}

/// Request payload for `mob/turn_start`.
///
/// `provider_params` and `auth_binding` carry the canonical Inherit/Set/Clear
/// tri-state via [`WireTurnMetadataOverride`]; unknown fields (including the
/// retired `clear_*` split wire form) fail closed at the serde boundary via
/// `deny_unknown_fields`, which also keeps the emitted JSON Schema's
/// `additionalProperties: false` aligned with the deserializer.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobTurnStartParams {
    pub mob_id: String,
    pub agent_identity: String,
    pub prompt: WireContentInput,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_refs: Option<Vec<meerkat_core::skills::SkillRef>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_tool_overlay: Option<meerkat_core::service::PublicTurnToolOverlay>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_instructions: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_alive: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Exact configured local-server route for a self-hosted model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub self_hosted_server_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_output_retries: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_params:
        Option<WireTurnMetadataOverride<crate::wire::runtime::WireProviderParamsOverride>>,
    /// Set, clear, or keep the member session's provider-neutral reasoning
    /// effort level from this turn on, exactly as `turn/start` does: a level
    /// sets it, `{"action":"clear"}` removes it, and omission keeps it.
    /// Since 0.9.15; an older server refuses the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort:
        Option<WireTurnMetadataOverride<meerkat_core::model_profile::capabilities::EffortLevel>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_binding: Option<WireTurnMetadataOverride<WireAuthBindingRef>>,
    /// Host-attached injected context for this turn. Each entry materializes
    /// as a separate typed injected-context transcript message immediately
    /// before the turn's user message, in order. `mob/turn_start` already
    /// rejects autonomous members, so this always rides a turn-driven turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub injected_context: Option<Vec<WireContentInput>>,
    /// Host-regenerated request-only context for this member turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transient_turn_context: Option<meerkat_core::lifecycle::run_primitive::TurnRequestContext>,
    /// `false`: this turn's events are not written as `session/event`
    /// notifications, as on `turn/start`. Absent or `true` keeps them. Since
    /// 0.9.5; an older server refuses the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_events: Option<bool>,
}

/// One currently wired peer that is known to be unreachable.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireUnreachablePeer {
    pub peer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Live connectivity summary for a member's currently wired peers. Mirrors
/// `meerkat_mob::MobPeerConnectivitySnapshot`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WirePeerConnectivitySnapshot {
    pub reachable_peer_count: usize,
    pub unknown_peer_count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unreachable_peers: Vec<WireUnreachablePeer>,
}

/// Tri-state peer-connectivity projection for `mob/member_status`.
///
/// Distinguishes "connectivity is not applicable to this member" (no bridge
/// session backs the member) from "the live probe timed out" (the answer is
/// transiently unknown) from a resolved connectivity snapshot. The legacy
/// `Option<MobPeerConnectivitySnapshot>` projection collapsed both the
/// not-applicable and timed-out cases into `None`, laundering a transient
/// probe fault into the same shape as a structurally-absent binding.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum WirePeerConnectivity {
    /// The member has no bridge session, so live peer connectivity is not a
    /// resolvable fact for it.
    NotApplicable,
    /// A live connectivity probe was attempted but did not resolve in time.
    ProbeTimedOut,
    /// A resolved connectivity snapshot.
    Known {
        snapshot: WirePeerConnectivitySnapshot,
    },
}

/// Response payload for `mob/member_status`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobMemberStatusResult {
    pub status: WireMobMemberStatus,
    /// Server-resolved opaque handle for subsequent member-targeted calls.
    pub member_ref: WireMemberRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_preview: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub tokens_used: u64,
    pub is_final: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_connectivity: Option<WirePeerConnectivity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kickoff: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_member: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_capabilities: Option<crate::wire::WireResolvedModelCapabilities>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<WireMemberProgressSnapshot>,
    /// Execution activity is separate from member lifecycle status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<crate::wire::JobExecutionActivity>,
    /// Durable detached work owned by this member's current session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detached_jobs: Option<crate::wire::DetachedJobsActivitySummary>,
    // Multi-host projections (SD-5): placement and reachability are TYPED
    // fields here — never smuggled inside the opaque `external_member`
    // value. All optional + absent-omitted for byte-compat with released
    // SDKs.
    /// Host the member is materialized on; `None` = controlling host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<WireHostRef>,
    /// Bridge control-plane reachability of the owning host/member.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_reachability: Option<WireReachability>,
    /// Comms data-plane reachability of the member peer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comms_reachability: Option<WireReachability>,
    /// Observer-local monotonic ms since last verified contact — never a
    /// remote wall-clock comparison.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freshness_reason: Option<String>,
    /// Lifecycle capability flags for this member's placement (§19.L7).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifecycle_capabilities: Option<WireMemberLifecycleCapabilities>,
    /// Reserved portability projection; placed v1 members report an empty
    /// list because non-portable resources are rejected, never disabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub non_portable_disabled: Option<Vec<super::portable_spec::WireNonPortableResourceKind>>,
    /// Present when the status read could not observe the member's session
    /// view: `output_preview` and `tokens_used` are then unavailable, not an
    /// empty preview and a zero count. Absent-omitted for byte-compat with
    /// released SDKs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_unavailable: Option<WireMemberPreviewUnavailable>,
    /// Present when the member's host refused its restored registration: the
    /// hook call that refused it. The member stays Broken until an explicit
    /// repair. Absent-omitted for byte-compat with released SDKs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registration_refusal: Option<WireMemberRegistrationHookCall>,
    /// Present when a mob start deferred the member's custody restore instead
    /// of failing the whole start: which restore, and the cause its last
    /// attempt met. Every operation on the member re-attempts it first.
    /// Absent-omitted for byte-compat with released SDKs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custody_deferred: Option<WireMemberCustodyDeferral>,
}

/// A member's custody restore a mob start deferred, as its status shows it.
/// Advisory: its vocabularies may grow, and a reader surfaces a value it does
/// not know instead of refusing it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireMemberCustodyDeferral {
    /// The deferred restore.
    pub restore: WireMemberCustodyRestore,
    /// The cause its last attempt met.
    pub cause: WireMemberCustodyDeferralCause,
}

/// Which startup restore of a member's custody a mob start deferred. The
/// vocabulary may grow: a restore this version does not know reads as
/// [`Self::Unknown`] with the value as it was sent, and is written back the
/// same.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(from = "String", into = "String")]
#[non_exhaustive]
pub enum WireMemberCustodyRestore {
    /// The operation binding of a member whose restore failed at the start.
    StartupBinding,
    /// A retiring member's local cleanup delivery custody.
    CleanupDelivery,
    /// A restore this version does not know, as it was sent.
    Unknown(String),
}

impl WireMemberCustodyRestore {
    /// The value on the wire.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::StartupBinding => "startup_binding",
            Self::CleanupDelivery => "cleanup_delivery",
            Self::Unknown(raw) => raw,
        }
    }
}

impl From<String> for WireMemberCustodyRestore {
    fn from(raw: String) -> Self {
        match raw.as_str() {
            "startup_binding" => Self::StartupBinding,
            "cleanup_delivery" => Self::CleanupDelivery,
            _ => Self::Unknown(raw),
        }
    }
}

impl From<WireMemberCustodyRestore> for String {
    fn from(restore: WireMemberCustodyRestore) -> Self {
        match restore {
            WireMemberCustodyRestore::Unknown(raw) => raw,
            known => known.as_str().to_owned(),
        }
    }
}

/// The cause a deferred member custody restore last met. The vocabulary may
/// grow: a cause this version does not know reads as [`Self::Unknown`] with
/// the value as it was sent, and is written back the same.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(from = "String", into = "String")]
#[non_exhaustive]
pub enum WireMemberCustodyDeferralCause {
    /// Another runtime owner on the realm hosts the member's session.
    ServedElsewhere,
    /// The member session's hosting claim cannot be taken on this realm.
    HostingUnavailable,
    /// The member's durable tail could not be proven, and its recovery kept
    /// it.
    DurableTailUnprovable,
    /// A cause this version does not know, as it was sent.
    Unknown(String),
    /// The store could not serve a read of the member's state now.
    StoreUnavailable,
    /// The member's persisted state cannot be read or decoded.
    StoreUnreadable,
}

impl WireMemberCustodyDeferralCause {
    /// The value on the wire.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::ServedElsewhere => "served_elsewhere",
            Self::HostingUnavailable => "hosting_unavailable",
            Self::DurableTailUnprovable => "durable_tail_unprovable",
            Self::StoreUnavailable => "store_unavailable",
            Self::StoreUnreadable => "store_unreadable",
            Self::Unknown(raw) => raw,
        }
    }
}

impl From<String> for WireMemberCustodyDeferralCause {
    fn from(raw: String) -> Self {
        match raw.as_str() {
            "served_elsewhere" => Self::ServedElsewhere,
            "hosting_unavailable" => Self::HostingUnavailable,
            "durable_tail_unprovable" => Self::DurableTailUnprovable,
            "store_unavailable" => Self::StoreUnavailable,
            "store_unreadable" => Self::StoreUnreadable,
            _ => Self::Unknown(raw),
        }
    }
}

impl From<WireMemberCustodyDeferralCause> for String {
    fn from(cause: WireMemberCustodyDeferralCause) -> Self {
        match cause {
            WireMemberCustodyDeferralCause::Unknown(raw) => raw,
            known => known.as_str().to_owned(),
        }
    }
}

/// The schema of the advisory custody vocabularies: the values this version
/// knows. A reader accepts any other string as unknown.
#[cfg(feature = "schema")]
mod custody_deferral_schema {
    /// Which startup restore of a member's custody a mob start deferred. The
    /// vocabulary may grow: a reader surfaces a restore it does not know
    /// instead of refusing it.
    #[derive(schemars::JsonSchema)]
    #[schemars(rename_all = "snake_case")]
    #[allow(dead_code)]
    pub(super) enum WireMemberCustodyRestore {
        /// The operation binding of a member whose restore failed at the start.
        StartupBinding,
        /// A retiring member's local cleanup delivery custody.
        CleanupDelivery,
    }

    /// The cause a deferred member custody restore last met. The vocabulary
    /// may grow: a reader surfaces a cause it does not know instead of
    /// refusing it.
    #[derive(schemars::JsonSchema)]
    #[schemars(rename_all = "snake_case")]
    #[allow(dead_code)]
    pub(super) enum WireMemberCustodyDeferralCause {
        /// Another runtime owner on the realm hosts the member's session.
        ServedElsewhere,
        /// The member session's hosting claim cannot be taken on this realm.
        HostingUnavailable,
        /// The member's durable tail could not be proven, and its recovery kept
        /// it.
        DurableTailUnprovable,
        /// The store could not serve a read of the member's state now.
        StoreUnavailable,
        /// The member's persisted state cannot be read or decoded.
        StoreUnreadable,
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for WireMemberCustodyRestore {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "WireMemberCustodyRestore".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        <custody_deferral_schema::WireMemberCustodyRestore as schemars::JsonSchema>::json_schema(
            generator,
        )
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for WireMemberCustodyDeferralCause {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "WireMemberCustodyDeferralCause".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        <custody_deferral_schema::WireMemberCustodyDeferralCause as schemars::JsonSchema>::json_schema(
            generator,
        )
    }
}

/// The member registration hook call that refused a restored member's
/// registration.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireMemberRegistrationHookCall {
    /// The host refused to select the member's destination.
    SelectDestination,
    /// The host refused to select the agent the member's registration acts as.
    SelectAgentMandate,
    /// The host refused the member's prepared tool surface.
    PrepareMemberSurface,
    /// The host refused the member's built tool surface.
    VerifyMemberSurface,
}

/// Why a member status read carries no observation of the member's session
/// view.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireMemberPreviewUnavailable {
    /// The bounded session-view read did not finish before the status
    /// observation deadline.
    ObservationDeadline,
    /// The session-view read failed.
    ReadFailed,
    /// The member's bound session has no readable view (absent or archived).
    SessionAbsent,
    /// The member is retiring; a status read of a retiring member is answered
    /// without reading its session.
    NotObservedWhileRetiring,
    /// The store refuses to read the member's session until its realm is
    /// reopened (a host store whose scope of the session, or whose realm, is
    /// poisoned). Later reads of the member answer the same until then.
    StoreRefused,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireMemberRunState {
    Idle,
    RunOpen,
    Unknown,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireMemberHealthClass {
    Healthy,
    Degraded,
    Wedged,
    Unknown,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireMemberProgressEvent {
    ExecutionAdvanced,
    BecameIdle,
    Unchanged,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireMemberProgressSnapshot {
    pub run_state: WireMemberRunState,
    pub in_flight_work: u64,
    pub last_progress_at_ms: u64,
    pub last_progress_event: WireMemberProgressEvent,
    pub health: WireMemberHealthClass,
}

/// Response payload for `mob/snapshot`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobSnapshotResult {
    pub mob_id: String,
    pub status: WireMobLifecycleStatus,
    pub members: Vec<MobMemberListEntryWire>,
}

/// Request payload for `mob/member_inbox`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct MobMemberInboxParams {
    pub mob_id: String,
    pub agent_identity: String,
    /// How many of the most recently ended inputs to read. Absent reads 16;
    /// the read never gives more than the runtime's maximum of 512.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_tail: Option<u32>,
}

tolerant_wire_vocabulary! {
    /// Whether a `mob/member_inbox` answer may leave something out because
    /// of who asked. It is said from the caller alone, never from whether
    /// something was left out. The vocabulary may grow: a reader keeps a word
    /// it does not know and never reads it as `complete`.
    pub enum WireMemberInboxCompleteness, schema member_inbox_completeness_schema {
        /// Nothing is left out because of who asked.
        Complete => "complete",
        /// Rows and counts may be left out; the answer does not say whether
        /// any are.
        MayBeIncomplete => "may_be_incomplete",
    }
}

tolerant_wire_vocabulary! {
    /// Why a part of a `mob/member_inbox` answer was not read. The vocabulary
    /// may grow: a reader keeps a word it does not know; the part is still
    /// not read.
    pub enum WireMemberInboxUnreadCause, schema member_inbox_unread_cause_schema {
        /// The member has no session: it is not built.
        MemberNotBuilt => "member_not_built",
        /// The member's session has no comms runtime this host can read.
        NoCommsRuntime => "no_comms_runtime",
        /// The comms runtime refused the read.
        CommsReadFailed => "comms_read_failed",
        /// The mob has no runtime adapter: the input ledger is not readable
        /// here.
        NoRuntimeAdapter => "no_runtime_adapter",
        /// The runtime refused the read.
        RuntimeReadFailed => "runtime_read_failed",
        /// Not read, for a cause this version does not name.
        NotRead => "not_read",
    }
}

tolerant_wire_vocabulary! {
    /// What kind of item a member's comms queue holds or handed off. The
    /// vocabulary may grow: a reader keeps a word it does not know.
    pub enum WireMemberInboxItemKind, schema member_inbox_item_kind_schema {
        /// A message from a peer.
        Message => "message",
        /// A request from a peer, which expects a response.
        Request => "request",
        /// A response to a request.
        Response => "response",
        /// An acknowledgement.
        Ack => "ack",
        /// An event that names no sending peer.
        PlainEvent => "plain_event",
    }
}

/// Who sent a row of a `mob/member_inbox` answer. A kind this version does
/// not know reads as `not_known`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum WireMemberInboxSender {
    /// A member of the same mob.
    Member { agent_identity: String },
    /// A comms peer that is no member of the mob.
    Peer {
        peer_id: String,
        /// The display name fixed at ingress. Not an identity.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_name: Option<String>,
    },
    /// No peer sent it: an operator's input, a flow step, an external event
    /// or the system's own.
    NoPeer,
    /// The record no longer says who sent it.
    #[serde(other)]
    NotKnown,
}

/// An item the member's comms queue holds: arrived, not yet taken by the
/// runtime.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WireMemberInboxQueuedRow {
    pub from: WireMemberInboxSender,
    pub kind: WireMemberInboxItemKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interaction_id: Option<String>,
    /// When the queue admitted the item (RFC 3339, UTC, milliseconds). Left
    /// out where the queue held no clock for it or the clock is no date.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_at: Option<String>,
}

/// How an admitted input ended, in the runtime's own form: `outcome_type`
/// names the outcome, and the members beside it are that outcome's own (the
/// input that superseded it, the reason it was abandoned). The outcomes may
/// grow: a reader keeps an `outcome_type` it does not know.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WireMemberInboxInputOutcome {
    pub outcome_type: String,
    #[serde(flatten)]
    pub detail: std::collections::BTreeMap<String, serde_json::Value>,
}

/// One admitted input of the member, as its runtime's ledger holds it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WireMemberInboxInputRow {
    pub input_id: String,
    pub from: WireMemberInboxSender,
    /// The input's lifecycle phase, in the runtime's own word (`queued`,
    /// `staged`, `applied`, ...). The phases may grow: a reader keeps a word
    /// it does not know.
    pub phase: String,
    /// When the input was admitted (RFC 3339, UTC, milliseconds).
    pub admitted_at: String,
    /// When the input last changed (RFC 3339, UTC, milliseconds).
    pub updated_at: String,
    /// The session's number of this input among all it admitted. Left out
    /// of an answer that may be incomplete: the session numbers every
    /// sender's inputs with one counter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admission_sequence: Option<u64>,
    /// How the input ended, for an ended input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<WireMemberInboxInputOutcome>,
}

/// How an item left the member's comms queue. A `by` this version does not
/// know reads as `not_known`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "by", rename_all = "snake_case")]
#[non_exhaustive]
pub enum WireMemberInboxDeliveredOutcome {
    /// The runtime's admission answered it; `answer` is the runtime's own
    /// word for how. The answers may grow: a reader keeps a word it does not
    /// know.
    Runtime { answer: String },
    /// It was handed to the control consumer; no runtime admission stands
    /// behind it.
    Control,
    /// An outcome this version does not name.
    #[serde(other)]
    NotKnown,
}

/// An item the member's comms queue handed off, among the most recent ones
/// of its sender.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WireMemberInboxDeliveredRow {
    pub from: WireMemberInboxSender,
    pub kind: WireMemberInboxItemKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interaction_id: Option<String>,
    /// When the queue admitted the item (RFC 3339, UTC, milliseconds). Left
    /// out where the clock is no date.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_at: Option<String>,
    /// When the queue handed the item off (RFC 3339, UTC, milliseconds).
    /// Left out where the clock is no date.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivered_at: Option<String>,
    pub outcome: WireMemberInboxDeliveredOutcome,
    /// The runtime input the item became, while one is recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_id: Option<String>,
}

/// One part of a `mob/member_inbox` answer, in one of three states that a
/// reader keeps apart: `observed` with the value that was read,
/// `not_observed` with the cause it was not read, or `hidden` from this
/// caller. Neither of the last two says anything about the value: a part
/// that is not observed is never an empty list and never a zero. A reader
/// that does not know a part's `state` refuses the part; it never reads it
/// as observed. The enum is non-exhaustive: a Rust match on it outside this
/// crate takes a wildcard arm, and that arm never reads the part as
/// observed either.
macro_rules! member_inbox_part {
    ($(#[$meta:meta])* $name:ident, $value:ty) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
        #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
        #[serde(tag = "state", rename_all = "snake_case")]
        #[non_exhaustive]
        pub enum $name {
            /// The part was read, and this is its value.
            Observed { value: $value },
            /// The read did not reach the part.
            NotObserved { cause: WireMemberInboxUnreadCause },
            /// The caller is not shown this part.
            Hidden,
        }

        impl $name {
            /// The value, when the part was read.
            #[must_use]
            pub fn value(&self) -> Option<&$value> {
                match self {
                    Self::Observed { value } => Some(value),
                    Self::NotObserved { .. } | Self::Hidden => None,
                }
            }
        }
    };
}

member_inbox_part! {
    /// The queued items of a `mob/member_inbox` answer: observed, not
    /// observed with its cause, or hidden.
    WireMemberInboxQueuedPart, Vec<WireMemberInboxQueuedRow>
}

member_inbox_part! {
    /// A list of admitted inputs of a `mob/member_inbox` answer (waiting,
    /// running or ended): observed, not observed with its cause, or hidden.
    WireMemberInboxInputsPart, Vec<WireMemberInboxInputRow>
}

member_inbox_part! {
    /// The kept hand-offs of a `mob/member_inbox` answer: observed, not
    /// observed with its cause, or hidden.
    WireMemberInboxDeliveredPart, Vec<WireMemberInboxDeliveredRow>
}

member_inbox_part! {
    /// A count of a `mob/member_inbox` answer: observed, not observed with
    /// its cause, or hidden.
    WireMemberInboxCountPart, u64
}

/// What one sender has with the member now, counted over the rows the
/// answer shows. Each count is a part: a count of a part that was not read
/// is `not_observed` with that part's cause, never a zero.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WireMemberInboxSenderCounts {
    pub from: WireMemberInboxSender,
    /// Items of this sender the comms queue holds now.
    pub queued: WireMemberInboxCountPart,
    /// Admitted inputs of this sender that wait for a run.
    pub waiting: WireMemberInboxCountPart,
    /// Admitted inputs of this sender a run has taken.
    pub running: WireMemberInboxCountPart,
    /// How many of this sender's hand-offs the queue keeps a row of now. It
    /// is no count of what the sender ever sent.
    pub delivered_kept: WireMemberInboxCountPart,
}

/// Response payload for `mob/member_inbox`: one member's inbox as the caller
/// is shown it. No row holds the content of a message, and the answer holds
/// no total and no count of what it leaves out.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct MobMemberInboxResult {
    pub mob_id: String,
    pub agent_identity: String,
    pub completeness: WireMemberInboxCompleteness,
    /// The items the member's comms queue holds and the runtime has not
    /// taken yet.
    pub queued: WireMemberInboxQueuedPart,
    /// The admitted inputs that wait for a run, in the backlog's order.
    pub waiting: WireMemberInboxInputsPart,
    /// The admitted inputs a run has taken and not consumed yet.
    pub running: WireMemberInboxInputsPart,
    /// The hand-offs the comms queue keeps, oldest first.
    pub delivered: WireMemberInboxDeliveredPart,
    /// The inputs that ended most recently, oldest first.
    pub ended: WireMemberInboxInputsPart,
    /// Counts per sender the answer shows, ordered by sender: the senders
    /// seen in the parts that were read. Left out when none of `queued`,
    /// `waiting` and `running` was read: such an answer names no senders,
    /// and an absent list is not an empty one. An empty list says that what
    /// was read of them held no sender's item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub senders: Option<Vec<WireMemberInboxSenderCounts>>,
}

impl MobMemberInboxParams {
    /// A request for the inbox of `agent_identity` in mob `mob_id`. With
    /// `ended_tail` left out the read gives its default number of ended
    /// inputs. The struct may gain members: outside this crate it is built
    /// here, never by a literal.
    #[must_use]
    pub fn new(mob_id: String, agent_identity: String, ended_tail: Option<u32>) -> Self {
        Self {
            mob_id,
            agent_identity,
            ended_tail,
        }
    }
}

impl WireMemberInboxQueuedRow {
    /// A queued item, member by member. The struct may gain members: outside
    /// this crate it is built here, never by a literal.
    #[must_use]
    pub fn new(
        from: WireMemberInboxSender,
        kind: WireMemberInboxItemKind,
        interaction_id: Option<String>,
        queued_at: Option<String>,
    ) -> Self {
        Self {
            from,
            kind,
            interaction_id,
            queued_at,
        }
    }
}

impl WireMemberInboxInputOutcome {
    /// How an input ended: the outcome's name and the outcome's own members.
    /// The struct may gain members: outside this crate it is built here,
    /// never by a literal.
    #[must_use]
    pub fn new(
        outcome_type: String,
        detail: std::collections::BTreeMap<String, serde_json::Value>,
    ) -> Self {
        Self {
            outcome_type,
            detail,
        }
    }
}

impl WireMemberInboxInputRow {
    /// An admitted input, member by member. The struct may gain members:
    /// outside this crate it is built here, never by a literal.
    #[must_use]
    pub fn new(
        input_id: String,
        from: WireMemberInboxSender,
        phase: String,
        admitted_at: String,
        updated_at: String,
        admission_sequence: Option<u64>,
        outcome: Option<WireMemberInboxInputOutcome>,
    ) -> Self {
        Self {
            input_id,
            from,
            phase,
            admitted_at,
            updated_at,
            admission_sequence,
            outcome,
        }
    }
}

impl WireMemberInboxDeliveredRow {
    /// A hand-off the queue keeps, member by member. The struct may gain
    /// members: outside this crate it is built here, never by a literal.
    #[must_use]
    pub fn new(
        from: WireMemberInboxSender,
        kind: WireMemberInboxItemKind,
        interaction_id: Option<String>,
        queued_at: Option<String>,
        delivered_at: Option<String>,
        outcome: WireMemberInboxDeliveredOutcome,
        input_id: Option<String>,
    ) -> Self {
        Self {
            from,
            kind,
            interaction_id,
            queued_at,
            delivered_at,
            outcome,
            input_id,
        }
    }
}

impl WireMemberInboxSenderCounts {
    /// One sender's counts, member by member. The struct may gain members:
    /// outside this crate it is built here, never by a literal.
    #[must_use]
    pub fn new(
        from: WireMemberInboxSender,
        queued: WireMemberInboxCountPart,
        waiting: WireMemberInboxCountPart,
        running: WireMemberInboxCountPart,
        delivered_kept: WireMemberInboxCountPart,
    ) -> Self {
        Self {
            from,
            queued,
            waiting,
            running,
            delivered_kept,
        }
    }
}

impl MobMemberInboxResult {
    /// The answer, member by member. The struct may gain members: outside
    /// this crate it is built here, never by a literal.
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        mob_id: String,
        agent_identity: String,
        completeness: WireMemberInboxCompleteness,
        queued: WireMemberInboxQueuedPart,
        waiting: WireMemberInboxInputsPart,
        running: WireMemberInboxInputsPart,
        delivered: WireMemberInboxDeliveredPart,
        ended: WireMemberInboxInputsPart,
        senders: Option<Vec<WireMemberInboxSenderCounts>>,
    ) -> Self {
        Self {
            mob_id,
            agent_identity,
            completeness,
            queued,
            waiting,
            running,
            delivered,
            ended,
            senders,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod member_inbox_wire_tests {
    use super::*;
    use serde_json::json;

    fn member(name: &str) -> WireMemberInboxSender {
        WireMemberInboxSender::Member {
            agent_identity: name.to_owned(),
        }
    }

    /// Each constructor puts every argument into the member of its own name:
    /// a value built by `new` equals the one written member by member. The
    /// arguments of one type differ in value, so two that changed places
    /// would show.
    #[test]
    fn a_constructor_puts_every_argument_into_its_own_member() {
        let clock = |millis: u32| format!("2026-01-02T03:04:05.{millis:03}Z");

        let params = MobMemberInboxParams::new("mob-1".to_owned(), "desk".to_owned(), Some(4));
        assert_eq!(
            params,
            MobMemberInboxParams {
                mob_id: "mob-1".to_owned(),
                agent_identity: "desk".to_owned(),
                ended_tail: Some(4),
            }
        );

        let queued_row = WireMemberInboxQueuedRow::new(
            member("scout"),
            WireMemberInboxItemKind::Request,
            Some("i-1".to_owned()),
            Some(clock(1)),
        );
        assert_eq!(
            queued_row,
            WireMemberInboxQueuedRow {
                from: member("scout"),
                kind: WireMemberInboxItemKind::Request,
                interaction_id: Some("i-1".to_owned()),
                queued_at: Some(clock(1)),
            }
        );

        let detail =
            std::collections::BTreeMap::from([("superseded_by".to_owned(), json!("in-2"))]);
        let outcome = WireMemberInboxInputOutcome::new("superseded".to_owned(), detail.clone());
        assert_eq!(
            outcome,
            WireMemberInboxInputOutcome {
                outcome_type: "superseded".to_owned(),
                detail,
            }
        );

        let input_row = WireMemberInboxInputRow::new(
            "in-1".to_owned(),
            member("scout"),
            "queued".to_owned(),
            clock(6),
            clock(7),
            Some(9),
            Some(outcome.clone()),
        );
        assert_eq!(
            input_row,
            WireMemberInboxInputRow {
                input_id: "in-1".to_owned(),
                from: member("scout"),
                phase: "queued".to_owned(),
                admitted_at: clock(6),
                updated_at: clock(7),
                admission_sequence: Some(9),
                outcome: Some(outcome),
            }
        );

        let delivered_row = WireMemberInboxDeliveredRow::new(
            member("scout"),
            WireMemberInboxItemKind::Message,
            Some("i-2".to_owned()),
            Some(clock(2)),
            Some(clock(3)),
            WireMemberInboxDeliveredOutcome::Control,
            Some("in-3".to_owned()),
        );
        assert_eq!(
            delivered_row,
            WireMemberInboxDeliveredRow {
                from: member("scout"),
                kind: WireMemberInboxItemKind::Message,
                interaction_id: Some("i-2".to_owned()),
                queued_at: Some(clock(2)),
                delivered_at: Some(clock(3)),
                outcome: WireMemberInboxDeliveredOutcome::Control,
                input_id: Some("in-3".to_owned()),
            }
        );

        let count = |value: u64| WireMemberInboxCountPart::Observed { value };
        let counts = WireMemberInboxSenderCounts::new(
            member("scout"),
            count(1),
            count(2),
            count(3),
            count(4),
        );
        assert_eq!(
            counts,
            WireMemberInboxSenderCounts {
                from: member("scout"),
                queued: count(1),
                waiting: count(2),
                running: count(3),
                delivered_kept: count(4),
            }
        );

        let result = MobMemberInboxResult::new(
            "mob-1".to_owned(),
            "desk".to_owned(),
            WireMemberInboxCompleteness::MayBeIncomplete,
            WireMemberInboxQueuedPart::Observed {
                value: vec![queued_row.clone()],
            },
            WireMemberInboxInputsPart::Observed {
                value: vec![input_row.clone()],
            },
            WireMemberInboxInputsPart::NotObserved {
                cause: WireMemberInboxUnreadCause::NoRuntimeAdapter,
            },
            WireMemberInboxDeliveredPart::Observed {
                value: vec![delivered_row.clone()],
            },
            WireMemberInboxInputsPart::Hidden,
            Some(vec![counts.clone()]),
        );
        assert_eq!(
            result,
            MobMemberInboxResult {
                mob_id: "mob-1".to_owned(),
                agent_identity: "desk".to_owned(),
                completeness: WireMemberInboxCompleteness::MayBeIncomplete,
                queued: WireMemberInboxQueuedPart::Observed {
                    value: vec![queued_row],
                },
                waiting: WireMemberInboxInputsPart::Observed {
                    value: vec![input_row],
                },
                running: WireMemberInboxInputsPart::NotObserved {
                    cause: WireMemberInboxUnreadCause::NoRuntimeAdapter,
                },
                delivered: WireMemberInboxDeliveredPart::Observed {
                    value: vec![delivered_row],
                },
                ended: WireMemberInboxInputsPart::Hidden,
                senders: Some(vec![counts]),
            }
        );
    }

    /// The answer's spelling, member by member: the three states of a part,
    /// the four sender kinds, the three hand-off outcomes, the clocks left
    /// out where there is none, and the runtime's own form of an input's
    /// end.
    #[test]
    fn the_answer_is_spelled_as_the_read_spells_it() {
        let result = MobMemberInboxResult {
            mob_id: "mob-1".to_owned(),
            agent_identity: "desk".to_owned(),
            completeness: WireMemberInboxCompleteness::MayBeIncomplete,
            queued: WireMemberInboxQueuedPart::Observed {
                value: vec![WireMemberInboxQueuedRow {
                    from: member("scout"),
                    kind: WireMemberInboxItemKind::Request,
                    interaction_id: Some("i-1".to_owned()),
                    queued_at: None,
                }],
            },
            waiting: WireMemberInboxInputsPart::Observed {
                value: vec![WireMemberInboxInputRow {
                    input_id: "in-1".to_owned(),
                    from: WireMemberInboxSender::Peer {
                        peer_id: "peer-1".to_owned(),
                        display_name: None,
                    },
                    phase: "queued".to_owned(),
                    admitted_at: "2026-01-02T03:04:05.006Z".to_owned(),
                    updated_at: "2026-01-02T03:04:05.007Z".to_owned(),
                    admission_sequence: None,
                    outcome: None,
                }],
            },
            running: WireMemberInboxInputsPart::NotObserved {
                cause: WireMemberInboxUnreadCause::NoRuntimeAdapter,
            },
            delivered: WireMemberInboxDeliveredPart::Hidden,
            ended: WireMemberInboxInputsPart::Hidden,
            senders: Some(vec![WireMemberInboxSenderCounts {
                from: member("scout"),
                queued: WireMemberInboxCountPart::Observed { value: 1 },
                waiting: WireMemberInboxCountPart::Observed { value: 0 },
                running: WireMemberInboxCountPart::NotObserved {
                    cause: WireMemberInboxUnreadCause::NoRuntimeAdapter,
                },
                delivered_kept: WireMemberInboxCountPart::Hidden,
            }]),
        };
        let wire = json!({
            "mob_id": "mob-1",
            "agent_identity": "desk",
            "completeness": "may_be_incomplete",
            "queued": {"state": "observed", "value": [
                {"from": {"kind": "member", "agent_identity": "scout"},
                 "kind": "request", "interaction_id": "i-1"}
            ]},
            "waiting": {"state": "observed", "value": [
                {"input_id": "in-1", "from": {"kind": "peer", "peer_id": "peer-1"},
                 "phase": "queued", "admitted_at": "2026-01-02T03:04:05.006Z",
                 "updated_at": "2026-01-02T03:04:05.007Z"}
            ]},
            "running": {"state": "not_observed", "cause": "no_runtime_adapter"},
            "delivered": {"state": "hidden"},
            "ended": {"state": "hidden"},
            "senders": [
                {"from": {"kind": "member", "agent_identity": "scout"},
                 "queued": {"state": "observed", "value": 1},
                 "waiting": {"state": "observed", "value": 0},
                 "running": {"state": "not_observed", "cause": "no_runtime_adapter"},
                 "delivered_kept": {"state": "hidden"}}
            ]
        });
        assert_eq!(serde_json::to_value(&result).expect("serialize"), wire);
        assert_eq!(
            serde_json::from_value::<MobMemberInboxResult>(wire).expect("deserialize"),
            result
        );

        let delivered = WireMemberInboxDeliveredRow {
            from: WireMemberInboxSender::NoPeer,
            kind: WireMemberInboxItemKind::PlainEvent,
            interaction_id: None,
            queued_at: Some("2026-01-02T03:04:05.006Z".to_owned()),
            delivered_at: None,
            outcome: WireMemberInboxDeliveredOutcome::Runtime {
                answer: "accepted".to_owned(),
            },
            input_id: Some("in-2".to_owned()),
        };
        assert_eq!(
            serde_json::to_value(&delivered).expect("serialize"),
            json!({
                "from": {"kind": "no_peer"},
                "kind": "plain_event",
                "queued_at": "2026-01-02T03:04:05.006Z",
                "outcome": {"by": "runtime", "answer": "accepted"},
                "input_id": "in-2"
            })
        );
        assert_eq!(
            serde_json::to_value(WireMemberInboxDeliveredOutcome::Control).expect("serialize"),
            json!({"by": "control"})
        );
        assert_eq!(
            serde_json::to_value(WireMemberInboxDeliveredOutcome::NotKnown).expect("serialize"),
            json!({"by": "not_known"})
        );
        assert_eq!(
            serde_json::to_value(WireMemberInboxSender::NotKnown).expect("serialize"),
            json!({"kind": "not_known"})
        );
    }

    /// A sender's count is a part too: a bare number is refused, so a zero
    /// can never be said of a part that was not read. An answer that read
    /// nothing names no senders: the member is left out, and an absent list
    /// is not an empty one.
    #[test]
    fn a_senders_count_is_a_part_and_an_unread_inbox_names_no_senders() {
        let sender = |queued: serde_json::Value| {
            json!({
                "from": {"kind": "member", "agent_identity": "scout"},
                "queued": queued,
                "waiting": {"state": "not_observed", "cause": "no_runtime_adapter"},
                "running": {"state": "not_observed", "cause": "no_runtime_adapter"},
                "delivered_kept": {"state": "hidden"}
            })
        };
        let counts: WireMemberInboxSenderCounts =
            serde_json::from_value(sender(json!({"state": "observed", "value": 0})))
                .expect("counts");
        assert_eq!(counts.queued.value(), Some(&0));
        assert_eq!(counts.waiting.value(), None);
        assert_eq!(counts.running.value(), None);
        for bare in [json!(0), json!(1), json!("1"), json!(null)] {
            assert!(
                serde_json::from_value::<WireMemberInboxSenderCounts>(sender(bare.clone()))
                    .is_err(),
                "a bare {bare} is no count of a part"
            );
        }

        let unread = || WireMemberInboxInputsPart::NotObserved {
            cause: WireMemberInboxUnreadCause::MemberNotBuilt,
        };
        let result = MobMemberInboxResult {
            mob_id: "mob-1".to_owned(),
            agent_identity: "desk".to_owned(),
            completeness: WireMemberInboxCompleteness::Complete,
            queued: WireMemberInboxQueuedPart::NotObserved {
                cause: WireMemberInboxUnreadCause::MemberNotBuilt,
            },
            waiting: unread(),
            running: unread(),
            delivered: WireMemberInboxDeliveredPart::NotObserved {
                cause: WireMemberInboxUnreadCause::MemberNotBuilt,
            },
            ended: unread(),
            senders: None,
        };
        let wire = serde_json::to_value(&result).expect("serialize");
        assert!(
            wire.get("senders").is_none(),
            "an answer that read nothing names no senders: {wire}"
        );
        assert_eq!(
            serde_json::from_value::<MobMemberInboxResult>(wire.clone()).expect("deserialize"),
            result
        );
        let mut looked = wire;
        looked["senders"] = json!([]);
        let looked: MobMemberInboxResult = serde_json::from_value(looked).expect("deserialize");
        assert_eq!(looked.senders, Some(Vec::new()));
        assert_ne!(looked, result, "an empty list is not an absent one");
    }

    /// A part keeps its three states apart: an observed empty list is not a
    /// hidden part and not an unread one, a count that is hidden or unread
    /// is no zero, and a state this version does not know is refused, never
    /// read as observed.
    #[test]
    fn a_part_is_observed_not_observed_or_hidden_and_never_anything_else() {
        let empty: WireMemberInboxQueuedPart =
            serde_json::from_value(json!({"state": "observed", "value": []})).expect("observed");
        let hidden: WireMemberInboxQueuedPart =
            serde_json::from_value(json!({"state": "hidden"})).expect("hidden");
        let unread: WireMemberInboxQueuedPart =
            serde_json::from_value(json!({"state": "not_observed", "cause": "member_not_built"}))
                .expect("not observed");
        assert_eq!(empty.value(), Some(&Vec::new()));
        assert_eq!(hidden.value(), None);
        assert_eq!(unread.value(), None);
        assert_ne!(empty, hidden);
        assert_ne!(empty, unread);
        assert_ne!(hidden, unread);

        let count: WireMemberInboxCountPart =
            serde_json::from_value(json!({"state": "hidden"})).expect("hidden count");
        assert_eq!(count.value(), None);
        let zero: WireMemberInboxCountPart =
            serde_json::from_value(json!({"state": "observed", "value": 0})).expect("zero");
        assert_eq!(zero.value(), Some(&0));
        assert_ne!(count, zero);

        for refused in [
            json!({"state": "withheld"}),
            json!({"state": "withheld", "value": []}),
            json!({"value": []}),
            json!({"state": "observed"}),
            json!({"state": "not_observed"}),
            json!([]),
            json!(null),
        ] {
            assert!(
                serde_json::from_value::<WireMemberInboxQueuedPart>(refused.clone()).is_err(),
                "{refused} must not read as a part"
            );
        }
    }

    /// The words that may grow are kept as they were sent and written back
    /// the same; a sender kind or a hand-off `by` this version does not know
    /// reads as not known. No unknown word reads as `complete`.
    #[test]
    fn words_this_version_does_not_know_are_kept_and_never_read_as_complete() {
        let completeness: WireMemberInboxCompleteness =
            serde_json::from_value(json!("complete_for_this_host")).expect("word");
        assert_ne!(completeness, WireMemberInboxCompleteness::Complete);
        assert_eq!(
            serde_json::to_value(&completeness).expect("serialize"),
            json!("complete_for_this_host")
        );
        let cause: WireMemberInboxUnreadCause =
            serde_json::from_value(json!("member_on_another_host")).expect("word");
        assert_eq!(
            serde_json::to_value(&cause).expect("serialize"),
            json!("member_on_another_host")
        );
        let kind: WireMemberInboxItemKind = serde_json::from_value(json!("receipt")).expect("word");
        assert_eq!(
            serde_json::to_value(&kind).expect("serialize"),
            json!("receipt")
        );

        let sender: WireMemberInboxSender =
            serde_json::from_value(json!({"kind": "schedule", "schedule_id": "s-1"}))
                .expect("sender");
        assert_eq!(sender, WireMemberInboxSender::NotKnown);
        let outcome: WireMemberInboxDeliveredOutcome =
            serde_json::from_value(json!({"by": "relay", "to": "elsewhere"})).expect("outcome");
        assert_eq!(outcome, WireMemberInboxDeliveredOutcome::NotKnown);
    }

    /// An ended input's outcome is carried in the runtime's own form: the
    /// outcome's name and whatever stands beside it, a name this version
    /// does not know included.
    #[test]
    fn an_input_outcome_keeps_the_runtimes_own_form() {
        for wire in [
            json!({"outcome_type": "consumed"}),
            json!({"outcome_type": "superseded", "superseded_by": "in-9"}),
            json!({"outcome_type": "abandoned",
                   "reason": {"max_attempts_exhausted": {"attempts": 3}}}),
            json!({"outcome_type": "handed_over", "to": "another session"}),
        ] {
            let outcome: WireMemberInboxInputOutcome =
                serde_json::from_value(wire.clone()).expect("outcome");
            assert_eq!(
                Some(outcome.outcome_type.as_str()),
                wire["outcome_type"].as_str()
            );
            assert_eq!(serde_json::to_value(&outcome).expect("serialize"), wire);
        }
        assert!(
            serde_json::from_value::<WireMemberInboxInputOutcome>(json!({"reason": "stopped"}))
                .is_err(),
            "an outcome without its name is refused"
        );
    }

    /// The request names the mob and the member; the ended tail is optional
    /// and a member this version does not know is refused.
    #[test]
    fn the_request_refuses_a_member_it_does_not_know() {
        let params: MobMemberInboxParams =
            serde_json::from_value(json!({"mob_id": "mob-1", "agent_identity": "desk"}))
                .expect("params");
        assert_eq!(params.ended_tail, None);
        assert_eq!(
            serde_json::to_value(&params).expect("serialize"),
            json!({"mob_id": "mob-1", "agent_identity": "desk"})
        );
        let params: MobMemberInboxParams = serde_json::from_value(
            json!({"mob_id": "mob-1", "agent_identity": "desk", "ended_tail": 4}),
        )
        .expect("params");
        assert_eq!(params.ended_tail, Some(4));
        assert!(
            serde_json::from_value::<MobMemberInboxParams>(
                json!({"mob_id": "mob-1", "agent_identity": "desk", "caller": "scout"})
            )
            .is_err(),
            "the request names no caller"
        );
        assert!(
            serde_json::from_value::<MobMemberInboxParams>(
                json!({"mob_id": "mob-1", "agent_identity": "desk", "ended_tail": -1})
            )
            .is_err()
        );
    }
}

#[cfg(test)]
mod member_status_capability_tests {
    use super::*;

    #[test]
    fn member_status_result_round_trips_resolved_capabilities() -> Result<(), serde_json::Error> {
        let capabilities = crate::wire::WireResolvedModelCapabilities {
            vision: true,
            image_input: true,
            image_tool_results: false,
            inline_video: false,
            realtime: true,
            web_search: true,
            mid_conversation_system_messages: true,
            image_generation: true,
        };
        let result = MobMemberStatusResult {
            status: WireMobMemberStatus::Active,
            member_ref: WireMemberRef::encode("mob-1", "worker-1"),
            output_preview: None,
            error: None,
            tokens_used: 0,
            is_final: false,
            current_session_id: Some("session-1".to_string()),
            peer_connectivity: Some(WirePeerConnectivity::Known {
                snapshot: WirePeerConnectivitySnapshot {
                    reachable_peer_count: 1,
                    unknown_peer_count: 0,
                    unreachable_peers: Vec::new(),
                },
            }),
            kickoff: None,
            external_member: None,
            resolved_capabilities: Some(capabilities.clone()),
            progress: None,
            activity: None,
            detached_jobs: None,
            placement: None,
            control_reachability: None,
            comms_reachability: None,
            last_seen_ms: None,
            freshness_reason: None,
            lifecycle_capabilities: None,
            non_portable_disabled: None,
            preview_unavailable: None,
            registration_refusal: None,
            custody_deferred: None,
        };

        let json = serde_json::to_string(&result)?;
        assert!(json.contains("\"resolved_capabilities\""));
        let parsed: MobMemberStatusResult = serde_json::from_str(&json)?;
        assert_eq!(parsed.resolved_capabilities, Some(capabilities));
        Ok(())
    }
}

/// Response payload for `mob/destroy`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobDestroyResult {
    pub mob_id: String,
    pub ok: bool,
    pub destroy_report: WireMobDestroyReport,
}

/// Wire form of a mob destroy's report (`meerkat_mob::MobDestroyReport`),
/// field for field: a destroy result, a lifecycle destroy and the
/// `mob_destroy_incomplete` error data carry it. Members are their identity
/// strings. Empty lists are left out, and a missing flag reads as `false`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireMobDestroyReport {
    /// Members whose retirement the destroy forced.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub force_destroyed_members: Vec<String>,
    /// Remote members whose cleanup the destroy could not confirm.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub orphaned_remote_members: Vec<String>,
    /// Whether remote cleanup ran out of its deadline.
    #[serde(default)]
    pub remote_cleanup_deadline_exceeded: bool,
    /// Whether the mob's metadata was scrubbed.
    #[serde(default)]
    pub metadata_scrubbed: bool,
    /// Whether the mob's events were cleared.
    #[serde(default)]
    pub events_cleared: bool,
    /// Whether the mob's storage namespace was cleaned.
    #[serde(default)]
    pub namespace_cleaned: bool,
    /// Cleanup failures, as text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<String>,
    /// Members the destroy reloaded from their durable store and retired.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reloaded_members: Vec<String>,
    /// Members whose durability reload the runtime refused, with the typed
    /// refusal; retry the destroy later.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub member_reload_refusals: Vec<WireMobDestroyMemberRefusal>,
}

/// A member whose durability reload the runtime refused during a destroy.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireMobDestroyMemberRefusal {
    pub member: String,
    pub refusal: WireMemberReloadRefusal,
}

/// Why the runtime refused a member's durability reload.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WireMemberReloadRefusal {
    /// The runtime's recovery is repair-blocked, for example while a
    /// boundary commit past its deadline has not reported its durable
    /// outcome.
    RepairBlocked {
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        evidence_digest: Option<String>,
    },
    /// Forward compatibility: a refusal kind this version does not know.
    /// The server never sends it.
    #[serde(other)]
    Unknown,
}

/// The `data` of a `mob_destroy_incomplete` error: the destroy did not
/// finish, its report says what is left, and it can be retried.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireMobDestroyIncompleteData {
    /// Always `mob_destroy_incomplete`.
    pub code: String,
    pub destroy_report: WireMobDestroyReport,
    pub retryable: bool,
}

impl WireMobDestroyIncompleteData {
    /// The `code` of this error data.
    pub const CODE: &'static str = "mob_destroy_incomplete";

    /// The retryable incomplete-destroy data for `destroy_report`.
    pub fn new(destroy_report: WireMobDestroyReport) -> Self {
        Self {
            code: Self::CODE.to_string(),
            destroy_report,
            retryable: true,
        }
    }
}

/// Request payload for `mob/claim_callback_route`.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobClaimCallbackRouteParams {
    pub mob_id: String,
    /// The claim token `mob/create` returned to the mob's creator.
    pub claim_token: String,
}

impl std::fmt::Debug for MobClaimCallbackRouteParams {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MobClaimCallbackRouteParams")
            .field("mob_id", &self.mob_id)
            .field("claim_token", &"[REDACTED]")
            .finish()
    }
}

/// Response payload for `mob/claim_callback_route`: the calling connection
/// now holds the mob's member callback route.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobClaimCallbackRouteResult {
    pub mob_id: String,
}

/// Response payload for `mob/rotate_supervisor`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobRotateSupervisorResult {
    pub mob_id: String,
    pub ok: bool,
    pub report: SupervisorRotationReportWire,
}

/// Confirmed supervisor rotation report returned by `mob/rotate_supervisor`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SupervisorRotationReportWire {
    pub previous_epoch: u64,
    pub current_epoch: u64,
    pub public_peer_id: String,
}

/// Discriminator kind for the supervisor-rotation-incomplete error details.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum SupervisorRotationIncompleteKind {
    SupervisorRotationIncomplete,
}

/// Which authority a supervisor-rotation retry validates against.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum SupervisorRotationRetryAuthority {
    PendingRotation,
    PreRotation,
}

/// Durability scope of a supervisor-rotation retry.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum SupervisorRotationRetryScope {
    Durable,
    PreRotation,
}

/// Typed details of `MobError::SupervisorRotationIncomplete` on the wire.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub struct SupervisorRotationIncompleteDetailsWire {
    pub kind: SupervisorRotationIncompleteKind,
    pub previous_epoch: u64,
    pub attempted_epoch: u64,
    pub attempted_public_peer_id: String,
    pub rotated_peer_count: usize,
    pub rollback_succeeded: bool,
    pub pending_authority_recorded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rollback_error: Option<String>,
    pub retry_authority: SupervisorRotationRetryAuthority,
    pub retry_scope: SupervisorRotationRetryScope,
}

/// JSON-RPC `error.data` payload for an incomplete supervisor rotation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub struct SupervisorRotationIncompleteDataWire {
    pub code: String,
    pub message: String,
    pub details: SupervisorRotationIncompleteDetailsWire,
}

/// Shared request payload for mob readiness waits.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobWaitParams {
    pub mob_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_ids: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
}

/// Response payload for `mob/wait_kickoff` and `mob/wait_ready`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobWaitMembersResult {
    pub members: Vec<Value>,
}

/// Response payload for `mob/cancel_work`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobCancelWorkResult {
    pub mob_id: String,
    pub ok: bool,
}

/// Response payload for `mob/cancel_all_work`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobCancelAllWorkResult {
    pub mob_id: String,
    pub ok: bool,
}

/// Request payload for `mob/profile/create`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobProfileCreateParams {
    pub name: String,
    pub profile: MobProfileInput,
}

/// Request payload for `mob/profile/get`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobProfileNameParams {
    pub name: String,
}

/// Request payload for `mob/profile/update`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobProfileUpdateParams {
    pub name: String,
    pub profile: MobProfileInput,
    pub expected_revision: u64,
}

/// Request payload for `mob/profile/delete`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobProfileDeleteParams {
    pub name: String,
    pub expected_revision: u64,
}

/// Stored realm profile projection returned by `mob/profile/*`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobProfileLookupResult {
    #[serde(default)]
    pub not_found: bool,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<WireMobProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

/// Response payload for `mob/profile/list`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobProfileListResult {
    pub profiles: Vec<MobProfileLookupResult>,
}

/// Response payload for `mob/profile/delete`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobProfileDeleteResult {
    pub name: String,
    pub deleted_revision: u64,
}

/// Request payload for `mob/stream_open`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobStreamOpenParams {
    pub mob_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_identity: Option<String>,
    /// Resume the member stream `agent_identity` names right after this
    /// position: the events the member still retains after it are replayed,
    /// then the stream is live. Absent opens the stream live. A mob-wide
    /// stream (no `agent_identity`) takes no cursor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<MobStreamCursor>,
}

/// A position in a mob member's event sequence: the `epoch` a member
/// `mob/stream_event` names and the `seq` of its event (`event.seq`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobStreamCursor {
    /// The sequence space of the position (a UUID).
    pub epoch: String,
    /// The last envelope sequence the client received in that space.
    pub seq: u64,
}

/// Response payload for `mob/stream_open`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobStreamOpenResult {
    pub stream_id: String,
    pub opened: bool,
}

/// Request payload for `mob/stream_close`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobStreamCloseParams {
    pub stream_id: String,
}

/// Response payload for `mob/stream_close`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobStreamCloseResult {
    pub stream_id: String,
    pub closed: bool,
    pub already_closed: bool,
}

/// Origin for `MobSubmitWorkParams`. Replaces the prior free-form
/// `origin: Option<String>` shape.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireWorkOrigin {
    #[default]
    External,
    Internal,
}

/// Request payload for `mob/submit_work`.
///
/// Identifies the member through the opaque [`WireMemberRef`] handle the
/// server resolves against the live roster — callers do not pass
/// `generation` or `fence_token`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobSubmitWorkParams {
    pub member_ref: WireMemberRef,
    /// Optional caller-supplied work reference. When absent the server
    /// generates a fresh UUID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_ref: Option<String>,
    pub content: WireContentInput,
    #[serde(default)]
    pub origin: WireWorkOrigin,
    /// Host-attached injected context delivered alongside the work content.
    /// Each entry materializes on the member as a separate typed
    /// injected-context transcript message immediately before the work
    /// content, in order. Deliverable to queue-mode turn-driven members;
    /// autonomous inbox delivery rejects it with a typed error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub injected_context: Option<Vec<WireContentInput>>,
    /// Host-regenerated request-only context for this work turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transient_turn_context: Option<meerkat_core::lifecycle::run_primitive::TurnRequestContext>,
    /// Durable kickoff objective correlation to stamp onto this delegated turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub objective_id: Option<String>,
}

/// Response payload for `mob/submit_work`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobSubmitWorkResult {
    pub mob_id: String,
    pub work_ref: String,
    pub member_ref: WireMemberRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub objective_id: Option<String>,
}

/// Explicitly concludes one machine-owned kickoff objective.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobConcludeObjectiveParams {
    pub member_ref: WireMemberRef,
    pub objective_id: String,
    pub outcome: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobConcludeObjectiveResult {
    pub member_ref: WireMemberRef,
    pub objective_id: String,
    pub concluded: bool,
}

/// Request payload for `mob/cancel_work`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobCancelWorkParams {
    pub mob_id: String,
    pub work_ref: String,
}

/// Request payload for `mob/cancel_all_work`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobCancelAllWorkParams {
    pub member_ref: WireMemberRef,
}

/// Filter for `mob/list_members_matching`. Non-empty / `Some` fields are
/// combined conjunctively; an empty filter matches every member.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobMemberFilterWire {
    /// Required exact matches on member labels.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
    /// Required profile name (role).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// Required canonical machine-projected member status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<WireMobMemberStatus>,
}

/// Request payload for `mob/list_members_matching`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobListMembersMatchingParams {
    pub mob_id: String,
    #[serde(default)]
    pub filter: MobMemberFilterWire,
}

/// Response payload for `mob/list_members_matching`. Each member is the raw
/// roster entry JSON.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobListMembersMatchingResult {
    #[serde(default)]
    pub members: Vec<Value>,
}

// ---------------------------------------------------------------------------
// Multi-host mob DTOs (V4): control scopes, host roster, remote history,
// grants, member live console. Types only — RPC catalog entries land with
// the surface phases.
// ---------------------------------------------------------------------------

/// Closed control-plane scope vocabulary (A9). Grants and bridge scope
/// denials speak exactly this set.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireControlScope {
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

/// Observer-computed reachability class (§7.5). A projection from typed
/// bridge/pump outcomes — never a membership fact, and a DIFFERENT fact
/// from the bridge's own `BridgePeerConnectivity`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireReachability {
    Reachable,
    Stale,
    Unreachable,
    Unknown,
}

/// Opaque host reference: the host's canonical comms `PeerId` string.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct WireHostRef(pub String);

/// Lifecycle capabilities available for a member at its placement (§19.L7).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WireMemberLifecycleCapabilities {
    pub transcript_edits: bool,
    pub revisions: bool,
    pub resume_after_restart: bool,
}

/// Host bind lifecycle phase as recorded by the controlling machine.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireHostBindPhase {
    Requested,
    Bound,
}

/// Wire mirror of the DSL `HostCapabilityFlags` single enumeration (§6.1) —
/// the machine owns the fact; this is its console projection.
///
/// Field vocabulary matches the machine maps and the domain
/// `HostCapabilityReport` exactly (ADJ-P7-1, FLAG-A2): `u64` protocol bounds
/// and an OPEN `BTreeSet<String>` provider vocabulary — a newer member host
/// advertising a provider this build's enum lacks must stay representable
/// (no silent caps).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WireHostCapabilityFlags {
    pub protocol_min: u64,
    pub protocol_max: u64,
    pub engine_version: String,
    pub durable_sessions: bool,
    pub autonomous_members: bool,
    pub hard_cancel_member: bool,
    #[serde(default)]
    pub tracked_input_cancel: bool,
    pub memory_store: bool,
    pub mcp: bool,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub resolvable_providers: std::collections::BTreeSet<String>,
    pub approval_forwarding: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_endpoint: Option<String>,
    /// The host's operator declared that members placed on the host act on
    /// work orders offered to them. Absent when not declared.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub member_work_orders: bool,
}

/// One tracked host row for `mob/hosts` (A13).
///
/// `endpoint`, `authority_epoch`, and `capabilities` are the CommitHostBind
/// facts — present for `Bound` hosts, typed-absent for a `Requested`-phase
/// host (an open or failed bind window commits nothing; fabricating empty
/// values would launder ceremony state into committed facts).
///
/// `control_reachability`/`last_seen_ms`/`freshness_reason` are fed by the
/// observer-local periodic `HostStatus` driver shared with orphan
/// reconciliation. They remain typed-absent until the first observation and
/// never become durable membership facts.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobHostStatus {
    pub host_id: WireHostRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    pub bind_phase: WireHostBindPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authority_epoch: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<WireHostCapabilityFlags>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_reachability: Option<WireReachability>,
    /// Observer-local monotonic ms since last verified contact.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freshness_reason: Option<String>,
    pub materialized_member_count: u64,
}

/// Response payload for `mob/hosts`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobHostsResult {
    pub hosts: Vec<MobHostStatus>,
}

/// One outstanding cross-host route-install obligation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireRouteInstallObligation {
    pub edge_a: String,
    pub edge_b: String,
    pub host: WireHostRef,
}

/// One outstanding host route install for an external-peer edge whose local
/// member is placed on `host`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireExternalRouteInstallObligation {
    /// The placed local member.
    pub local: String,
    /// The external peer's canonical peer id.
    pub peer_id: String,
    /// The external peer's display name (the edge key with `local`).
    pub peer_name: String,
    pub host: WireHostRef,
}

/// Response payload for the route-install status projection.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobRouteInstallsResult {
    pub outstanding: Vec<WireRouteInstallObligation>,
    /// Outstanding host route installs for external-peer edges of placed
    /// members. Absent on the wire when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outstanding_external: Vec<WireExternalRouteInstallObligation>,
    /// `true` only when neither ledger has an outstanding install.
    pub complete: bool,
}

/// Who attests a remotely-served projection (§7/§20): `HostClaimed` facts
/// are only what the owning host reports; `ControllingHostVerified` facts
/// were checked against controlling-machine records.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireProjectionProvenance {
    HostClaimed,
    ControllingHostVerified,
}

/// Equality adapter over a canonical wire transcript row.
///
/// `WireSessionMessage` deliberately derives no `PartialEq` (opaque
/// tool-call args ride `RawValue`), but the bridge reply chain that
/// carries history pages must be `Eq` (the comms envelope enums derive
/// it). Equality here is semantic-JSON equality of the serialized wire
/// form — exactly the fact reply comparison needs. Transparent: the wire
/// shape stays the raw row object.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct WireHistoryRow(pub super::session::WireSessionMessage);

impl PartialEq for WireHistoryRow {
    fn eq(&self, other: &Self) -> bool {
        match (
            serde_json::to_value(&self.0),
            serde_json::to_value(&other.0),
        ) {
            (Ok(a), Ok(b)) => a == b,
            // Unreachable for transcript rows (their serialization is
            // infallible); kept fail-closed rather than laundering a
            // serialize error into equality.
            _ => false,
        }
    }
}

impl Eq for WireHistoryRow {}

/// Shared transcript page body used by both the bridge
/// `MemberHistoryPage` reply and the console `mob/member_history` result —
/// same page shape for local and remote members.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WireMemberHistoryPageBody {
    pub from_index: u64,
    pub messages: Vec<WireHistoryRow>,
    /// Total transcript length — carried so offset math (e.g. fork
    /// `LastMessages`) needs no extra round-trip.
    pub message_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_index: Option<u64>,
    pub complete: bool,
}

impl WireMemberHistoryPageBody {
    /// THE page-shape projection (multi-host mobs DEC-P6E-6): the member
    /// host's `ReadMemberHistory` arm AND the controlling host's local
    /// history branch both call this, so "remote page read == local page
    /// shape" holds by construction, not by test luck.
    pub fn try_from_history_page(
        page: &meerkat_core::service::SessionHistoryPage,
    ) -> Result<Self, super::error::WireConversionError> {
        let invalid =
            |reason: String| super::error::WireConversionError::MemberHistoryPage { debug: reason };
        let message_count = u64::try_from(page.message_count).map_err(|_| {
            invalid(format!(
                "message_count {} exceeds the u64 wire domain",
                page.message_count
            ))
        })?;
        let from_index = u64::try_from(page.offset).map_err(|_| {
            invalid(format!(
                "offset {} exceeds the u64 wire domain",
                page.offset
            ))
        })?;
        let served = u64::try_from(page.messages.len()).map_err(|_| {
            invalid(format!(
                "served row count {} exceeds the u64 wire domain",
                page.messages.len()
            ))
        })?;
        let next_index = if page.has_more {
            if served == 0 {
                return Err(invalid(format!(
                    "page at offset {from_index} claims more rows but serves none"
                )));
            }
            Some(from_index.checked_add(served).ok_or_else(|| {
                invalid(format!(
                    "offset {from_index} plus served row count {served} exhausts the u64 cursor domain"
                ))
            })?)
        } else {
            None
        };
        Ok(Self {
            from_index,
            messages: page
                .messages
                .iter()
                .map(|message| {
                    WireHistoryRow(super::session::WireSessionMessage::from(message.clone()))
                })
                .collect(),
            message_count,
            next_index,
            complete: !page.has_more,
        })
    }
}

/// Request payload for `mob/member_job`: one durable job of one mob member,
/// read by member.
///
/// `member_ref` is the opaque [`WireMemberRef`] of the member (its mob and
/// its identity) and `job_id` the job's id, as a retirement names it or a
/// job read returned it. The answer is [`MobMemberJobResult`]: the job as
/// `jobs/get` answers it, and why its cancel was requested. A job is
/// answered only when the mob's own records hold its origin session as a
/// session of that member; every other case (an unknown job, a job of
/// another member or another mob, a member or a mob that does not exist, a
/// caller the mob does not let read the member's history) is answered
/// exactly as `jobs/get` answers an unknown job id.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct MobMemberJobParams {
    pub member_ref: WireMemberRef,
    pub job_id: String,
}

impl MobMemberJobParams {
    /// The request for `job_id` of the member `member_ref` names.
    pub fn new(member_ref: WireMemberRef, job_id: impl Into<String>) -> Self {
        Self {
            member_ref,
            job_id: job_id.into(),
        }
    }
}

tolerant_wire_vocabulary! {
    /// Why a job's cancel was requested, where the request named a cause.
    /// The vocabulary may grow: a reader keeps a word it does not know.
    pub enum WireJobCancelCause, schema job_cancel_cause_schema {
        /// The session the job was started from was archived.
        OriginSessionArchived => "origin_session_archived",
    }
}

/// Response payload for `mob/member_job`: the job as `jobs/get` answers it,
/// and why its cancel was requested where the request named a cause.
///
/// `cancel_cause` is absent for a job with no cancel request and for a
/// request that named no cause (a caller's own cancel, or a request recorded
/// before the cause existed); the answer is then the result of `jobs/get`,
/// member for member.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct MobMemberJobResult {
    pub job: super::jobs::JobSummary,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel_cause: Option<WireJobCancelCause>,
}

impl MobMemberJobResult {
    /// The answer for `job`, with the cause of its cancel request where one
    /// was recorded.
    pub fn new(job: super::jobs::JobSummary, cancel_cause: Option<WireJobCancelCause>) -> Self {
        Self { job, cancel_cause }
    }
}

#[cfg(test)]
mod member_job_result_tests {
    use super::super::jobs::{
        JobPhase, JobRestartClass, JobRunner, JobSummary, JobTerminalResult, JobsGetResult,
    };
    use super::{MobMemberJobResult, WireJobCancelCause};

    fn a_cancelled_job() -> JobSummary {
        JobSummary {
            job_id: "job-1".to_string(),
            runner: JobRunner {
                name: "shell".to_string(),
                version: "v1".to_string(),
            },
            phase: JobPhase::Cancelled,
            restart_class: JobRestartClass::NonResumable,
            attempt_count: 1,
            progress: None,
            cancel_requested: true,
            terminal_result: Some(JobTerminalResult::Cancelled),
            subscription_count: 0,
            delivery_backlog: 0,
        }
    }

    /// An answer with no cause is the result of `jobs/get`, member for
    /// member: a reader of that result reads it unchanged.
    #[test]
    fn an_answer_with_no_cause_is_the_result_of_jobs_get() -> Result<(), serde_json::Error> {
        let job = a_cancelled_job();
        assert_eq!(
            serde_json::to_value(MobMemberJobResult::new(job.clone(), None))?,
            serde_json::to_value(JobsGetResult { job })?,
        );
        Ok(())
    }

    /// The known cause is written as its word, and a cause this version
    /// does not know is kept as it was sent and written back the same.
    #[test]
    fn a_cause_is_written_as_its_word_and_an_unknown_one_is_kept() -> Result<(), serde_json::Error>
    {
        let known = MobMemberJobResult::new(
            a_cancelled_job(),
            Some(WireJobCancelCause::OriginSessionArchived),
        );
        let encoded = serde_json::to_value(&known)?;
        assert_eq!(encoded["cancel_cause"], "origin_session_archived");
        assert_eq!(
            serde_json::from_value::<MobMemberJobResult>(encoded)?,
            known
        );

        let mut later = serde_json::to_value(MobMemberJobResult::new(a_cancelled_job(), None))?;
        later["cancel_cause"] = serde_json::json!("a_later_cause");
        // An unknown cause is read, not refused.
        let decoded: MobMemberJobResult = serde_json::from_value(later.clone())?;
        assert_eq!(
            decoded.cancel_cause,
            Some(WireJobCancelCause::Unrecognized(
                "a_later_cause".to_string()
            ))
        );
        assert_eq!(serde_json::to_value(&decoded)?, later);
        Ok(())
    }
}

/// Request payload for `mob/member_history`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobMemberHistoryParams {
    pub mob_id: String,
    pub agent_identity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_index: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// Response payload for `mob/member_history`. Pagination facts live inside
/// `page` (one owner); this envelope adds the placement/provenance facts
/// only the controlling host knows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobMemberHistoryResult {
    pub page: WireMemberHistoryPageBody,
    pub generation: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<WireHostRef>,
    pub provenance: WireProjectionProvenance,
}

/// Request payload for `mob/bind_host`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobBindHostParams {
    pub mob_id: String,
    pub descriptor: super::supervisor_bridge::WireHostBindingDescriptor,
}

/// Response payload for `mob/bind_host`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobBindHostResult {
    pub host_id: WireHostRef,
    pub capabilities: WireHostCapabilityFlags,
    pub authority_epoch: u64,
}

/// Request payload for `mob/revoke_host`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobRevokeHostParams {
    pub mob_id: String,
    pub host_id: WireHostRef,
}

/// Response payload for `mob/revoke_host`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobRevokeHostResult {
    pub host_id: WireHostRef,
    /// Agent identities whose materializations were released by the
    /// revocation.
    pub released_members: Vec<String>,
}

/// One control-plane grant record (A9).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireGrantRecord {
    pub principal: String,
    pub scopes: Vec<WireControlScope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
}

/// Request payload for `mob/grant_scopes`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobGrantScopesParams {
    pub mob_id: String,
    pub principal: String,
    pub scopes: Vec<WireControlScope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
}

/// Response payload for `mob/grant_scopes`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobGrantScopesResult {
    pub record: WireGrantRecord,
}

/// Request payload for `mob/revoke_scopes`. `scopes: None` revokes the
/// principal's entire grant.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobRevokeScopesParams {
    pub mob_id: String,
    pub principal: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scopes: Option<Vec<WireControlScope>>,
}

/// Response payload for `mob/revoke_scopes`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobRevokeScopesResult {
    pub removed: bool,
}

/// Response payload for `mob/grants`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobGrantsResult {
    pub grants: Vec<WireGrantRecord>,
}

/// Typed `details` payload for `ErrorCode::ScopeDenied` (§17.4). Every
/// console surface serializes exactly this struct into the wire error's
/// `details` carrier; the field shape mirrors
/// `BridgeRejectionCause::ScopeDenied` so bridge and console denials speak
/// one shape. `presented` is the denied caller's own effective (post-expiry)
/// scope set — never another principal's grants.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WireScopeDeniedDetail {
    pub required: WireControlScope,
    pub presented: Vec<WireControlScope>,
}

/// Request payload for `mob/member_live_open` (§16.4). Result reuses
/// `LiveOpenResult` verbatim.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobMemberLiveOpenParams {
    pub mob_id: String,
    pub agent_identity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turning_mode: Option<super::realtime::RealtimeTurningMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<super::live::LiveOpenTransport>,
    /// Channel-scoped execution profile selection for the member's channel,
    /// as on `live/open` (for example `gpt-live-1`): the host owns the full
    /// execution identity, and the member's durable session identity does
    /// not change. Requires transport `webrtc`, negotiated
    /// [`super::live::LIVE_EXECUTION_IDENTITY_V1_CAPABILITY`] support, and a
    /// member local to the host that serves the request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_identity: Option<super::live::WireLiveExecutionIdentityOverrideV1>,
}

/// Request payload for `mob/member_live_close`. Close-what-you-name
/// (ADJ-P6B-15): `channel_id` is REQUIRED — a reconciling console can never
/// race-kill a channel a concurrent legitimate open just minted. The status
/// read has its own params type ([`MobMemberLiveStatusParams`]) because its
/// `channel_id` is optional by contract.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobMemberLiveChannelParams {
    pub mob_id: String,
    pub agent_identity: String,
    pub channel_id: String,
}

/// Request payload for `mob/member_live_status` (§16.9, ADJ-P6B-2).
/// `channel_id: None` IS the reply-loss discovery primitive — it resolves
/// "the member's active channel" on the owning host, so an orphaned open's
/// id can be discovered and closed. A dedicated type (not
/// [`MobMemberLiveChannelParams`]) so the wire cannot amputate the
/// discovery read (DEC-P7A-2).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobMemberLiveStatusParams {
    pub mob_id: String,
    pub agent_identity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<String>,
}

/// Request payload for `mob/hard_cancel_member` (DEC-P6E-8). `reason` is
/// REQUIRED: the handle verb demands one, and a handler-minted default
/// string would be handler-owned meaning (DEC-P7A-2).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobHardCancelParams {
    pub mob_id: String,
    pub agent_identity: String,
    pub reason: String,
}

/// Response payload for `mob/hard_cancel_member`. A dedicated type (not
/// [`MobForceCancelResult`] reuse) so the hard/force distinction stays
/// legible in SDK type names (DEC-P7A-2).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MobHardCancelResult {
    pub cancelled: bool,
}

/// Request payload for `mob/member_live_control`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MobMemberLiveControlParams {
    pub mob_id: String,
    pub agent_identity: String,
    pub channel_id: String,
    pub verb: super::supervisor_bridge::BridgeLiveControlVerb,
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn mob_helper_params_carry_structural_auth_binding() {
        let parsed: MobSpawnHelperParams = serde_json::from_value(serde_json::json!({
            "mob_id": "mob-1",
            "prompt": "help",
            "result_label": "helper_result",
            "max_text_bytes": 4096,
            "agent_identity": "helper",
            "auth_binding": {
                "realm": "dev",
                "binding": "default_anthropic",
                "profile": "console"
            }
        }))
        .expect("spawn helper params parse");
        let auth_binding = parsed.auth_binding.expect("auth_binding should parse");
        assert_eq!(auth_binding.realm.as_str(), "dev");
        assert_eq!(auth_binding.binding.as_str(), "default_anthropic");
        assert_eq!(
            auth_binding
                .profile
                .as_ref()
                .map(|profile| profile.as_str()),
            Some("console")
        );

        let parsed: MobForkHelperParams = serde_json::from_value(serde_json::json!({
            "mob_id": "mob-1",
            "source_member_id": "source",
            "prompt": "help",
            "result_label": "helper_result",
            "max_text_bytes": 4096,
            "agent_identity": "helper",
            "auth_binding": {
                "realm": "dev",
                "binding": "default_anthropic"
            }
        }))
        .expect("fork helper params parse");
        let auth_binding = parsed.auth_binding.expect("auth_binding should parse");
        assert_eq!(auth_binding.realm.as_str(), "dev");
        assert_eq!(auth_binding.binding.as_str(), "default_anthropic");
        assert!(auth_binding.profile.is_none());
    }

    #[test]
    fn wire_mob_profile_parses_provider_fields_fail_closed() {
        // Minimal legacy payload (no new fields) still parses.
        let legacy: WireMobProfile =
            serde_json::from_str(r#"{"model":"claude-opus-4-8"}"#).expect("legacy profile parses");
        assert_eq!(legacy.provider, None);
        assert!(legacy.resume_overrides.is_empty());

        // Typed provider + resume override vocabulary parse into closed enums.
        let full: WireMobProfile = serde_json::from_str(
            r#"{
                "model": "claude-internal-preview",
                "provider": "anthropic",
                "image_generation_provider": "gemini",
                "auto_compact_threshold": 60000,
                "resume_overrides": ["model", "provider"]
            }"#,
        )
        .expect("typed profile parses");
        assert_eq!(full.provider, Some(meerkat_core::Provider::Anthropic));
        assert_eq!(
            full.image_generation_provider,
            Some(meerkat_core::Provider::Gemini)
        );
        assert_eq!(
            full.resume_overrides,
            vec![
                WireMobResumeOverrideField::Model,
                WireMobResumeOverrideField::Provider
            ]
        );

        // Fail-closed: unknown provider names and zero thresholds reject.
        assert!(
            serde_json::from_str::<WireMobProfile>(r#"{"model":"m","provider":"not-a-provider"}"#)
                .is_err(),
            "unknown provider names must fail closed at the wire boundary"
        );
        assert!(
            serde_json::from_str::<WireMobProfile>(r#"{"model":"m","auto_compact_threshold":0}"#)
                .is_err(),
            "zero auto_compact_threshold must fail closed at the wire boundary"
        );
        assert!(
            serde_json::from_str::<WireMobProfile>(
                r#"{"model":"m","resume_overrides":["everything"]}"#
            )
            .is_err(),
            "resume_overrides vocabulary is closed"
        );
    }

    #[test]
    fn mob_definition_input_parses_custom_models() {
        let input: MobDefinitionInput = serde_json::from_str(
            r#"{
                "id": "m",
                "profiles": {"worker": {"model": "claude-internal-preview"}},
                "models": {
                    "claude-internal-preview": {
                        "provider": "anthropic",
                        "context_window": 500000,
                        "vision": true
                    }
                },
                "image_generation_provider": "openai"
            }"#,
        )
        .expect("definition with custom models parses");
        let model = input
            .models
            .get("claude-internal-preview")
            .expect("custom model present");
        assert_eq!(model.provider, meerkat_core::Provider::Anthropic);
        assert_eq!(model.context_window, Some(500_000));
        assert_eq!(model.vision, Some(true));
        assert_eq!(
            input.image_generation_provider,
            Some(meerkat_core::Provider::OpenAI)
        );
    }

    #[test]
    fn wire_member_ref_round_trips_through_encode_decode() {
        let token = WireMemberRef::encode("mob-42", "worker-1");
        let (mob_id, agent_identity) = token.decode().expect("decode round-trips");
        assert_eq!(mob_id, "mob-42");
        assert_eq!(agent_identity, "worker-1");
    }

    #[test]
    fn wire_member_ref_rejects_malformed_token() {
        let err = WireMemberRef::from_token("not-a-token-payload")
            .decode()
            .expect_err("malformed tokens must fail to decode");
        assert!(matches!(err, WireMemberRefError::Malformed));
    }

    #[test]
    fn mob_spawn_many_spec_placement_is_optional_and_round_trips() {
        let placed: MobSpawnSpecParams = serde_json::from_value(serde_json::json!({
            "profile": "worker",
            "agent_identity": "w1",
            "placement": "host-b-peer"
        }))
        .expect("placed spawn-many spec parses");
        assert_eq!(
            placed.placement.as_ref().map(|host| host.0.as_str()),
            Some("host-b-peer")
        );
        assert_eq!(
            serde_json::to_value(&placed).expect("placed spawn-many spec serializes")["placement"],
            "host-b-peer"
        );

        let local: MobSpawnSpecParams = serde_json::from_value(serde_json::json!({
            "profile": "worker",
            "agent_identity": "w2"
        }))
        .expect("local spawn-many spec parses");
        assert!(local.placement.is_none());
        assert!(
            serde_json::to_value(&local)
                .expect("local spawn-many spec serializes")
                .get("placement")
                .is_none(),
            "absent placement must remain omitted for source and wire compatibility"
        );
    }

    #[test]
    fn mob_member_spec_placement_is_optional_and_round_trips() {
        let placed: MobMemberSpecWire = serde_json::from_value(serde_json::json!({
            "profile": "worker",
            "agent_identity": "w1",
            "placement": "host-b-peer"
        }))
        .expect("placed declarative member spec parses");
        assert_eq!(
            placed.placement.as_ref().map(|host| host.0.as_str()),
            Some("host-b-peer")
        );

        let local: MobMemberSpecWire = serde_json::from_value(serde_json::json!({
            "profile": "worker",
            "agent_identity": "w2"
        }))
        .expect("local declarative member spec parses");
        assert!(local.placement.is_none());
    }

    #[test]
    fn mob_member_spec_exposes_shared_surface_metadata() {
        let spec = MobMemberSpecWire {
            profile: "worker".into(),
            agent_identity: "w1".into(),
            initial_message: None,
            runtime_mode: None,
            backend: None,
            placement: None,
            binding: None,
            context: Some(serde_json::json!({"client_ref": "member-card"})),
            labels: Some(BTreeMap::from([("client.member_id".into(), "w1".into())])),
            additional_instructions: None,
            auto_wire_parent: None,
        };

        let metadata = spec.surface_metadata();
        assert_eq!(
            metadata.labels.get("client.member_id").map(String::as_str),
            Some("w1")
        );
        assert_eq!(
            metadata.app_context,
            Some(serde_json::json!({"client_ref": "member-card"}))
        );
    }

    #[test]
    fn mob_member_spec_surface_metadata_rejects_reserved_keys() {
        let spec = MobMemberSpecWire {
            profile: "worker".into(),
            agent_identity: "w1".into(),
            initial_message: None,
            runtime_mode: None,
            backend: None,
            placement: None,
            binding: None,
            context: None,
            labels: Some(BTreeMap::from([("mob_id".into(), "spoof".into())])),
            additional_instructions: None,
            auto_wire_parent: None,
        };

        assert!(spec.validate_public_surface_metadata().is_err());
    }

    #[test]
    fn mob_reconcile_failure_stage_is_typed_wire_enum() {
        let failure = MobReconcileFailureWire {
            agent_identity: "worker-1".into(),
            stage: WireMobReconcileStage::Spawn,
            error: WireMobError {
                code: MobSpawnManyFailureCause::ProfileNotFound,
                message: "spawn failed".into(),
            },
        };

        let json = serde_json::to_value(&failure).expect("serialize failure");
        assert_eq!(json["stage"], "spawn");
        assert_eq!(json["error"]["code"], "profile_not_found");
        assert_eq!(json["error"]["message"], "spawn failed");

        let round_trip: MobReconcileFailureWire =
            serde_json::from_value(json).expect("deserialize failure");
        assert_eq!(round_trip.stage, WireMobReconcileStage::Spawn);
        assert_eq!(
            round_trip.error.code,
            MobSpawnManyFailureCause::ProfileNotFound
        );

        let err = serde_json::from_value::<MobReconcileFailureWire>(serde_json::json!({
            "agent_identity": "worker-1",
            "stage": "restart",
            "error": { "code": "profile_not_found", "message": "bad stage" }
        }))
        .expect_err("unknown reconcile stage must be rejected");
        assert!(err.to_string().contains("unknown variant"));
    }

    #[test]
    fn mob_lifecycle_params_reject_unknown_action_string() {
        let err = serde_json::from_value::<MobLifecycleParams>(serde_json::json!({
            "mob_id": "mob-1",
            "action": "explode"
        }))
        .expect_err("unknown lifecycle actions must fail at the typed wire boundary");

        assert!(
            err.to_string().contains("unknown variant"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn mob_lifecycle_result_round_trips_typed_action() {
        let result = MobLifecycleResult {
            mob_id: "mob-1".into(),
            action: WireMobLifecycleAction::Complete,
            ok: true,
            destroy_report: None,
            stop_report: None,
        };

        let json = serde_json::to_value(&result).expect("serialize lifecycle result");
        assert_eq!(json["action"], "complete");

        let round_trip: MobLifecycleResult =
            serde_json::from_value(json).expect("deserialize lifecycle result");
        assert_eq!(round_trip.action, WireMobLifecycleAction::Complete);
    }

    #[test]
    fn mob_wire_members_batch_contract_is_local_edge_native() {
        let params: MobWireMembersBatchParams = serde_json::from_value(serde_json::json!({
            "mob_id": "mob-1",
            "edges": [
                { "a": "lead", "b": "worker-b" },
                { "a": "worker-a", "b": "lead" }
            ]
        }))
        .expect("batch wire params deserialize");

        assert_eq!(params.mob_id, "mob-1");
        assert_eq!(params.edges.len(), 2);
        assert_eq!(params.edges[0].a, "lead");
        assert_eq!(params.edges[0].b, "worker-b");

        let result = MobWireMembersBatchResult {
            requested: 2,
            wired: vec![MobWireMembersBatchEdge {
                a: "lead".into(),
                b: "worker-a".into(),
            }],
            already_wired: vec![MobWireMembersBatchEdge {
                a: "lead".into(),
                b: "worker-b".into(),
            }],
        };
        let json = serde_json::to_value(&result).expect("serialize batch wire result");
        assert_eq!(json["requested"], 2);
        assert_eq!(json["wired"][0]["a"], "lead");
        assert_eq!(json["already_wired"][0]["b"], "worker-b");

        let err = serde_json::from_value::<MobWireMembersBatchParams>(serde_json::json!({
            "mob_id": "mob-1",
            "edges": [{ "member": "lead", "peer": "worker-a" }]
        }))
        .expect_err("mixed local/external mob/wire shape must not deserialize");
        let message = err.to_string();
        assert!(
            message.contains("unknown field `member`") || message.contains("missing field `a`"),
            "unexpected error: {message}"
        );
    }

    #[test]
    fn mob_spawn_many_result_entry_uses_typed_status_result_envelope() {
        let member_ref = WireMemberRef::encode("mob-1", "worker-1");
        let entry = MobSpawnManyResultEntry::spawned("worker-1", member_ref.clone());

        let json = serde_json::to_value(&entry).expect("serialize typed spawn_many row");
        assert_eq!(json["status"], "spawned");
        assert_eq!(json["result"]["agent_identity"], "worker-1");
        assert_eq!(json["result"]["member_ref"], member_ref.as_str());
        assert!(json.get("ok").is_none());
        assert!(json.get("error").is_none());

        let round_trip: MobSpawnManyResultEntry =
            serde_json::from_value(json).expect("deserialize typed spawn_many row");
        assert_eq!(round_trip, entry);

        let failed = MobSpawnManyResultEntry::failed(
            MobSpawnManyFailureCause::ProfileNotFound,
            "profile missing",
        );
        let json = serde_json::to_value(&failed).expect("serialize typed failed spawn_many row");
        assert_eq!(json["status"], "failed");
        assert_eq!(json["result"]["cause"], "profile_not_found");
        assert_eq!(json["result"]["message"], "profile missing");
        assert!(json["result"].get("structured_data").is_none());
        assert!(json.get("ok").is_none());
        assert!(json.get("error").is_none());

        let round_trip: MobSpawnManyResultEntry =
            serde_json::from_value(json).expect("deserialize typed failed spawn_many row");
        assert_eq!(round_trip, failed);

        let failed_with_data = MobSpawnManyResultEntry::failed_with_structured_data(
            MobSpawnManyFailureCause::SessionError,
            "provider authentication failed",
            Some(serde_json::json!({
                "cause": "provider_auth",
                "kind": "interactive_login_required",
                "provider": "openai"
            })),
        );
        let json = serde_json::to_value(&failed_with_data).expect("serialize failed row with data");
        assert_eq!(json["result"]["structured_data"]["cause"], "provider_auth");
        let round_trip: MobSpawnManyResultEntry =
            serde_json::from_value(json).expect("deserialize failed row with data");
        assert_eq!(round_trip, failed_with_data);

        let legacy_without_data = serde_json::json!({
            "status": "failed",
            "result": {
                "cause": "profile_not_found",
                "message": "profile missing"
            }
        });
        let decoded: MobSpawnManyResultEntry =
            serde_json::from_value(legacy_without_data).expect("read pre-data failed row");
        assert_eq!(decoded, failed);
    }

    #[test]
    fn mob_spawn_many_failure_preserves_profile_code_and_remediation() {
        let data = serde_json::json!({
            "profile": "browser", "capability": "schedule",
            "clearing_action": "use_schedule_runtime"
        });
        let row = MobSpawnManyResultEntry::failed_with_error_details(
            MobSpawnManyFailureCause::SessionError,
            "scheduling is unavailable",
            Some(crate::ErrorCode::CapabilityUnavailable),
            Some(data.clone()),
        );
        let value = serde_json::to_value(&row).expect("encode capability refusal");
        assert_eq!(value["result"]["code"], "CAPABILITY_UNAVAILABLE");
        assert_eq!(value["result"]["structured_data"], data);
        assert_eq!(
            serde_json::from_value::<MobSpawnManyResultEntry>(value)
                .expect("canonical spawn refusal must round-trip"),
            row
        );
    }

    #[test]
    fn mob_spawn_many_result_entry_rejects_legacy_or_malformed_envelopes() {
        let legacy = serde_json::json!({
            "ok": true,
            "agent_identity": "worker-1",
            "member_ref": WireMemberRef::encode("mob-1", "worker-1"),
        });
        let err = serde_json::from_value::<MobSpawnManyResultEntry>(legacy)
            .expect_err("legacy ok carrier must not deserialize");
        assert!(
            err.to_string().contains("missing field `status`")
                || err.to_string().contains("unknown field"),
            "unexpected error: {err}"
        );

        let missing_result = serde_json::json!({
            "status": "spawned"
        });
        let err = serde_json::from_value::<MobSpawnManyResultEntry>(missing_result)
            .expect_err("missing typed result must fail closed");
        assert!(
            err.to_string().contains("missing field `result`"),
            "unexpected error: {err}"
        );

        let unknown_status = serde_json::json!({
            "status": "ok",
            "result": {
                "agent_identity": "worker-1",
                "member_ref": WireMemberRef::encode("mob-1", "worker-1"),
            }
        });
        let err = serde_json::from_value::<MobSpawnManyResultEntry>(unknown_status)
            .expect_err("unknown typed status must fail closed");
        assert!(
            err.to_string().contains("unknown variant"),
            "unexpected error: {err}"
        );

        let mismatched = serde_json::json!({
            "status": "spawned",
            "result": {
                "cause": "profile_not_found",
                "message": "profile missing"
            }
        });
        let err = serde_json::from_value::<MobSpawnManyResultEntry>(mismatched)
            .expect_err("status/result mismatch must fail closed");
        assert!(
            err.to_string()
                .contains("status spawned requires spawned result"),
            "unexpected error: {err}"
        );

        let message_only_failure = serde_json::json!({
            "status": "failed",
            "result": {
                "message": "profile missing"
            }
        });
        let err = serde_json::from_value::<MobSpawnManyResultEntry>(message_only_failure)
            .expect_err("string-only failure result must fail closed");
        assert!(
            err.to_string().contains("data did not match any variant")
                || err.to_string().contains("missing field `cause`"),
            "unexpected error: {err}"
        );

        let unknown_failure_cause = serde_json::json!({
            "status": "failed",
            "result": {
                "cause": "future_failure",
                "message": "future failure"
            }
        });
        let err = serde_json::from_value::<MobSpawnManyResultEntry>(unknown_failure_cause)
            .expect_err("unknown failure cause must fail closed");
        assert!(
            err.to_string().contains("data did not match any variant")
                || err.to_string().contains("unknown variant"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn mob_wire_params_reject_legacy_local_target_shape() {
        let err = serde_json::from_value::<MobWireParams>(serde_json::json!({
            "mob_id": "mob-1",
            "local": "member-a",
            "target": { "local": "member-b" }
        }))
        .expect_err("legacy local/target shape must be rejected");

        let msg = err.to_string();
        assert!(
            msg.contains("unknown field `local`") || msg.contains("missing field `member`"),
            "unexpected error: {msg}"
        );
    }

    #[test]
    fn mob_wire_params_accept_canonical_external_peer_identity() {
        let params = serde_json::from_value::<MobWireParams>(serde_json::json!({
            "mob_id": "mob-1",
            "member": "member-a",
            "peer": {
                "external": {
                    "name": "external-worker",
                    "address": "inproc://external-worker",
                    "identity": {
                        "kind": "ed25519_public_key",
                        "public_key": "ed25519:BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc="
                    }
                }
            }
        }))
        .expect("canonical external peer identity should deserialize");

        let MobPeerTarget::External(spec) = params.peer else {
            panic!("expected external peer target");
        };
        assert_eq!(spec.name, "external-worker");
    }

    #[test]
    fn mob_wire_params_reject_raw_external_peer_id_shape() {
        let err = serde_json::from_value::<MobWireParams>(serde_json::json!({
            "mob_id": "mob-1",
            "member": "member-a",
            "peer": {
                "external": {
                    "name": "external-worker",
                    "peer_id": meerkat_core::comms::PeerId::from_ed25519_pubkey(&[7u8; 32]).to_string(),
                    "address": "inproc://external-worker",
                    "pubkey": vec![7u8; 32]
                }
            }
        }))
        .expect_err("raw peer_id/pubkey external peer shape must be rejected");

        let msg = err.to_string();
        assert!(
            msg.contains("peer_id") || msg.contains("identity"),
            "unexpected error: {msg}"
        );
    }

    #[test]
    fn mob_wire_params_reject_missing_external_peer_pubkey_material() {
        let err = serde_json::from_value::<MobWireParams>(serde_json::json!({
            "mob_id": "mob-1",
            "member": "member-a",
            "peer": {
                "external": {
                    "name": "external-worker",
                    "address": "inproc://external-worker",
                    "identity": {
                        "kind": "ed25519_public_key"
                    }
                }
            }
        }))
        .expect_err("missing external peer pubkey material must fail closed");

        let msg = err.to_string();
        assert!(
            msg.contains("public_key") || msg.contains("identity"),
            "unexpected error: {msg}"
        );
    }

    #[test]
    fn runtime_binding_accepts_canonical_external_peer_identity() {
        let binding = serde_json::from_value::<WireRuntimeBinding>(serde_json::json!({
            "kind": "external",
            "address": "inproc://external-worker",
            "identity": {
                "kind": "ed25519_public_key",
                "public_key": "ed25519:BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc="
            }
        }))
        .expect("canonical external runtime binding identity should deserialize");

        let WireRuntimeBinding::External {
            identity, address, ..
        } = binding
        else {
            panic!("expected external runtime binding");
        };
        assert_eq!(address, "inproc://external-worker");
        assert_eq!(
            identity.resolve().expect("identity resolves").pubkey,
            [7u8; 32]
        );
    }

    #[test]
    fn runtime_binding_rejects_raw_external_peer_id_shape() {
        let err = serde_json::from_value::<WireRuntimeBinding>(serde_json::json!({
            "kind": "external",
            "peer_id": meerkat_core::comms::PeerId::from_ed25519_pubkey(&[7u8; 32]).to_string(),
            "address": "inproc://external-worker",
            "pubkey": vec![7u8; 32]
        }))
        .expect_err("raw peer_id/pubkey external runtime binding shape must be rejected");

        let msg = err.to_string();
        assert!(
            msg.contains("peer_id") || msg.contains("identity"),
            "unexpected error: {msg}"
        );
    }

    #[test]
    fn runtime_binding_rejects_missing_external_peer_pubkey_material() {
        let err = serde_json::from_value::<WireRuntimeBinding>(serde_json::json!({
            "kind": "external",
            "address": "inproc://external-worker",
            "identity": {
                "kind": "ed25519_public_key"
            }
        }))
        .expect_err("missing external runtime binding pubkey material must fail closed");

        let msg = err.to_string();
        assert!(
            msg.contains("public_key") || msg.contains("identity"),
            "unexpected error: {msg}"
        );
    }

    #[test]
    fn mob_turn_start_params_capture_turn_override_fields() {
        let params = serde_json::from_value::<MobTurnStartParams>(serde_json::json!({
            "mob_id": "mob-1",
            "agent_identity": "worker",
            "prompt": "continue",
            "output_schema": { "type": "object" },
            "structured_output_retries": 2
        }))
        .expect("turn_start should accept explicit turn override fields");

        assert_eq!(params.mob_id, "mob-1");
        assert_eq!(params.agent_identity, "worker");
        assert_eq!(params.prompt, WireContentInput::Text("continue".into()));
        assert_eq!(
            params.output_schema,
            Some(serde_json::json!({ "type": "object" }))
        );
        assert_eq!(params.structured_output_retries, Some(2));

        let err = serde_json::from_value::<MobTurnStartParams>(serde_json::json!({
            "mob_id": "mob-1",
            "agent_identity": "worker",
            "prompt": "continue",
            "unknown_override": true
        }))
        .expect_err("turn_start must reject unknown override fields");
        assert!(
            err.to_string().contains("unknown field"),
            "unexpected error: {err}"
        );
    }

    /// `mob/turn_start` takes the provider-neutral `reasoning_effort`
    /// tri-state exactly as `turn/start` does.
    #[test]
    fn mob_turn_start_params_read_the_reasoning_effort_tri_state() {
        let parse = |reasoning_effort: serde_json::Value| {
            serde_json::from_value::<MobTurnStartParams>(serde_json::json!({
                "mob_id": "mob-1",
                "agent_identity": "worker",
                "prompt": "continue",
                "reasoning_effort": reasoning_effort,
            }))
        };
        for (value, written) in [
            (
                serde_json::json!("low"),
                serde_json::json!({"action": "set", "value": "low"}),
            ),
            (
                serde_json::json!({"action": "clear"}),
                serde_json::json!({"action": "clear"}),
            ),
        ] {
            let params = parse(value.clone())
                .unwrap_or_else(|error| panic!("turn_start reads {value}: {error}"));
            assert_eq!(
                serde_json::to_value(&params).expect("serialize")["reasoning_effort"],
                written,
                "{value}"
            );
        }
        let absent = serde_json::from_value::<MobTurnStartParams>(serde_json::json!({
            "mob_id": "mob-1",
            "agent_identity": "worker",
            "prompt": "continue",
        }))
        .expect("turn_start without a level");
        assert!(
            serde_json::to_value(&absent)
                .expect("serialize")
                .get("reasoning_effort")
                .is_none()
        );
        let error = parse(serde_json::json!("x_high"))
            .expect_err("`x_high` is not a level")
            .to_string();
        assert!(error.contains("`xhigh`"), "{error}");
    }

    /// A wire profile's `resume_overrides` can claim the reasoning effort
    /// level; the vocabulary stays closed.
    #[test]
    fn mob_resume_override_fields_include_the_reasoning_effort_level() {
        let fields: Vec<WireMobResumeOverrideField> = serde_json::from_value(serde_json::json!([
            "model",
            "provider",
            "provider_params",
            "reasoning_effort"
        ]))
        .expect("the four resume override fields");
        assert_eq!(
            fields,
            vec![
                WireMobResumeOverrideField::Model,
                WireMobResumeOverrideField::Provider,
                WireMobResumeOverrideField::ProviderParams,
                WireMobResumeOverrideField::ReasoningEffort,
            ]
        );
        assert_eq!(
            serde_json::to_value(WireMobResumeOverrideField::ReasoningEffort)
                .expect("serialize the field"),
            serde_json::json!("reasoning_effort")
        );
        serde_json::from_value::<WireMobResumeOverrideField>(serde_json::json!("everything"))
            .expect_err("the vocabulary is closed");
    }

    #[test]
    fn mob_create_params_reject_reserved_runtime_lifecycle_fields() {
        let err = serde_json::from_value::<MobCreateParams>(serde_json::json!({
            "definition": {
                "id": "mob-1",
                "owner_runtime_binding": "runtime:worker:0",
                "profiles": {
                    "worker": { "model": "claude-sonnet-4-6" }
                }
            }
        }))
        .expect_err("reserved runtime lifecycle fields must be rejected");

        assert!(
            err.to_string()
                .contains("unknown field `owner_runtime_binding`"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn mob_create_params_reject_reserved_runtime_bridge_owner_field() {
        let err = serde_json::from_value::<MobCreateParams>(serde_json::json!({
            "definition": {
                "id": "mob-1",
                "owner_transport_binding": "transport:worker:0",
                "profiles": {
                    "worker": { "model": "claude-sonnet-4-6" }
                }
            }
        }))
        .expect_err("reserved runtime bridge owner field must be rejected");

        assert!(
            err.to_string()
                .contains("unknown field `owner_transport_binding`"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn mob_create_params_reject_internal_profile_tool_bundles() {
        let err = serde_json::from_value::<MobCreateParams>(serde_json::json!({
            "definition": {
                "id": "mob-1",
                "profiles": {
                    "worker": {
                        "model": "claude-sonnet-4-6",
                        "tools": {
                            "rust_bundles": ["internal-only"]
                        }
                    }
                }
            }
        }))
        .expect_err("internal rust tool bundles must be rejected");

        // With untagged MobProfileBindingInput, the error message is about
        // no variant matching rather than the specific unknown field.
        assert!(
            err.to_string().contains("did not match any variant")
                || err.to_string().contains("unknown field `rust_bundles`"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn mob_create_params_accept_typed_nested_flow_definition() {
        let params = serde_json::from_value::<MobCreateParams>(serde_json::json!({
            "definition": {
                "id": "mob-1",
                "profiles": {
                    "worker": { "model": "claude-sonnet-4-6" }
                },
                "flows": {
                    "review": {
                        "description": "review flow",
                        "steps": {
                            "draft": {
                                "role": "worker",
                                "message": "draft it"
                            }
                        }
                    }
                }
            }
        }))
        .expect("typed nested flow definition should parse");

        assert_eq!(
            params.definition.flows["review"].steps["draft"].role,
            "worker"
        );
    }

    /// DEC-1 absence pin: `budget_split_policy` was deleted (functionally
    /// unconsumed; accepted-then-discarded budget instructions are a
    /// fail-quiet containment lie). A payload still carrying it FAILS
    /// decode — replaces the old parity fixtures.
    #[test]
    fn mob_spawn_params_reject_deleted_budget_split_policy() {
        let err = serde_json::from_value::<MobSpawnParams>(serde_json::json!({
            "mob_id": "mob-1",
            "profile": "worker",
            "agent_identity": "worker-1",
            "budget_split_policy": { "type": "equal" }
        }))
        .expect_err("deleted budget_split_policy must fail closed at the wire boundary");
        assert!(
            err.to_string()
                .contains("unknown field `budget_split_policy`"),
            "unexpected error: {err}"
        );
    }

    /// ADJ-7 pin: `placement` is an optional comms `PeerId` string; absent
    /// stays `None` (byte-compat with pre-placement payloads) and `None`
    /// never serializes.
    #[test]
    fn mob_spawn_params_placement_round_trips_and_defaults_absent() {
        let params = serde_json::from_value::<MobSpawnParams>(serde_json::json!({
            "mob_id": "mob-1",
            "profile": "worker",
            "agent_identity": "worker-1"
        }))
        .expect("placement-less params must decode");
        assert_eq!(params.placement, None);
        let encoded = serde_json::to_value(&params).expect("serialize params");
        assert!(
            encoded.get("placement").is_none(),
            "absent placement must not serialize: {encoded}"
        );

        let params = serde_json::from_value::<MobSpawnParams>(serde_json::json!({
            "mob_id": "mob-1",
            "profile": "worker",
            "agent_identity": "worker-1",
            "placement": "host-peer-b"
        }))
        .expect("placed params must decode");
        assert_eq!(params.placement.as_deref(), Some("host-peer-b"));
        let encoded = serde_json::to_value(&params).expect("serialize params");
        assert_eq!(encoded["placement"], serde_json::json!("host-peer-b"));
    }

    fn minimal_member_status() -> MobMemberStatusResult {
        MobMemberStatusResult {
            status: WireMobMemberStatus::Active,
            member_ref: WireMemberRef::encode("mob-1", "worker-1"),
            output_preview: None,
            error: None,
            tokens_used: 0,
            is_final: false,
            current_session_id: None,
            peer_connectivity: None,
            kickoff: None,
            external_member: None,
            resolved_capabilities: None,
            progress: None,
            activity: None,
            detached_jobs: None,
            placement: None,
            control_reachability: None,
            comms_reachability: None,
            last_seen_ms: None,
            freshness_reason: None,
            lifecycle_capabilities: None,
            non_portable_disabled: None,
            preview_unavailable: None,
            registration_refusal: None,
            custody_deferred: None,
        }
    }

    /// Byte-compat with released SDKs: every multi-host field skips when
    /// `None`, and a pre-field JSON payload still decodes.
    #[test]
    fn member_status_multi_host_fields_skip_when_absent_and_decode_legacy() {
        let value = serde_json::to_value(minimal_member_status()).expect("serialize member status");
        for absent in [
            "placement",
            "control_reachability",
            "comms_reachability",
            "last_seen_ms",
            "freshness_reason",
            "lifecycle_capabilities",
            "non_portable_disabled",
            "preview_unavailable",
            "registration_refusal",
            "custody_deferred",
        ] {
            assert!(
                value.get(absent).is_none(),
                "absent {absent} must be omitted from the wire form: {value}"
            );
        }

        // Pre-multi-host payload (as a released SDK would emit) decodes.
        let legacy = serde_json::json!({
            "status": "active",
            "member_ref": WireMemberRef::encode("mob-1", "worker-1"),
            "tokens_used": 3,
            "is_final": false,
        });
        let decoded: MobMemberStatusResult =
            serde_json::from_value(legacy).expect("legacy member status decodes");
        assert!(decoded.placement.is_none());
        assert!(decoded.lifecycle_capabilities.is_none());
        assert!(decoded.preview_unavailable.is_none());
        assert!(decoded.custody_deferred.is_none());
    }

    /// A `mob/list` with no quarantined mob keeps its earlier shape (no
    /// `quarantined` key), and an answer without the key decodes as none.
    #[test]
    fn mob_list_without_quarantined_mobs_keeps_its_shape() {
        let listed = MobListResult {
            mobs: Vec::new(),
            quarantined: Vec::new(),
        };
        let value = serde_json::to_value(&listed).expect("serialize mob list");
        assert_eq!(value, serde_json::json!({ "mobs": [] }));
        let decoded: MobListResult =
            serde_json::from_value(serde_json::json!({ "mobs": [] })).expect("decode mob list");
        assert!(decoded.quarantined.is_empty());
    }

    /// A quarantined row carries its class as a snake_case token, whether a
    /// later attempt may restore it, the attempts so far and the refusal a
    /// lookup answers; it round-trips.
    #[test]
    fn a_quarantined_mob_row_round_trips() {
        for (class, wire, retryable) in [
            (
                WireMobQuarantineClass::StoreUnavailable,
                "store_unavailable",
                true,
            ),
            (
                WireMobQuarantineClass::StoreUnreadable,
                "store_unreadable",
                false,
            ),
            (
                WireMobQuarantineClass::ResumeRefused,
                "resume_refused",
                false,
            ),
        ] {
            let row = WireQuarantinedMob {
                mob_id: "broken".to_string(),
                class: class.clone(),
                retryable,
                retrying: false,
                attempts: 2,
                message: "mob 'broken' is quarantined".to_string(),
                code: Some(crate::ErrorCode::SessionRuntimeUnavailable),
                structured_data: Some(serde_json::json!({ "kind": "mob_quarantined" })),
            };
            let listed = MobListResult {
                mobs: Vec::new(),
                quarantined: vec![row.clone()],
            };
            let value = serde_json::to_value(&listed).expect("serialize mob list");
            assert_eq!(value["quarantined"][0]["class"], wire);
            assert_eq!(value["quarantined"][0]["retryable"], retryable);
            assert_eq!(value["quarantined"][0]["attempts"], 2);
            let decoded: MobListResult =
                serde_json::from_value(value).expect("the quarantined row decodes");
            assert_eq!(decoded.quarantined, vec![row]);
        }
    }

    /// The quarantine class vocabulary may grow: a class this version does
    /// not know decodes as unknown with the value as sent, and is written
    /// back unchanged. A value that is not a string still fails.
    #[test]
    fn a_quarantine_class_this_version_does_not_know_reads_as_unknown() {
        let decoded: WireMobQuarantineClass =
            serde_json::from_value(serde_json::json!("store_migrating")).expect("decode");
        assert_eq!(
            decoded,
            WireMobQuarantineClass::Unknown("store_migrating".to_string())
        );
        assert_eq!(
            serde_json::to_value(&decoded).expect("serialize"),
            serde_json::json!("store_migrating")
        );
        assert!(serde_json::from_value::<WireMobQuarantineClass>(serde_json::json!(7)).is_err());
    }

    /// A restore retry answers the mob and how the re-attempt ended, as a
    /// snake_case token.
    #[test]
    fn a_restore_retry_result_round_trips() {
        for (outcome, wire) in [
            (WireMobRestoreRetryOutcome::Restored, "restored"),
            (WireMobRestoreRetryOutcome::Held, "held"),
            (WireMobRestoreRetryOutcome::Settled, "settled"),
            (
                WireMobRestoreRetryOutcome::NotQuarantined,
                "not_quarantined",
            ),
        ] {
            let result = MobRestoreRetryResult {
                mob_id: "broken".to_string(),
                outcome,
            };
            let value = serde_json::to_value(&result).expect("serialize retry result");
            assert_eq!(
                value,
                serde_json::json!({ "mob_id": "broken", "outcome": wire })
            );
            let decoded: MobRestoreRetryResult =
                serde_json::from_value(value).expect("decode retry result");
            assert_eq!(decoded, result);
        }
    }

    /// Each word this version knows of the three `mob/standing` vocabularies
    /// is the one `as_str` gives, decodes to its variant and is written back
    /// the same. Exactly one word says idle.
    #[test]
    fn each_known_mob_standing_word_round_trips_and_one_says_idle() {
        let standings = [
            (WireMobStanding::Busy, "busy"),
            (WireMobStanding::Idle, "idle"),
            (WireMobStanding::Finished, "finished"),
            (WireMobStanding::Closed, "closed"),
            (WireMobStanding::Stopped, "stopped"),
            (WireMobStanding::Unknown, "unknown"),
            (WireMobStanding::Unloading, "unloading"),
            (WireMobStanding::Held, "held"),
            (WireMobStanding::Quarantined, "quarantined"),
            (WireMobStanding::Dormant, "dormant"),
            (WireMobStanding::Loading, "loading"),
            (WireMobStanding::Changed, "changed"),
            (WireMobStanding::SetIncomplete, "set_incomplete"),
            (WireMobStanding::Absent, "absent"),
        ];
        assert_eq!(
            standings
                .iter()
                .filter(|(_, wire)| wire.contains("idle"))
                .count(),
            1,
            "one word of the vocabulary says idle"
        );
        for (standing, wire) in standings {
            assert_eq!(standing.as_str(), wire);
            let value = serde_json::to_value(&standing).expect("serialize standing");
            assert_eq!(value, serde_json::json!(wire));
            let decoded: WireMobStanding = serde_json::from_value(value).expect("decode standing");
            assert_eq!(decoded, standing);
        }

        for (reason, wire) in [
            (WireMobStandingReason::Completed, "completed"),
            (WireMobStandingReason::Destroyed, "destroyed"),
            (WireMobStandingReason::IdleClose, "idle_close"),
            (
                WireMobStandingReason::LastOwnerReleased,
                "last_owner_released",
            ),
            (WireMobStandingReason::StandDown, "stand_down"),
            (WireMobStandingReason::Shutdown, "shutdown"),
            (
                WireMobStandingReason::DurabilityFailStop,
                "durability_fail_stop",
            ),
            (WireMobStandingReason::ActorLost, "actor_lost"),
            (WireMobStandingReason::DispatchFailed, "dispatch_failed"),
        ] {
            assert_eq!(reason.as_str(), wire);
            let value = serde_json::to_value(&reason).expect("serialize reason");
            assert_eq!(value, serde_json::json!(wire));
            let decoded: WireMobStandingReason =
                serde_json::from_value(value).expect("decode reason");
            assert_eq!(decoded, reason);
        }

        for (cause, wire) in [
            (WireMobUnknownCause::NoRuntimeAdapter, "no_runtime_adapter"),
            (WireMobUnknownCause::MembersPlaced, "members_placed"),
            (
                WireMobUnknownCause::SessionsNotReadable,
                "sessions_not_readable",
            ),
            (
                WireMobUnknownCause::MemberInboxUnread,
                "member_inbox_unread",
            ),
            (
                WireMobUnknownCause::PeerDeliveryUnconfirmed,
                "peer_delivery_unconfirmed",
            ),
            (WireMobUnknownCause::Unstable, "unstable"),
            (
                WireMobUnknownCause::MemberWorkUnvalidated,
                "member_work_unvalidated",
            ),
            (WireMobUnknownCause::DetachedWorkLost, "detached_work_lost"),
            (
                WireMobUnknownCause::AbortedTaskLeftWork,
                "aborted_task_left_work",
            ),
            (
                WireMobUnknownCause::SessionExitUnread,
                "session_exit_unread",
            ),
            (
                WireMobUnknownCause::LiveChannelUnread,
                "live_channel_unread",
            ),
            (
                WireMobUnknownCause::RemoteTurnIntentsUnread,
                "remote_turn_intents_unread",
            ),
            (
                WireMobUnknownCause::PreviousAttachmentCleanup,
                "previous_attachment_cleanup",
            ),
            (
                WireMobUnknownCause::InputsOwedToNoRegistration,
                "inputs_owed_to_no_registration",
            ),
            (WireMobUnknownCause::ScanNotRun, "scan_not_run"),
            (
                WireMobUnknownCause::OwnedMobMembersUnread,
                "owned_mob_members_unread",
            ),
            (
                WireMobUnknownCause::MemberOperationMissing,
                "member_operation_missing",
            ),
            (
                WireMobUnknownCause::ObservationTimedOut,
                "observation_timed_out",
            ),
            (WireMobUnknownCause::ObservationFailed, "observation_failed"),
            (
                WireMobUnknownCause::MembersNotVisible,
                "members_not_visible",
            ),
        ] {
            assert_eq!(cause.as_str(), wire);
            let value = serde_json::to_value(&cause).expect("serialize cause");
            assert_eq!(value, serde_json::json!(wire));
            let decoded: WireMobUnknownCause = serde_json::from_value(value).expect("decode cause");
            assert_eq!(decoded, cause);
        }
    }

    /// The three vocabularies may grow. A word a later server sends is kept
    /// as it was sent, in its own variant, and written back the same; the
    /// answer that carries it still decodes. Only a value that is not a
    /// string is refused.
    #[test]
    fn a_mob_standing_word_this_version_does_not_know_is_kept_as_sent() {
        let standing: WireMobStanding =
            serde_json::from_value(serde_json::json!("a_later_word")).expect("decode standing");
        assert_eq!(
            standing,
            WireMobStanding::Unrecognized("a_later_word".to_string())
        );
        assert_eq!(standing.as_str(), "a_later_word");
        assert_eq!(
            serde_json::to_value(&standing).expect("serialize standing"),
            serde_json::json!("a_later_word")
        );

        let reason: WireMobStandingReason =
            serde_json::from_value(serde_json::json!("a_later_reason")).expect("decode reason");
        assert_eq!(
            reason,
            WireMobStandingReason::Unrecognized("a_later_reason".to_string())
        );
        assert_eq!(
            serde_json::to_value(&reason).expect("serialize reason"),
            serde_json::json!("a_later_reason")
        );

        let cause: WireMobUnknownCause =
            serde_json::from_value(serde_json::json!("a_later_cause")).expect("decode cause");
        assert_eq!(
            cause,
            WireMobUnknownCause::Unrecognized("a_later_cause".to_string())
        );
        assert_eq!(
            serde_json::to_value(&cause).expect("serialize cause"),
            serde_json::json!("a_later_cause")
        );

        // The whole answer of a later server decodes and is written back.
        let later = serde_json::json!({
            "mob_id": "quiet",
            "standing": "a_later_word",
            "reason": "a_later_reason",
            "causes": ["members_placed", "a_later_cause"],
        });
        let decoded: MobStandingResult =
            serde_json::from_value(later.clone()).expect("decode a later server's answer");
        assert_eq!(
            decoded.causes,
            vec![
                WireMobUnknownCause::MembersPlaced,
                WireMobUnknownCause::Unrecognized("a_later_cause".to_string()),
            ]
        );
        assert_eq!(
            serde_json::to_value(&decoded).expect("serialize the answer"),
            later
        );

        assert!(serde_json::from_value::<WireMobStanding>(serde_json::json!(7)).is_err());
        assert!(serde_json::from_value::<WireMobStandingReason>(serde_json::json!(null)).is_err());
        assert!(serde_json::from_value::<WireMobUnknownCause>(serde_json::json!(["x"])).is_err());
    }

    /// The schema of each vocabulary is open: it lists exactly the words
    /// `as_str` gives for the variants this version knows, in their order,
    /// and then accepts any other string, so a reader generated from it
    /// keeps a word it does not know. Only these three: the quarantine
    /// class, a released vocabulary, keeps the closed list it was released
    /// with.
    #[cfg(feature = "schema")]
    #[test]
    fn the_mob_standing_schemas_list_the_known_words() {
        fn consts(schema: &schemars::Schema) -> Vec<String> {
            let value = serde_json::to_value(schema).expect("schema value");
            assert!(
                value.get("oneOf").is_none(),
                "an open vocabulary is not a oneOf of its known words: {value}"
            );
            let alternatives = value["anyOf"]
                .as_array()
                .expect("an anyOf of the known words and any other string");
            let (open, known) = alternatives
                .split_last()
                .expect("at least the plain string alternative");
            assert_eq!(open["type"], "string", "{open}");
            assert!(
                open.get("const").is_none() && open.get("enum").is_none(),
                "the last alternative is any string: {open}"
            );
            known
                .iter()
                .map(|word| {
                    assert_eq!(word["type"], "string", "{word}");
                    word["const"]
                        .as_str()
                        .expect("each known word is a const")
                        .to_string()
                })
                .collect()
        }
        assert_eq!(
            consts(&schemars::schema_for!(WireMobStanding)),
            [
                "busy",
                "idle",
                "finished",
                "closed",
                "stopped",
                "unknown",
                "unloading",
                "held",
                "quarantined",
                "dormant",
                "loading",
                "changed",
                "set_incomplete",
                "absent",
            ]
        );
        assert_eq!(
            consts(&schemars::schema_for!(WireMobStandingReason)),
            [
                "completed",
                "destroyed",
                "idle_close",
                "last_owner_released",
                "stand_down",
                "shutdown",
                "durability_fail_stop",
                "actor_lost",
                "dispatch_failed",
            ]
        );
        assert_eq!(
            consts(&schemars::schema_for!(WireMobUnknownCause)),
            [
                "no_runtime_adapter",
                "members_placed",
                "sessions_not_readable",
                "member_inbox_unread",
                "peer_delivery_unconfirmed",
                "unstable",
                "member_work_unvalidated",
                "detached_work_lost",
                "aborted_task_left_work",
                "session_exit_unread",
                "live_channel_unread",
                "remote_turn_intents_unread",
                "previous_attachment_cleanup",
                "inputs_owed_to_no_registration",
                "scan_not_run",
                "owned_mob_members_unread",
                "member_operation_missing",
                "observation_timed_out",
                "observation_failed",
                "members_not_visible",
            ]
        );

        // A guard of this change's scope: the released vocabulary beside
        // them keeps its closed list here. A change that opens it moves this
        // line with it.
        let released = serde_json::to_value(schemars::schema_for!(WireMobQuarantineClass))
            .expect("schema value");
        assert!(released.get("anyOf").is_none(), "{released}");
        let classes = released["oneOf"]
            .as_array()
            .expect("a oneOf of the known classes");
        assert_eq!(classes.len(), 3, "{released}");
        assert!(
            classes.iter().all(|class| class["const"].is_string()),
            "{released}"
        );
    }

    /// A `mob/standing` answer carries the reason only for a finished or
    /// closed mob, the causes only for an unknown one, and the counts only
    /// for a served one; a mob that is not served answers its word alone.
    #[test]
    fn a_mob_standing_result_leaves_out_what_does_not_apply() {
        let counts = WireMobStandingCounts {
            roster_transitions: 0,
            runs: 0,
            parked_admission: 0,
            foreground_owners: 0,
        };
        let unknown = MobStandingResult {
            mob_id: "quiet".to_string(),
            standing: WireMobStanding::Unknown,
            reason: None,
            causes: vec![
                WireMobUnknownCause::MembersPlaced,
                WireMobUnknownCause::MemberWorkUnvalidated,
            ],
            counts: Some(counts),
            composed: None,
        };
        let value = serde_json::to_value(&unknown).expect("serialize unknown standing");
        assert_eq!(
            value,
            serde_json::json!({
                "mob_id": "quiet",
                "standing": "unknown",
                "causes": ["members_placed", "member_work_unvalidated"],
                "counts": {
                    "roster_transitions": 0,
                    "runs": 0,
                    "parked_admission": 0,
                    "foreground_owners": 0,
                },
            })
        );
        let decoded: MobStandingResult =
            serde_json::from_value(value).expect("decode unknown standing");
        assert_eq!(decoded, unknown);

        let finished = MobStandingResult {
            mob_id: "done".to_string(),
            standing: WireMobStanding::Finished,
            reason: Some(WireMobStandingReason::Completed),
            causes: Vec::new(),
            counts: Some(counts),
            composed: None,
        };
        let value = serde_json::to_value(&finished).expect("serialize finished standing");
        assert_eq!(value["reason"], serde_json::json!("completed"));
        assert!(value.get("causes").is_none());

        let dormant = MobStandingResult {
            mob_id: "asleep".to_string(),
            standing: WireMobStanding::Dormant,
            reason: None,
            causes: Vec::new(),
            counts: None,
            composed: None,
        };
        let value = serde_json::to_value(&dormant).expect("serialize dormant standing");
        assert_eq!(
            value,
            serde_json::json!({ "mob_id": "asleep", "standing": "dormant" })
        );
        let decoded: MobStandingResult =
            serde_json::from_value(value).expect("decode dormant standing");
        assert_eq!(decoded, dormant);
    }

    /// A standing the host composed carries its mark, with the mob's own
    /// answer in it; an answer that is the mob's own carries none, and its
    /// bytes are what they were before the mark existed.
    #[test]
    fn a_composed_mob_standing_carries_its_mark_with_the_mobs_own_answer() {
        let counts = WireMobStandingCounts {
            roster_transitions: 0,
            runs: 0,
            parked_admission: 0,
            foreground_owners: 0,
        };
        let composed = MobStandingResult {
            mob_id: "planner".to_string(),
            standing: WireMobStanding::Idle,
            reason: None,
            causes: Vec::new(),
            counts: Some(counts),
            composed: Some(WireMobStandingComposed {
                own_standing: WireMobStanding::Unknown,
                own_causes: vec![WireMobUnknownCause::OwnedMobMembersUnread],
            }),
        };
        let value = serde_json::to_value(&composed).expect("serialize a composed standing");
        assert_eq!(
            value,
            serde_json::json!({
                "mob_id": "planner",
                "standing": "idle",
                "counts": {
                    "roster_transitions": 0,
                    "runs": 0,
                    "parked_admission": 0,
                    "foreground_owners": 0,
                },
                "composed": {
                    "own_standing": "unknown",
                    "own_causes": ["owned_mob_members_unread"],
                },
            })
        );
        let decoded: MobStandingResult =
            serde_json::from_value(value).expect("decode a composed standing");
        assert_eq!(decoded, composed);

        // The mob's own answer: no mark, in either direction.
        let own = MobStandingResult {
            composed: None,
            ..composed
        };
        let value = serde_json::to_value(&own).expect("serialize the mob's own standing");
        assert!(value.get("composed").is_none(), "{value}");
        let decoded: MobStandingResult =
            serde_json::from_value(value).expect("decode the mob's own standing");
        assert_eq!(decoded.composed, None);
    }

    /// The mark is optional on the wire: a reader built before it existed
    /// (the answer's four members and nothing else) reads a composed answer,
    /// and this version reads an answer that was written without it.
    #[test]
    fn a_reader_that_does_not_know_the_mark_still_reads_a_composed_standing() {
        /// `MobStandingResult` as it was before the mark.
        #[derive(Debug, Deserialize, PartialEq, Eq)]
        struct BeforeTheMark {
            mob_id: String,
            standing: WireMobStanding,
            #[serde(default)]
            reason: Option<WireMobStandingReason>,
            #[serde(default)]
            causes: Vec<WireMobUnknownCause>,
            #[serde(default)]
            counts: Option<WireMobStandingCounts>,
        }
        let composed = serde_json::json!({
            "mob_id": "planner",
            "standing": "busy",
            "counts": {
                "roster_transitions": 0,
                "runs": 0,
                "parked_admission": 0,
                "foreground_owners": 0,
            },
            "composed": {
                "own_standing": "unknown",
                "own_causes": ["owned_mob_members_unread"],
            },
        });
        let older: BeforeTheMark =
            serde_json::from_value(composed.clone()).expect("an older reader decodes the answer");
        assert_eq!(older.mob_id, "planner");
        assert_eq!(older.standing, WireMobStanding::Busy);
        assert_eq!(older.reason, None);
        assert!(older.causes.is_empty());
        assert!(older.counts.is_some());

        // An answer of a host that wrote no mark.
        let mut unmarked = composed;
        unmarked
            .as_object_mut()
            .expect("an object")
            .remove("composed");
        let decoded: MobStandingResult =
            serde_json::from_value(unmarked).expect("decode an answer without the mark");
        assert_eq!(decoded.composed, None);
        assert_eq!(decoded.standing, WireMobStanding::Busy);
    }

    /// The mark does not weaken the rule of the vocabularies: a standing
    /// word this version does not know stays that word beside a mark, and
    /// the words inside the mark are kept as sent too. Nothing reads either
    /// as idle.
    #[test]
    fn a_word_this_version_does_not_know_is_kept_beside_and_inside_the_mark() {
        let later = serde_json::json!({
            "mob_id": "planner",
            "standing": "a_later_word",
            "composed": {
                "own_standing": "a_later_own_word",
                "own_causes": ["a_later_cause"],
                "a_later_member": true,
            },
        });
        let decoded: MobStandingResult =
            serde_json::from_value(later).expect("decode a later answer");
        assert_eq!(
            decoded.standing,
            WireMobStanding::Unrecognized("a_later_word".to_string())
        );
        assert_ne!(decoded.standing, WireMobStanding::Idle);
        let mark = decoded.composed.expect("the mark is kept");
        assert_eq!(
            mark.own_standing,
            WireMobStanding::Unrecognized("a_later_own_word".to_string())
        );
        assert_eq!(
            mark.own_causes,
            [WireMobUnknownCause::Unrecognized(
                "a_later_cause".to_string()
            )]
        );
    }

    /// The schema of the answer lists the mark as an optional member.
    #[cfg(feature = "schema")]
    #[test]
    fn the_mob_standing_schema_lists_the_mark_as_optional() {
        let schema =
            serde_json::to_value(schemars::schema_for!(MobStandingResult)).expect("schema value");
        assert!(
            schema["properties"].get("composed").is_some(),
            "the answer's schema names the mark: {schema}"
        );
        let required: Vec<&str> = schema["required"]
            .as_array()
            .expect("the required members")
            .iter()
            .filter_map(serde_json::Value::as_str)
            .collect();
        assert_eq!(required, ["mob_id", "standing"], "{schema}");
        let mark = serde_json::to_value(schemars::schema_for!(WireMobStandingComposed))
            .expect("schema value");
        let required: Vec<&str> = mark["required"]
            .as_array()
            .expect("the required members of the mark")
            .iter()
            .filter_map(serde_json::Value::as_str)
            .collect();
        assert_eq!(required, ["own_standing"], "{mark}");
    }

    /// A deferred custody restore is a closed snake_case object at the top
    /// level of the status result: the restore and the cause its last
    /// attempt met.
    #[test]
    fn member_status_custody_deferred_round_trips() {
        for (restore, restore_wire) in [
            (WireMemberCustodyRestore::StartupBinding, "startup_binding"),
            (
                WireMemberCustodyRestore::CleanupDelivery,
                "cleanup_delivery",
            ),
        ] {
            for (cause, cause_wire) in [
                (
                    WireMemberCustodyDeferralCause::ServedElsewhere,
                    "served_elsewhere",
                ),
                (
                    WireMemberCustodyDeferralCause::HostingUnavailable,
                    "hosting_unavailable",
                ),
                (
                    WireMemberCustodyDeferralCause::DurableTailUnprovable,
                    "durable_tail_unprovable",
                ),
                (
                    WireMemberCustodyDeferralCause::StoreUnavailable,
                    "store_unavailable",
                ),
                (
                    WireMemberCustodyDeferralCause::StoreUnreadable,
                    "store_unreadable",
                ),
            ] {
                let deferral = WireMemberCustodyDeferral {
                    restore: restore.clone(),
                    cause,
                };
                let mut status = minimal_member_status();
                status.custody_deferred = Some(deferral.clone());
                let value = serde_json::to_value(&status).expect("serialize member status");
                assert_eq!(
                    value["custody_deferred"],
                    serde_json::json!({ "restore": restore_wire, "cause": cause_wire })
                );
                let decoded: MobMemberStatusResult =
                    serde_json::from_value(value).expect("the deferral decodes");
                assert_eq!(decoded.custody_deferred, Some(deferral));
            }
        }
    }

    /// The advisory custody vocabularies may grow: a restore or a cause this
    /// version does not know decodes as unknown with the value as sent, and
    /// is written back unchanged. A value that is not a string still fails.
    #[test]
    fn member_status_custody_deferred_reads_an_unknown_value_as_unknown() {
        let mut status = serde_json::to_value(minimal_member_status()).expect("serialize");
        status["custody_deferred"] =
            serde_json::json!({ "restore": "warm_handoff", "cause": "quota_paused" });
        let decoded: MobMemberStatusResult =
            serde_json::from_value(status.clone()).expect("unknown values decode");
        assert_eq!(
            decoded.custody_deferred,
            Some(WireMemberCustodyDeferral {
                restore: WireMemberCustodyRestore::Unknown("warm_handoff".to_string()),
                cause: WireMemberCustodyDeferralCause::Unknown("quota_paused".to_string()),
            })
        );
        assert_eq!(
            serde_json::to_value(&decoded).expect("serialize again")["custody_deferred"],
            status["custody_deferred"],
            "an unknown value is written back as it was read"
        );

        status["custody_deferred"] =
            serde_json::json!({ "restore": 7, "cause": "served_elsewhere" });
        assert!(
            serde_json::from_value::<MobMemberStatusResult>(status).is_err(),
            "a restore that is not a string is malformed"
        );
    }

    /// The preview-unavailable marker is a closed snake_case vocabulary at
    /// the top level of the status result, next to the fields it qualifies.
    #[test]
    fn member_status_preview_unavailable_round_trips() {
        let mut status = minimal_member_status();
        status.preview_unavailable = Some(WireMemberPreviewUnavailable::ObservationDeadline);
        let value = serde_json::to_value(&status).expect("serialize member status");
        assert_eq!(
            value["preview_unavailable"],
            serde_json::json!("observation_deadline")
        );
        let decoded: MobMemberStatusResult = serde_json::from_value(value).expect("marker decodes");
        assert_eq!(
            decoded.preview_unavailable,
            Some(WireMemberPreviewUnavailable::ObservationDeadline)
        );
        for (marker, wire) in [
            (WireMemberPreviewUnavailable::ReadFailed, "read_failed"),
            (
                WireMemberPreviewUnavailable::SessionAbsent,
                "session_absent",
            ),
            (
                WireMemberPreviewUnavailable::NotObservedWhileRetiring,
                "not_observed_while_retiring",
            ),
            (WireMemberPreviewUnavailable::StoreRefused, "store_refused"),
        ] {
            assert_eq!(
                serde_json::to_value(marker).expect("serialize marker"),
                serde_json::json!(wire)
            );
            assert_eq!(
                serde_json::from_value::<WireMemberPreviewUnavailable>(serde_json::json!(wire))
                    .expect("deserialize marker"),
                marker
            );
        }
    }

    /// SD-5 pin: placement facts live ONLY at the typed keys — never
    /// inside the opaque `external_member` value.
    #[test]
    fn member_status_carries_placement_only_at_typed_keys() {
        let mut status = minimal_member_status();
        status.placement = Some(WireHostRef("host-b-peer".to_string()));
        status.control_reachability = Some(WireReachability::Stale);
        status.comms_reachability = Some(WireReachability::Reachable);
        status.last_seen_ms = Some(1_234);
        status.freshness_reason = Some("pump idle".to_string());
        status.lifecycle_capabilities = Some(WireMemberLifecycleCapabilities {
            transcript_edits: false,
            revisions: false,
            resume_after_restart: true,
        });
        status.non_portable_disabled = Some(vec![
            super::super::portable_spec::WireNonPortableResourceKind::WorkgraphTools,
        ]);
        status.external_member = Some(serde_json::json!({"endpoint": "tcp://10.0.0.2:7101"}));

        let value = serde_json::to_value(&status).expect("serialize member status");
        assert_eq!(value["placement"], serde_json::json!("host-b-peer"));
        assert_eq!(value["control_reachability"], serde_json::json!("stale"));
        assert_eq!(
            value["non_portable_disabled"],
            serde_json::json!(["workgraph_tools"])
        );
        assert!(
            value["external_member"].get("placement").is_none(),
            "placement must not ride the opaque external_member value (SD-5)"
        );

        let decoded: MobMemberStatusResult =
            serde_json::from_value(value).expect("decode member status");
        assert_eq!(decoded.placement, status.placement);
        assert_eq!(decoded.control_reachability, status.control_reachability);
    }

    #[test]
    fn control_scope_and_reachability_round_trip_snake_case() {
        let scopes: &[(WireControlScope, &str)] = &[
            (WireControlScope::List, "list"),
            (WireControlScope::ReadHistory, "read_history"),
            (WireControlScope::SubscribeEvents, "subscribe_events"),
            (WireControlScope::SendCommand, "send_command"),
            (WireControlScope::Cancel, "cancel"),
            (WireControlScope::Retire, "retire"),
            (WireControlScope::WireTopology, "wire_topology"),
            (WireControlScope::Live, "live"),
            (WireControlScope::AdminHost, "admin_host"),
            (WireControlScope::AdminGrants, "admin_grants"),
        ];
        for (scope, expected) in scopes {
            let value = serde_json::to_value(scope).expect("serialize scope");
            assert_eq!(value, serde_json::json!(expected));
            let decoded: WireControlScope = serde_json::from_value(value).expect("decode scope");
            assert_eq!(decoded, *scope);
        }
        assert!(
            serde_json::from_value::<WireControlScope>(serde_json::json!("admin")).is_err(),
            "unknown scopes must fail decode (closed vocabulary)"
        );

        let classes: &[(WireReachability, &str)] = &[
            (WireReachability::Reachable, "reachable"),
            (WireReachability::Stale, "stale"),
            (WireReachability::Unreachable, "unreachable"),
            (WireReachability::Unknown, "unknown"),
        ];
        for (class, expected) in classes {
            let value = serde_json::to_value(class).expect("serialize reachability");
            assert_eq!(value, serde_json::json!(expected));
            let decoded: WireReachability =
                serde_json::from_value(value).expect("decode reachability");
            assert_eq!(decoded, *class);
        }
    }

    #[test]
    fn scope_denied_detail_round_trips_snake_case_and_denies_unknown_fields() {
        let detail = WireScopeDeniedDetail {
            required: WireControlScope::AdminGrants,
            presented: vec![WireControlScope::List, WireControlScope::SendCommand],
        };
        let value = serde_json::to_value(&detail).expect("serialize detail");
        assert_eq!(
            value,
            serde_json::json!({
                "required": "admin_grants",
                "presented": ["list", "send_command"],
            })
        );
        let decoded: WireScopeDeniedDetail = serde_json::from_value(value).expect("decode detail");
        assert_eq!(decoded, detail);

        assert!(
            serde_json::from_value::<WireScopeDeniedDetail>(serde_json::json!({
                "required": "admin_grants",
                "presented": [],
                "reason": "extra",
            }))
            .is_err(),
            "unknown fields must be rejected (deny_unknown_fields)"
        );
    }

    /// A bound host's declared member work orders is one of its capability
    /// flags; a host that declared nothing answers the flags it always did.
    #[test]
    fn host_capability_flags_carry_a_declared_member_work_orders_and_omit_an_undeclared_one() {
        let undeclared = serde_json::json!({
            "protocol_min": 4,
            "protocol_max": 4,
            "engine_version": "engine-test",
            "durable_sessions": true,
            "autonomous_members": true,
            "hard_cancel_member": true,
            "tracked_input_cancel": true,
            "memory_store": false,
            "mcp": true,
            "approval_forwarding": false
        });
        let flags: WireHostCapabilityFlags = serde_json::from_value(undeclared.clone())
            .expect("flags without the member must decode");
        assert_eq!(
            serde_json::to_value(&flags).expect("serialize flags"),
            undeclared,
            "a host that declared nothing answers the flags it always did"
        );

        let mut declared = undeclared;
        declared["member_work_orders"] = serde_json::json!(true);
        let flags: WireHostCapabilityFlags = serde_json::from_value(declared.clone())
            .expect("flags that carry a declared member_work_orders must decode");
        assert_eq!(
            serde_json::to_value(&flags).expect("serialize flags"),
            declared
        );
    }

    #[test]
    fn host_status_and_grants_round_trip() {
        let host = MobHostStatus {
            host_id: WireHostRef("host-b-peer".to_string()),
            endpoint: Some("tcp://10.0.0.2:7100".to_string()),
            bind_phase: WireHostBindPhase::Bound,
            authority_epoch: Some(4),
            capabilities: Some(WireHostCapabilityFlags {
                protocol_min: 2,
                protocol_max: 4,
                engine_version: "0.7.22".to_string(),
                durable_sessions: true,
                autonomous_members: true,
                hard_cancel_member: false,
                tracked_input_cancel: false,
                memory_store: false,
                mcp: true,
                resolvable_providers: std::collections::BTreeSet::from(["anthropic".to_string()]),
                approval_forwarding: false,
                live_endpoint: None,
                member_work_orders: false,
            }),
            control_reachability: Some(WireReachability::Reachable),
            last_seen_ms: Some(250),
            freshness_reason: None,
            materialized_member_count: 2,
        };
        let result = MobHostsResult { hosts: vec![host] };
        let value = serde_json::to_value(&result).expect("serialize hosts");
        assert_eq!(value["hosts"][0]["bind_phase"], serde_json::json!("bound"));
        let decoded: MobHostsResult = serde_json::from_value(value).expect("decode hosts");
        assert_eq!(decoded, result);

        // A Requested-phase host commits nothing: the ceremony facts are
        // typed-absent, never fabricated empties.
        let requested = MobHostStatus {
            host_id: WireHostRef("host-c-peer".to_string()),
            endpoint: None,
            bind_phase: WireHostBindPhase::Requested,
            authority_epoch: None,
            capabilities: None,
            control_reachability: None,
            last_seen_ms: None,
            freshness_reason: None,
            materialized_member_count: 0,
        };
        let value = serde_json::to_value(&requested).expect("serialize requested host");
        assert_eq!(value["bind_phase"], serde_json::json!("requested"));
        assert!(value.get("endpoint").is_none());
        assert!(value.get("authority_epoch").is_none());
        assert!(value.get("capabilities").is_none());
        let decoded: MobHostStatus = serde_json::from_value(value).expect("decode requested host");
        assert_eq!(decoded, requested);

        let record = WireGrantRecord {
            principal: "console:luka".to_string(),
            scopes: vec![WireControlScope::List, WireControlScope::Live],
            expires_at_ms: None,
        };
        let value = serde_json::to_value(&record).expect("serialize grant");
        assert!(
            value.get("expires_at_ms").is_none(),
            "absent expiry must be omitted"
        );
        let decoded: WireGrantRecord = serde_json::from_value(value).expect("decode grant");
        assert_eq!(decoded, record);
    }

    #[test]
    fn member_history_result_round_trips_with_provenance() {
        let result = MobMemberHistoryResult {
            page: WireMemberHistoryPageBody {
                from_index: 5,
                messages: Vec::new(),
                message_count: 12,
                next_index: Some(10),
                complete: false,
            },
            generation: 2,
            placement: Some(WireHostRef("host-b-peer".to_string())),
            provenance: WireProjectionProvenance::HostClaimed,
        };
        let value = serde_json::to_value(&result).expect("serialize history result");
        assert_eq!(value["provenance"], serde_json::json!("host_claimed"));
        assert_eq!(value["page"]["message_count"], serde_json::json!(12));
        let decoded: MobMemberHistoryResult =
            serde_json::from_value(value.clone()).expect("decode history result");
        let reencoded = serde_json::to_value(&decoded).expect("reserialize history result");
        assert_eq!(value, reencoded);
    }

    #[test]
    fn member_history_projection_rejects_non_advancing_page() {
        let page = meerkat_core::service::SessionHistoryPage {
            session_id: meerkat_core::SessionId::new(),
            message_count: 1,
            offset: 0,
            limit: Some(1),
            has_more: true,
            messages: Vec::new(),
        };
        let error = WireMemberHistoryPageBody::try_from_history_page(&page)
            .expect_err("a page that claims more rows must advance its cursor");
        assert!(matches!(
            error,
            crate::wire::error::WireConversionError::MemberHistoryPage { debug }
                if debug.contains("serves none")
        ));
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn member_history_projection_rejects_exhausted_cursor() {
        let page = meerkat_core::service::SessionHistoryPage {
            session_id: meerkat_core::SessionId::new(),
            message_count: usize::MAX,
            offset: usize::MAX,
            limit: Some(2),
            has_more: true,
            messages: vec![
                meerkat_core::types::Message::User(meerkat_core::types::UserMessage::text("first")),
                meerkat_core::types::Message::User(meerkat_core::types::UserMessage::text(
                    "second",
                )),
            ],
        };
        let error = WireMemberHistoryPageBody::try_from_history_page(&page)
            .expect_err("MAX has no representable member-history successor");
        assert!(matches!(
            error,
            crate::wire::error::WireConversionError::MemberHistoryPage { debug }
                if debug.contains("exhausts the u64 cursor domain")
        ));
    }

    /// T-A1 (DEC-P7A-2): the two phase-7 params additions round-trip, fail
    /// closed on unknown fields, and the live-status discovery read stays
    /// expressible (`channel_id` absent ⇒ `None`) while close keeps its
    /// required id.
    #[test]
    fn hard_cancel_params_round_trip_and_reject_unknown_fields() {
        let params = MobHardCancelParams {
            mob_id: "mob-1".to_string(),
            agent_identity: "worker".to_string(),
            reason: "operator interrupt".to_string(),
        };
        let value = serde_json::to_value(&params).expect("serialize hard-cancel params");
        let decoded: MobHardCancelParams =
            serde_json::from_value(value).expect("decode hard-cancel params");
        assert_eq!(decoded, params);

        serde_json::from_value::<MobHardCancelParams>(serde_json::json!({
            "mob_id": "mob-1",
            "agent_identity": "worker",
            "reason": "x",
            "force": true,
        }))
        .expect_err("unknown field must be rejected");

        // `reason` is required — the handle verb demands one, and a
        // handler-minted default would be handler-owned meaning.
        serde_json::from_value::<MobHardCancelParams>(serde_json::json!({
            "mob_id": "mob-1",
            "agent_identity": "worker",
        }))
        .expect_err("missing reason must be rejected");

        let result = MobHardCancelResult { cancelled: true };
        let value = serde_json::to_value(&result).expect("serialize hard-cancel result");
        assert_eq!(value, serde_json::json!({ "cancelled": true }));
    }

    #[test]
    fn member_live_status_params_keep_the_discovery_read() {
        // Absent channel_id parses to None — the ADJ-P6B-2 reply-loss
        // discovery primitive stays expressible on the wire.
        let discovery: MobMemberLiveStatusParams = serde_json::from_value(serde_json::json!({
            "mob_id": "mob-1",
            "agent_identity": "worker",
        }))
        .expect("discovery status params parse");
        assert_eq!(discovery.channel_id, None);
        let value = serde_json::to_value(&discovery).expect("serialize discovery params");
        assert!(
            value.get("channel_id").is_none(),
            "absent channel_id must be omitted"
        );

        let named: MobMemberLiveStatusParams = serde_json::from_value(serde_json::json!({
            "mob_id": "mob-1",
            "agent_identity": "worker",
            "channel_id": "chan-7",
        }))
        .expect("named status params parse");
        assert_eq!(named.channel_id.as_deref(), Some("chan-7"));

        serde_json::from_value::<MobMemberLiveStatusParams>(serde_json::json!({
            "mob_id": "mob-1",
            "agent_identity": "worker",
            "chan": "chan-7",
        }))
        .expect_err("unknown field must be rejected");

        // Close-what-you-name (ADJ-P6B-15): close still REQUIRES the id.
        serde_json::from_value::<MobMemberLiveChannelParams>(serde_json::json!({
            "mob_id": "mob-1",
            "agent_identity": "worker",
        }))
        .expect_err("close without channel_id must be rejected");
    }
}

#[cfg(test)]
mod destroy_report_tests {
    use super::{
        MobKeepNotRecorded, MobKeepNotRecordedReason, MobReleaseMemberParams,
        MobReleaseMemberResult, MobReleaseOutcome, MobReportingMember, MobRetireMemberResult,
        MobRetireResult, WireMemberReloadRefusal, WireMobDestroyIncompleteData,
        WireMobDestroyReport,
    };
    use serde::Deserialize;

    #[test]
    fn an_unknown_member_reload_refusal_kind_parses_as_unknown() -> Result<(), serde_json::Error> {
        let report: WireMobDestroyReport = serde_json::from_value(serde_json::json!({
            "member_reload_refusals": [
                {"member": "m", "refusal": {"kind": "a_later_kind", "detail": 1}}
            ]
        }))?;
        assert_eq!(
            report
                .member_reload_refusals
                .iter()
                .map(|refused| &refused.refusal)
                .collect::<Vec<_>>(),
            [&WireMemberReloadRefusal::Unknown]
        );
        Ok(())
    }

    /// The release answer against readers of other ages. A reader built
    /// before the new members reads every answer and never reads a keep
    /// that was not recorded as kept. This reader reads an absent keep
    /// member as none and a present one typed, and refuses a reason or a
    /// word outside the closed sets: an unknown word is never read as
    /// released or as kept.
    #[test]
    fn release_answer_reads_across_reader_ages() -> Result<(), serde_json::Error> {
        /// What a reader built before `release`, `session_id` and
        /// `keep_not_recorded` existed knows of the answer.
        #[derive(Debug, Deserialize)]
        struct EarlierReader {
            mob_id: String,
            #[serde(default)]
            mob_kept: bool,
        }
        let answer = |extra: serde_json::Value| {
            let mut answer = serde_json::json!({
                "mob_id": "mob-1",
                "agent_identity": "worker-1",
                "release": "released",
                "reporting_members": [],
                "mob_kept": false,
            });
            if let (Some(answer), Some(extra)) = (answer.as_object_mut(), extra.as_object()) {
                answer.extend(extra.clone());
            }
            answer
        };
        let absent = answer(serde_json::json!({ "session_id": "session-1", "mob_kept": true }));
        let present = answer(serde_json::json!({
            "keep_not_recorded": { "reason": "record_failed" }
        }));
        let unknown_reason = answer(serde_json::json!({
            "keep_not_recorded": { "reason": "a_reason_from_a_later_host" }
        }));
        let unknown_word = answer(serde_json::json!({ "release": "a_word_from_a_later_host" }));

        for (case, wire, kept) in [
            ("absent member", &absent, true),
            ("present member", &present, false),
            ("unknown reason", &unknown_reason, false),
            ("unknown word", &unknown_word, false),
        ] {
            let earlier: EarlierReader = serde_json::from_value(wire.clone())?;
            let current = serde_json::from_value::<MobReleaseMemberResult>(wire.clone());
            let current_shown = match &current {
                Ok(read) => format!(
                    "release={} mob_kept={} keep_not_recorded={:?}",
                    read.release.as_str(),
                    read.mob_kept,
                    read.keep_not_recorded
                        .map(|not_recorded| not_recorded.reason.as_str())
                ),
                Err(error) => format!("refused ({error})"),
            };
            println!(
                "RELEASE ANSWER, {case} | earlier reader: mob {} mob_kept={} | this reader: \
                 {current_shown}",
                earlier.mob_id, earlier.mob_kept
            );
            assert_eq!(earlier.mob_kept, kept, "{case}: the earlier reader");
            match (case, current) {
                ("absent member", Ok(read)) => {
                    assert_eq!(read.keep_not_recorded, None);
                    assert!(read.mob_kept);
                }
                ("present member", Ok(read)) => {
                    assert_eq!(
                        read.keep_not_recorded,
                        Some(MobKeepNotRecorded {
                            reason: MobKeepNotRecordedReason::RecordFailed
                        })
                    );
                    assert!(!read.mob_kept);
                }
                ("unknown reason" | "unknown word", Err(_)) => {}
                (case, other) => {
                    return Err(<serde_json::Error as serde::de::Error>::custom(format!(
                        "{case}: unexpected read {other:?}"
                    )));
                }
            }
        }

        // An absent member is not written, and the words are the wire words.
        let written = serde_json::to_value(MobReleaseMemberResult {
            mob_id: "mob-1".to_string(),
            agent_identity: "worker-1".to_string(),
            release: MobReleaseOutcome::Stale,
            session_id: None,
            reporting_members: Vec::new(),
            mob_kept: false,
            keep_not_recorded: None,
        })?;
        assert_eq!(
            written,
            serde_json::json!({
                "mob_id": "mob-1",
                "agent_identity": "worker-1",
                "release": "stale",
                "reporting_members": [],
                "mob_kept": false,
            })
        );
        for word in [
            MobReleaseOutcome::Released,
            MobReleaseOutcome::NothingToRelease,
            MobReleaseOutcome::Stale,
        ] {
            assert_eq!(serde_json::to_value(word)?, word.as_str());
        }
        for reason in [
            MobKeepNotRecordedReason::RecordFailed,
            MobKeepNotRecordedReason::RecordOutcomeUnknown,
            MobKeepNotRecordedReason::LifecycleQuiesceOpen,
            MobKeepNotRecordedReason::MobNotRunning,
        ] {
            assert_eq!(serde_json::to_value(reason)?, reason.as_str());
        }
        // The request's expectation is optional, and unknown members are
        // refused as on its neighbours.
        let plain: MobReleaseMemberParams = serde_json::from_value(serde_json::json!({
            "mob_id": "mob-1", "agent_identity": "worker-1"
        }))?;
        assert_eq!(plain.expected_session_id, None);
        assert_eq!(
            serde_json::to_value(&plain)?,
            serde_json::json!({ "mob_id": "mob-1", "agent_identity": "worker-1" })
        );
        assert!(
            serde_json::from_value::<MobReleaseMemberParams>(serde_json::json!({
                "mob_id": "mob-1", "agent_identity": "worker-1", "expected_session": "s"
            }))
            .is_err()
        );
        Ok(())
    }

    /// The answer of a member retire is what the released `MobRetireResult`
    /// carried plus the list of reporting members, in that order and with
    /// nothing else. The released struct keeps its released shape: it is
    /// built and taken apart here as code written against the last release
    /// does it, and it reads the answer.
    #[test]
    fn retire_answer_is_the_released_result_plus_the_reporting_members()
    -> Result<(), serde_json::Error> {
        // A struct literal and a pattern without `..`: both compile only
        // while `retired` is the struct's one member.
        let released = MobRetireResult { retired: true };
        let MobRetireResult { retired } = &released;
        assert!(*retired);
        let released_text = serde_json::to_string(&released)?;
        assert_eq!(released_text, r#"{"retired":true}"#);

        let answer = MobRetireMemberResult::new(
            true,
            vec![MobReportingMember {
                mob_id: "mob-1".to_string(),
                agent_identity: "worker-2".to_string(),
            }],
        );
        let answer_text = serde_json::to_string(&answer)?;
        println!(
            "RETIRE ANSWER | released struct: {released_text} | the call answers: {answer_text}"
        );
        assert_eq!(
            answer_text,
            r#"{"retired":true,"reporting_members":[{"mob_id":"mob-1","agent_identity":"worker-2"}]}"#
        );
        let mut released_plus_list = serde_json::to_value(&released)?;
        if let Some(members) = released_plus_list.as_object_mut() {
            members.insert(
                "reporting_members".to_string(),
                serde_json::json!([{ "mob_id": "mob-1", "agent_identity": "worker-2" }]),
            );
        }
        assert_eq!(serde_json::to_value(&answer)?, released_plus_list);
        assert_eq!(
            serde_json::to_string(&MobRetireMemberResult::new(true, Vec::new()))?,
            r#"{"retired":true,"reporting_members":[]}"#
        );

        // The released struct reads the answer and ignores the list; the
        // answer type reads what the released struct wrote as an empty list.
        assert_eq!(
            serde_json::from_str::<MobRetireResult>(&answer_text)?,
            released
        );
        assert_eq!(
            serde_json::from_str::<MobRetireMemberResult>(&released_text)?,
            MobRetireMemberResult::new(true, Vec::new())
        );
        Ok(())
    }

    #[test]
    fn incomplete_destroy_data_carries_its_code_and_is_retryable() -> Result<(), serde_json::Error>
    {
        assert_eq!(
            serde_json::to_value(WireMobDestroyIncompleteData::new(
                WireMobDestroyReport::default()
            ))?,
            serde_json::json!({
                "code": "mob_destroy_incomplete",
                "destroy_report": {
                    "remote_cleanup_deadline_exceeded": false,
                    "metadata_scrubbed": false,
                    "events_cleared": false,
                    "namespace_cleaned": false,
                },
                "retryable": true,
            })
        );
        Ok(())
    }
}
