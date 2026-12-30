//! Identity requests under the host's identity policy: one change policy
//! for every identity, the canonical rendering of a request and its
//! structured presentation.
//!
//! A host lets agents, itself or its console ask for changes of durable
//! identities: to create one, update one, archive or unarchive one, remove
//! one, or adopt one. An identity a request creates is declared with the
//! spec a host's roster declares an identity with (`DurableAgentSpec`),
//! binds its profile directly, and differs from a declared identity in
//! nothing: the requester is recorded, and grants no authority. The policy
//! comes from
//! `runtime_options.identity_creation`, or the Rust form a native host
//! composition returns (`GatewayHostComposition::identity_creation_policy`).
//! This module is the pure policy layer of that capability:
//!
//! - the policy: parsing and validation, refused typed (`PolicyRefusal`),
//!   and which source a launch uses (`resolve_launch_policy`);
//! - requests: normalization of a create, an update, an archive, an
//!   unarchive, a removal or an adoption against the
//!   policy, refused with the closed vocabulary (`IdentityRefusal`), and the
//!   approval plan of the normalized request, whose rules select by the
//!   change, the requester (kind, host surface, agent identity, profile and
//!   authority labels), and the target's identity, profile and authority
//!   labels;
//! - `render_v1`: the one canonical, complete plain-text rendering whose
//!   sha256 is the decision's subject digest, with the host's consequence
//!   lines in their own section, and its canonical parts;
//! - the structured card, parsed from the rendering.
//!
//! On it stands the interface every surface and every part shares:
//!
//! - the family (`family`): one typed request per operation of
//!   `meta/identity/*`, its typed answer, and the trait a surface calls
//!   (`IdentityFamily`);
//! - the typed outcome (`outcome`): `done`, `pending_decision`,
//!   `pending_preparation`, `refused {kind, field?, retryable, detail}`;
//! - the operation id (`operation`): the one function that makes a caller's
//!   request id Core's operation id, namespaced by the requester;
//! - the executor seam (`executor`): commit this normalized request under
//!   this consent, as this requester, in this mob, over Core's change path.
//!
//! The decisions held for a change (`decided`) stand on it: a change whose
//! outcome is `require_approval` is held as a durable decision, decided by
//! a person through the decisions surface, and carried out by the decision
//! kind's executor through the seam.
//!
//! The family's implementation over the host's rules, the host RPC methods
//! and the agent tools build on this module; none of them is here.

/// The wire tokens of a closed vocabulary, listed once with their variants.
/// It gives the type `ALL_TOKENS`, every token in declaration order, and
/// `listed_token`, whose match is exhaustive: a variant that is not listed
/// here with its token fails to compile, so the list cannot fall behind the
/// type. A second list, `also`, holds the variants that write a token the
/// first list holds already (a value new to the type that the wire says
/// with a token the vocabulary has): they are matched, and add nothing to
/// `ALL_TOKENS`.
macro_rules! closed_tokens {
    ($type:ty { $($variant:ident => $token:literal),+ $(,)? }) => {
        closed_tokens!($type { $($variant => $token),+ } also {});
    };
    (
        $type:ty { $($variant:ident => $token:literal),+ $(,)? }
        also { $($also:ident => $also_token:literal),* $(,)? }
    ) => {
        impl $type {
            /// Every wire token of the vocabulary, in declaration order.
            #[allow(
                dead_code,
                reason = "read by the row that pins each closed vocabulary's token list"
            )]
            pub(crate) const ALL_TOKENS: &'static [&'static str] = &[$($token),+];

            /// The value's wire token.
            const fn listed_token(&self) -> &'static str {
                match self {
                    $(Self::$variant { .. } => $token,)+
                    $(Self::$also { .. } => $also_token,)*
                }
            }
        }
    };
}

mod agent_tools;
mod approval;
mod config;
mod consequences;
mod decided;
mod digest;
mod escape;
mod executor;
mod family;
mod gate;
pub(crate) mod model_choice;
mod operation;
mod outcome;
mod parts;
mod policy;
mod presentation;
mod refusal;
mod render;
mod request;
mod schedules;
pub(crate) mod tool_overrides;
mod tools_read;

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
mod interface_tests;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
mod tests;

pub use agent_tools::{
    IDENTITY_ARCHIVE, IDENTITY_CREATE, IDENTITY_DIRECTORY, IDENTITY_GET, IDENTITY_LIST,
    IDENTITY_REMOVE, IDENTITY_TOOLS, IDENTITY_UNARCHIVE, IDENTITY_UPDATE, IdentityAgentTools,
    IdentityToolAnswer, IdentityToolCallSite, IdentityToolCaller, IdentityToolFault,
    identity_tool_catalog, identity_tool_defs, identity_tool_provenance, is_identity_tool,
};
pub use approval::{
    ApprovalPlan, PlanRequest, PlanTarget, PlannedOutcome, ToolsApprovalPlan, plan_approval,
};
pub use config::{
    ApprovalConfig, ApprovalKind, ApprovalOutcomeConfig, ApprovalRuleConfig, ApproverConfig,
    AuthorityFieldConfig, ChangeClass, IdentityCreationConfig, MAX_DECISION_TIMEOUT_MS,
    PeerOutcome, PeerRuleConfig, PeersConfig, PreparationConfig, PreparationMode, RequesterKind,
    RequesterSelectorConfig, ReservedKeysConfig, SelectorConfig, TimeoutsConfig,
    ToolsApprovalConfig, ToolsRuleConfig,
};
pub use consequences::{
    CONSEQUENCES_CALLBACK, ConsequenceHook, ConsequenceLine, HookRefusal, HostConsequences,
    consequences_callback_params, host_consequences_of, parse_consequences_callback_result,
};
pub use decided::{
    HELD_CHANGE_FORMAT, HeldChangeFamilies, HeldChangeHost, HeldFamily, HeldIdentityChange,
    HeldTarget, IDENTITY_DECISION_KINDS, IdentityDecisionNotice, IdentityDecisionNotices,
    IdentityDecisions, KeyedSendNotices, MOB_REPLACED_REFUSAL, NoRequesterNotices,
    REQUESTER_TRUST_DOMAIN_PREFIX, SUBJECT_WIDENED_REFUSAL,
};
pub use digest::Sha256Digest;
pub use executor::{
    AGENT_SPECS_NOT_GIVEN, AgentAdmission, AgentSpecs, ChangeCommit, ChangeCommitted,
    ChangeConsent, ChangeRequester, CoreChangeExecutor, ExecutorError, IdentityChangeExecutor,
    InstructionStep, OwnedMobNotKnown, OwnedMobNotKnownCause, OwnedMobQuarantined, OwnedMobs,
    OwnedMobsRead, committed_outcome, consent_of_plan, refusal_of_core, refusal_of_error,
};
// The settle of an agent's preparation, as the seam and the family take it.
pub use executor::{MOVE_INTO_PREPARED_PROFILE, PreparationSettle};
pub use family::{
    AgentEntered, AgentPage, AgentProvenance, AgentReadiness, AgentRecord, AgentRef, AgentSet,
    AgentSpec, AgentSummary, ChangePlan, ChangesHold, ChangesHoldRequest, ConsentSummary,
    CreateAgents, DirectoryCause, DirectoryPage, DirectoryPeer, DirectoryProfile,
    DirectoryRequester, DirectoryVerdict, GetAgent, IdentityChangeCall, IdentityChangeSpec,
    IdentityFamily, IdentityRead, IdentityReadAnswer, ListAgents, OperationRef, OperationState,
    ReadDirectory, ToolsChangePlan, UpdateAgent, WithdrawRequest, Withdrawn,
};
pub use family::{SettlePreparation, SettlePreparationCall};
pub(crate) use gate::IdentityGate;
// For a surface whose mob is served by a family that is not the launch's
// own: whether an agent's record holds tool overrides.
pub(crate) use gate::agent_holds_tool_overrides;
// For a surface: the attached family as its caller calls it, with whether
// it is the launch's own, from one read of what is attached.
pub(crate) use gate::{InstructionEditor, ServedFamily};
// For the composition of a mob a host serves beside its launch mob.
pub(crate) use gate::{LaunchIdentityPolicy, attach_host_mob_family};
// For the rows that ask the gate's own reader about a mob of a mob set.
#[cfg(test)]
pub(crate) use gate::PrivateMembers;
pub use gate::{
    FIRST_MESSAGE_IN_GOVERNED_REALM, IdentityFamilyOptions, IdentityFamilySlot, IdentityHostHooks,
    PeerVisibility,
};
pub use model_choice::{
    AgentModelChange, AgentModelChoice, AgentModelSelection, AgentWithModel, CreateWithModels,
    DirectoryWithModels, ProfileModelChoices, ProfileWithModels,
};
pub use operation::{OperationId, REQUEST_ID_MAX_BYTES, ToolCallOrigin};
pub use outcome::{
    AgentChangeState, AgentOutcome, AgentSeat, BuildRelease, IdentityOutcome,
    InstructionNextSessionReason, InstructionOutcome, InstructionsChanged,
};
pub use parts::{CanonicalPart, canonical_parts, part_ranges, shows_every_part};
pub use policy::{
    ApprovalPolicy, ApprovalRule, ApproverRule, AuthorityFieldRule, CORE_BATCH_MAX,
    DEFAULT_PEER_RULE_ID, IdentityCreationPolicy, META_RESERVED_LABEL_KEYS, OutcomeRule,
    PeerPolicy, PeerRule, PreparationRule, RequesterSelector, RuntimeOptionPolicy, Selector,
    Timeouts, resolve_launch_policy,
};
pub use presentation::{CardBlock, CardEntry, CardError, CardValue, StructuredCard, ValueSegment};
pub use refusal::{
    IdentityRefusal, IdentityRefusalKind, NameTakenBy, NotAdoptableReason, PolicyRefusal,
    PolicyRefusalKind, RequestProblem, TOOLS_CHANGE_WORD, ValidationRefusal,
};
pub use render::{
    AgentTools, HOST_CONSEQUENCE_MAX_BYTES, HOST_CONSEQUENCES_MAX_BYTES, ProfileTools,
    REALM_PROFILE_UNREADABLE, RENDERER, RENDERING_MAX_BYTES, Rendering, ToolConfigurations, labels,
    render_held_v1, render_v1,
};
pub use request::{
    AdoptIdentitySpec, ArchiveIdentitySpec, CONSOLE_SURFACE, Consequence, ConsequenceEffect,
    CreateIdentitySpec, CreatedSpec, EdgeBasis, IdentityEntryFacts, IdentityRequest,
    NormalizedRequest, NormalizedToolsUpdate, NormalizedUpdate, PeerFacts, PeerVerdict,
    ProfileChange, REQUEST_BODY_MAX_BYTES, RemoveIdentitySpec, RequestAction, RequestContext,
    RequestEnvelope, Requester, RequesterFacts, SourceEvidence,
    TOOLS_ALONE_HAS_ITS_OWN_NORMAL_FORM, UnarchiveIdentitySpec, UpdateIdentitySpec, UpdateSetSpec,
    UpdatedSpec, core_member_name, evaluate_peer, identity_name_of_member, normalize_adopt,
    normalize_any_update, normalize_archive, normalize_create, normalize_remove,
    normalize_unarchive, normalize_update,
};
pub use schedules::{AgentSchedules, ScheduleEffect, ScheduleRef, SchedulesFollowed};
pub(crate) use tool_overrides::ToolsBySurface;
pub use tool_overrides::{
    AgentToolOverrides, NO_ACCESS_CONFIGURATION, TOOL_CHOICES_NOT_TAKEN, TOOL_FAMILY_ALWAYS_ON,
    TOOL_FAMILY_GRANT_REQUIRED, TOOL_FAMILY_GRANTS_AUTHORITY, TOOL_FAMILY_HAS_NO_TABLE,
    TOOL_FAMILY_NOT_OFFERED_BY_HOST, TOOL_FAMILY_NOT_REMOVED_PER_AGENT, TOOL_GIVEN_BY_PROFILE,
    TOOL_GRANT_REQUIRED, TOOL_HELD_BY_A_MEMBER, TOOL_NOT_OFFERED_BY_HOST,
    TOOL_OVERRIDES_BY_AN_AGENT, TOOL_OVERRIDES_NOT_STORED, TOOL_OVERRIDES_OF_A_PLACED_AGENT,
    TOOL_REASON_TOKENS, ToolFamily, ToolOverridesRequest, ToolSwitch,
};
pub use tools_read::{
    ActiveSource, ENTRY_ACCESS_DENIED, EntryAnswer, GRANT_SPAWN_PROFILES,
    GRANT_WORKGRAPH_NAMESPACE, LOCK_PROFILE_DENIES, LOCK_PROFILE_READ_ONLY, LiveCallable, LiveTool,
    Mounted, REMOVAL_NOT_SUPPORTED, ReadTools, StoredEntry, StoredSwitch, ToolEntry, ToolUnit,
    ToolsChange, ToolsChangeRefusal, ToolsPage, UnitActive, UnitResolved, UnitState,
    UnitSwitchable, UnitUsable, UsableState,
};

// The released request and answer types keep the auto traits they were
// published with. A host's own code passes each between threads and across
// `catch_unwind`, and a private member added to one (a shared trait object,
// say) takes an auto trait away without a word from any other check: this
// stops the build instead.
const _: () = {
    const fn keeps_its_auto_traits<T>()
    where
        T: Send + Sync + std::panic::UnwindSafe + std::panic::RefUnwindSafe,
    {
    }
    keeps_its_auto_traits::<RequesterFacts>();
    keeps_its_auto_traits::<RequestContext<'static>>();
    keeps_its_auto_traits::<IdentityRequest>();
    keeps_its_auto_traits::<NormalizedRequest>();
    keeps_its_auto_traits::<NormalizedToolsUpdate>();
    keeps_its_auto_traits::<NormalizedUpdate>();
    keeps_its_auto_traits::<IdentityChangeCall>();
    keeps_its_auto_traits::<IdentityRead>();
    keeps_its_auto_traits::<IdentityReadAnswer>();
    keeps_its_auto_traits::<ChangePlan>();
    keeps_its_auto_traits::<ApprovalConfig>();
    keeps_its_auto_traits::<IdentityRefusalKind>();
};
