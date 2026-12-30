//! Member-host materialization substrate (multi-host mobs phase 3,
//! DEC-P3H-1..10).
//!
//! Serves the build half of `MaterializeMember`: decompiles the digest-covered
//! [`PortableMemberSpec`] back into `BuildAgentConfigParams` and re-runs the
//! ONE compiler (`crate::build::build_agent_config`) — no second prompt/tool
//! assembly exists (plan §14.2/§15 R1, A1). The member's comms runtime is
//! materializer-built (durable per-session keypair under the daemon's identity
//! root, DEC-P3H-3) and injected into the factory through the
//! `session_comms_runtime_override` type-erasure seam; member-side supervisor
//! authority is HOST-SEEDED through
//! `meerkat_runtime::comms_drain::{bind,authorize}_supervisor_for_materialized_session`
//! (DEC-P3H-4 — no BindMember round trip).
//!
//! Budget carrier (ADJ-1): the digest-covered
//! `PortableSpawnOverlay.budget_limits` is the ONE owner; there is no
//! `budget_seed` sibling anywhere on this path.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use async_trait::async_trait;

use meerkat_contracts::wire::WireAuthBindingRef;
use meerkat_contracts::wire::supervisor_bridge::{
    BridgePeerIdentity, MaterializeLaunchMode, MaterializeLaunchOutcome,
};
use meerkat_contracts::wire::{
    PortableMcpDecl, PortableMemberSpec, PortableSkillSource, PortableSystemPrompt,
    WireResolvedToolAccessPolicy, WireSpawnContinuityIntent,
};
use meerkat_core::agent::CommsRuntime as CoreCommsRuntime;
use meerkat_core::comms::TrustedPeerDescriptor;
use meerkat_core::service::{SessionError, SessionProviderAuthFailure};
use meerkat_core::types::SessionId;
use meerkat_runtime::SessionServiceRuntimeExt as _;

use crate::MobRuntimeMode;
use crate::build::{BuildAgentConfigParams, BuildResumedAgentConfigParams};
use crate::definition::{MobDefinition, SkillSource};
use crate::forked_participant::ForkedParticipantSourceRuntime;
use crate::ids::ProfileName;
use crate::profile::{Profile, ProfileBinding, ResumeOverrideField, ToolConfig};
use crate::runtime::SpawnSystemPromptOverride;
use crate::runtime::host_actor::{
    HostCapabilityFacts, ProviderPresenceProbe, ProviderPresenceProbeError,
};
use crate::runtime::member_upcall::MemberUpcallBindingStamp;
use crate::runtime::provisioner::{
    CommittedRuntimeSessionPublicationLease, MemberSessionDisposalArc,
    MemberSessionDisposalVerdict, PreparedServiceActorTransaction, RuntimeSessionState,
    RuntimeTurnFinalizationBoundaryLease,
    revalidate_session_resume_authority_after_machine_prepare,
};
use crate::runtime::session_service::MobSessionService;
use crate::store::ForkedParticipantStore;

const NONSERVING_CLEANUP_GRACE: std::time::Duration = std::time::Duration::from_secs(30);

// ---------------------------------------------------------------------------
// Tier-2 preflight probe (DEC-P3H-8) — widens the tier-1 presence probe
// ---------------------------------------------------------------------------

/// Typed outcome of the authoritative model/provider/binding preflight.
///
/// These are observations, not host-side semantic state: the generated host
/// authority still owns the final materialization verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MaterializeLlmPreflightOutcome {
    Resolved,
    ModelUnresolvable,
    BindingUnresolvable,
}

/// Tier-2 materialize preflight probe: the tier-1 advisory provider facts
/// plus an exact dry build of the requested LLM identity through the hosting
/// factory's canonical registry and credential resolver.
///
/// Implemented above this crate (the composing binary owns the effective
/// config chain and agent factory) and injected through
/// [`HostMemberSubstrate::preflight_probe`]. The factory may execute or
/// refresh host-local credential sources exactly as a subsequent build would;
/// it never writes session or mob state. The machine composes the verdict
/// from the typed outcome (A11).
#[async_trait]
pub trait MaterializePreflightProbe: ProviderPresenceProbe {
    /// Resolve the exact digest-covered model/provider/binding tuple through
    /// the same host factory seam the subsequent member build uses.
    ///
    /// `resume_prior` is the resumed session's durable identity (`None` for a
    /// fresh member). A resume that switches provider keeps the durable
    /// credential account exactly as the build does, so the preflight and
    /// the build reach the same route or the same refusal.
    async fn preflight_llm_identity(
        &self,
        identity: &meerkat_core::SessionLlmIdentity,
        resume_prior: Option<&meerkat_core::SessionLlmIdentity>,
        custom_models: &BTreeMap<String, meerkat_core::config::CustomModelConfig>,
        preferred_realm: Option<&meerkat_core::RealmId>,
        auth_lease_handle: &meerkat_core::handles::GeneratedAuthLeaseHandle,
    ) -> Result<MaterializeLlmPreflightOutcome, ProviderPresenceProbeError>;
}

// ---------------------------------------------------------------------------
// Substrate bundle (DEC-P3H-2)
// ---------------------------------------------------------------------------

/// Member-build substrate for `MaterializeMember`/`ReleaseMember` serving.
/// `None` on `MobHostActorConfig.member_host` ⇒ those commands typed-reject
/// `Unavailable` (bind-only composition; fixtures that only test bind keep
/// working unchanged).
pub struct HostMemberSubstrate {
    pub session_service: Arc<dyn MobSessionService>,
    pub runtime_adapter: Arc<meerkat_runtime::MeerkatMachine>,
    /// Optional host selection of each served member's destination, installed
    /// on the member's exact registration on `runtime_adapter`. A refusal or
    /// failed install refuses the member.
    pub member_runtime_registration_hook: Option<Arc<dyn super::MemberRuntimeRegistrationHook>>,
    /// Process-local provider registry used to bind exact application policy
    /// identities during member construction. Policy content is never carried
    /// in the portable member spec.
    pub tool_consequence_policy_registry: Option<Arc<meerkat_core::ToolConsequencePolicyRegistry>>,
    /// Durable event projection for generation-floor capture on Resume.
    /// `None` only for explicitly ephemeral hosts.
    pub durable_event_log:
        Option<Arc<dyn meerkat_runtime::member_observation::DurableEventLogRead>>,
    /// The daemon's opened-backend durability fact.
    pub realm_backend_persistent: bool,
    /// Identity root for durable per-session member keypairs (DEC-P3H-3) —
    /// stable across restart, so the revived member pubkey never changes
    /// (A20: host-autonomous revival produces NO ack to refresh
    /// `member_peer_ids`).
    pub member_identity_root: std::path::PathBuf,
    /// Tier-2 preflight probe (extends the tier-1 `ProviderPresenceProbe`).
    pub preflight_probe: Arc<dyn MaterializePreflightProbe>,
    /// Explicit realm-scoped source-owner capability inputs. All three must be
    /// present to serve V6; legacy hosts omit them and reject V6 typed.
    pub forked_participant_realm: Option<meerkat_core::RealmId>,
    pub forked_participant_store: Option<Arc<dyn ForkedParticipantStore>>,
    pub forked_participant_source_runtime: Option<Arc<dyn ForkedParticipantSourceRuntime>>,
}

// ---------------------------------------------------------------------------
// Typed errors
// ---------------------------------------------------------------------------

/// Typed decompile failure: the spec decoded on the wire but cannot be
/// re-validated into domain build inputs on this host. Ordinary validation —
/// never laundered into `Internal`.
#[derive(Debug, thiserror::Error)]
pub enum MaterializeDecompileError {
    #[error("portable output_schema is not a valid schema: {detail}")]
    OutputSchema { detail: String },
    #[error("portable spec context is not valid JSON: {detail}")]
    Context { detail: String },
    #[error("mob tool authority context projection failed to rehydrate: {detail}")]
    AuthorityContext { detail: String },
    #[error(
        "declared MCP stdio env key '{key}' for server '{server}' is absent from the host environment"
    )]
    McpEnvKeyMissing { server: String, key: String },
    #[error(
        "declared MCP HTTP header names for server '{server}' have no host-side value source \
         in this engine version (v1 compiles them empty)"
    )]
    McpHeaderNamesUnsupported { server: String },
    #[error("MCP connect timeout for server '{server}' exceeds the supported range")]
    McpTimeoutOutOfRange { server: String },
    /// A carried access ceiling is invalid; it is refused, never stripped.
    #[error(transparent)]
    McpAccessInvalid(#[from] meerkat_core::McpServerAccessError),
    /// The spec gives the member the work order tools and this host was
    /// started without serving them. The member is refused: it is never
    /// built without the tools its controlling host recorded for it.
    #[error(
        "member '{agent_identity}' was given the work order tools, but this member host does not serve them"
    )]
    WorkOrdersNotServed { agent_identity: String },
}

/// Typed materialize serving failure with its wire projection.
#[derive(Debug, thiserror::Error)]
pub enum MaterializeServeError {
    #[error(transparent)]
    Decompile(#[from] MaterializeDecompileError),
    #[error("resume session '{session_id}' not found on the member host")]
    ResumeSessionNotFound { session_id: String },
    #[error(
        "recorded session '{session_id}' is terminal {state} and cannot be revived at the same tuple; the controller must advance the member generation"
    )]
    ResumeSessionNonRecoverable { session_id: String, state: String },
    #[error("resume rejected: {}", .0.detail)]
    ResumeRejected(crate::runtime::SessionResumeRejection),
    #[error("resume session id '{session_id}' is not a valid session id: {detail}")]
    ResumeSessionIdInvalid { session_id: String, detail: String },
    #[error("member build compile failed: {0}")]
    Build(#[from] crate::error::MobError),
    #[error("member comms runtime construction failed: {detail}")]
    Comms { detail: String },
    #[error("host-seeded supervisor bind failed: {detail}")]
    SupervisorBind { detail: String },
    #[error("member session service failed: {0}")]
    SessionService(#[from] SessionError),
    #[error("member LLM binding '{realm}/{binding}' became unresolvable after preflight: {detail}")]
    AuthBindingUnresolvable {
        realm: String,
        binding: String,
        detail: String,
    },
    #[error("{}", .0.public_message())]
    ProviderAuth(SessionProviderAuthFailure),
    #[error("session service returned '{created}' for admitted member session '{expected}'")]
    IdentityMismatch { expected: String, created: String },
    #[error("runtime session bindings preparation failed: {detail}")]
    Bindings { detail: String },
    /// The session a `Fresh` launch mints refused the operator-instruction
    /// snapshot the materialize carried (V7), before anything was built.
    #[error("the member's operator-instruction snapshot was refused: {detail}")]
    InstructionTargetRefused {
        code: meerkat_core::InstructionSetErrorCode,
        detail: String,
    },
    #[error("member session executor attachment failed: {detail}")]
    ExecutorAttach { detail: String },
    #[error("member durable event floor read failed: {detail}")]
    EventFloor { detail: String },
    #[error(
        "unrecorded member session '{session_id}' could not be proven quiescent after '{original}': {cleanup}"
    )]
    UnrecordedSessionCleanup {
        session_id: String,
        original: String,
        cleanup: String,
    },
    #[error(
        "revived member keypair diverged from the recorded pubkey (recorded '{recorded}', derived '{derived}')"
    )]
    RevivedIdentityDiverged { recorded: String, derived: String },
    /// The member participant name could not be published because a
    /// *different* live public key already holds that route.
    ///
    /// Re-carries [`meerkat_comms::RegistrationRejection::NameOccupied`]'s
    /// `holder_pubkey` verbatim rather than flattening it into [`Self::Comms`]'s
    /// prose. Construct only from `crate::error::comms_name_occupancy_holder`.
    #[error(
        "{}",
        crate::error::participant_name_occupied_message(participant_name, holder_pubkey)
    )]
    ParticipantNameOccupied {
        participant_name: String,
        holder_pubkey: meerkat_comms::PubKey,
    },
}

impl MaterializeServeError {
    /// Whether continuing to mutate host authority in this actor would risk
    /// orphaning a runtime that no durable row can enumerate.
    pub fn requires_actor_fail_stop(&self) -> bool {
        matches!(self, Self::UnrecordedSessionCleanup { .. })
    }

    /// The wire rejection projection (cause + reason). `Internal` is reserved
    /// for genuine invariant/infrastructure faults; decode-adjacent
    /// validation failures map to `Unsupported` with the typed detail.
    pub fn wire_cause(
        &self,
    ) -> (
        meerkat_contracts::wire::supervisor_bridge::BridgeRejectionCause,
        String,
    ) {
        use meerkat_contracts::wire::supervisor_bridge::BridgeRejectionCause as Cause;
        match self {
            Self::Decompile(err) => (Cause::Unsupported, err.to_string()),
            Self::ResumeSessionNotFound { .. } | Self::ResumeSessionNonRecoverable { .. } => {
                (Cause::ResumeSessionNotFound, self.to_string())
            }
            Self::ResumeRejected(rejection) => match rejection.terminality {
                crate::runtime::ResumeVerdictTerminality::StableParkable => {
                    (Cause::ResumeSessionNotFound, self.to_string())
                }
                crate::runtime::ResumeVerdictTerminality::TransientRetryable => {
                    (Cause::Unavailable, self.to_string())
                }
            },
            Self::ResumeSessionIdInvalid { .. } => (Cause::Unsupported, self.to_string()),
            Self::InstructionTargetRefused { code, .. } => {
                (Cause::InstructionTargetRefused { code: *code }, self.to_string())
            }
            Self::AuthBindingUnresolvable { realm, binding, .. } => (
                Cause::AuthBindingUnresolvable {
                    realm: realm.clone(),
                    binding: binding.clone(),
                },
                format!(
                    "materialize rejected: auth binding '{realm}/{binding}' is unresolvable on this host"
                ),
            ),
            Self::ProviderAuth(failure) => (
                Cause::MaterializeBuildRejected {
                    cause: meerkat_contracts::wire::supervisor_bridge::MemberBuildRejection::from_provider_auth_failure(
                        failure,
                    ),
                },
                format!("materialize rejected: {}", failure.public_message()),
            ),
            // `ParticipantNameOccupied` deliberately keeps the pre-existing
            // `Internal` wire projection: there is no `BridgeRejectionCause`
            // that means "participant name held by a live incumbent", and
            // minting one is a `meerkat-contracts` change (schema regen + SDK
            // codegen + version parity). Remote controllers see exactly what
            // they see today, with the operator remedy in the detail string;
            // in-process embedders get the typed variant.
            Self::Build(_)
            | Self::Comms { .. }
            | Self::ParticipantNameOccupied { .. }
            | Self::SupervisorBind { .. }
            | Self::SessionService(_)
            | Self::IdentityMismatch { .. }
            | Self::Bindings { .. }
            | Self::ExecutorAttach { .. }
            | Self::EventFloor { .. }
            | Self::UnrecordedSessionCleanup { .. }
            | Self::RevivedIdentityDiverged { .. } => (Cause::Internal, self.to_string()),
        }
    }
}

/// The carrier of the session a `Fresh` launch mints: a session of the
/// pre-assigned id and nothing else, which is how a member spawned on the
/// controlling host is built
/// ([`meerkat_core::service::SessionBuildOptions::mint_session_with_id`]).
/// When the materialize carried the member's operator-instruction snapshot
/// (V7), the session is born with it: the session's own authority decides
/// the snapshot, as it does a delivered one, and its refusal travels typed.
fn born_session_carrier(
    session_id: &SessionId,
    instruction_target: Option<meerkat_core::InstructionTargetRecord>,
) -> Result<meerkat_core::Session, MaterializeServeError> {
    let mut carrier = meerkat_core::Session::with_id(session_id.clone());
    if let Some(record) = instruction_target {
        carrier.record_instruction_target(record).map_err(|error| {
            MaterializeServeError::InstructionTargetRefused {
                code: error.code(),
                detail: error.to_string(),
            }
        })?;
    }
    Ok(carrier)
}

fn classify_materialize_create_error(
    error: crate::error::MobError,
    spec: &PortableMemberSpec,
) -> MaterializeServeError {
    if let crate::error::MobError::SessionError(session_error) = &error
        && let Some(failure) = session_error.provider_auth_failure_data()
    {
        return MaterializeServeError::ProviderAuth(failure);
    }

    let llm_identity_unresolvable = matches!(
        &error,
        crate::error::MobError::SessionError(session_error)
            if session_error.is_build_llm_identity_unresolvable()
    );
    if !llm_identity_unresolvable {
        return MaterializeServeError::Build(error);
    }

    let (realm, binding) = spec
        .overlay
        .auth_binding
        .as_ref()
        .map(|binding| {
            (
                binding.realm.as_str().to_string(),
                binding.binding.as_str().to_string(),
            )
        })
        .unwrap_or_else(|| {
            (
                "env_default".to_string(),
                spec.profile.provider.as_str().to_string(),
            )
        });
    MaterializeServeError::AuthBindingUnresolvable {
        realm,
        binding,
        detail: error.to_string(),
    }
}

fn generation_start_seq_after(latest_seq: Option<u64>) -> Result<u64, MaterializeServeError> {
    latest_seq.unwrap_or(0).checked_add(1).ok_or_else(|| {
        MaterializeServeError::EventFloor {
            detail: "resume event sequence space is exhausted at u64::MAX; no strictly later generation floor can be represented".to_string(),
        }
    })
}

fn combine_unregister_cleanup_result(
    session_id: &SessionId,
    context: &str,
    unregister_error: Option<meerkat_runtime::RuntimeDriverError>,
    fallback_result: Result<(), MaterializeServeError>,
) -> Result<(), MaterializeServeError> {
    match (unregister_error, fallback_result) {
        (None, result) => result,
        // Absence is idempotent only after the fallback fence independently
        // proved the machine registration, service actor, and sidecar absent.
        (Some(meerkat_runtime::RuntimeDriverError::NotFound { .. }), Ok(())) => Ok(()),
        (Some(unregister), Ok(())) => Err(MaterializeServeError::Bindings {
            detail: format!(
                "{context}: runtime unregister failed for session {session_id}: {unregister}"
            ),
        }),
        (Some(unregister), Err(fallback)) => Err(MaterializeServeError::Bindings {
            detail: format!(
                "{context}: runtime unregister failed for session {session_id}: {unregister}; fallback cleanup also failed: {fallback}"
            ),
        }),
    }
}

fn combine_prepared_session_unregister_result(
    session_id: &SessionId,
    original: MaterializeServeError,
    unregister_result: Result<(), meerkat_runtime::RuntimeDriverError>,
) -> MaterializeServeError {
    match unregister_result {
        Ok(()) => original,
        Err(cleanup) => MaterializeServeError::UnrecordedSessionCleanup {
            session_id: session_id.to_string(),
            original: original.to_string(),
            cleanup: format!("prepared runtime unregister failed: {cleanup}"),
        },
    }
}

/// A rollback that keeps the turn-finalization boundary must run before any
/// actor is published (see `rollback_prepared_session_after_failure`). Debug
/// builds fail here, instead of risking a deadlock, if a change publishes
/// the actor earlier; [`published_actor_rollback_refusal`] is the release
/// build's check.
fn debug_assert_no_published_actor(
    actor_witness_slot: &meerkat_session::LiveSessionActorWitnessSlot,
) {
    debug_assert!(
        actor_witness_slot.witness().is_none(),
        "a rollback that keeps the turn-finalization boundary ran after actor publication"
    );
}

/// The release-build check before a rollback that keeps the
/// turn-finalization boundary: one read of the witness slot. With an actor
/// published, that rollback could wait forever on a concurrent raw
/// unregister (#1814), so the caller skips it and returns this typed error
/// instead. The error fail-stops the serving actor, and the prepared
/// registration is left to its drop-time abort, which never holds B.
pub(super) fn published_actor_rollback_refusal(
    session_id: &SessionId,
    actor_witness_slot: &meerkat_session::LiveSessionActorWitnessSlot,
    original: impl std::fmt::Display,
) -> Option<MaterializeServeError> {
    if actor_witness_slot.witness().is_none() {
        return None;
    }
    Some(MaterializeServeError::UnrecordedSessionCleanup {
        session_id: session_id.to_string(),
        original: original.to_string(),
        cleanup: "rollback refused: an actor was published before a rollback that keeps the \
                  turn-finalization boundary"
            .to_string(),
    })
}

/// Validate every deterministic conversion in a portable member spec without
/// consulting host-local secret values. A missing environment value is an
/// availability fact, not durable corruption; supplying inert placeholders
/// lets validation continue far enough to expose any later structural fault.
pub fn validate_portable_spec_structure(
    spec: &PortableMemberSpec,
) -> Result<(), MaterializeDecompileError> {
    decompile_portable_spec_with_env(spec, &|_| Some(String::new())).map(drop)
}

/// Decompile a [`PortableMemberSpec`] into owned inputs for the ONE compiler.
/// Total over the spec's fields (T21): every carried fact lands in exactly
/// one build destination; structurally-absent facts have nothing to map.
pub fn decompile_portable_spec(
    spec: &PortableMemberSpec,
) -> Result<DecompiledMemberBuild, MaterializeDecompileError> {
    decompile_portable_spec_with_env(spec, &|key| std::env::var(key).ok())
}

// ---------------------------------------------------------------------------
// Spec decompile (the A1 one-compiler answer) — §4.2 field-for-field
// ---------------------------------------------------------------------------

/// System prompt as decompiled from the portable overlay. `Inherit` is
/// decode-unrepresentable (R3), so the compiler's Inherit fallback is
/// unreachable for materialized members by construction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecompiledSystemPrompt {
    Replace(String),
    Disable,
}

/// Owned build inputs recovered from a [`PortableMemberSpec`]. Feeds the ONE
/// compiler (`build_agent_config`) plus the post-compile stamps the spec does
/// not carry (comms runtime override, `host_prompt_sections`, keep_alive).
pub struct DecompiledMemberBuild {
    pub mob_id: crate::ids::MobId,
    pub profile_name: crate::ids::ProfileName,
    pub agent_identity: crate::ids::AgentIdentity,
    pub profile: Profile,
    /// Minimal definition shim carrying exactly the four extract facts the
    /// compiler reads: `models`, `image_generation_provider`, `skills`
    /// (inline-only) and the profile-name roster (default spawn-profile grant
    /// parity). Nothing else in the shim is ever read by the compiler.
    pub definition: MobDefinition,
    pub context: Option<serde_json::Value>,
    pub labels: Option<BTreeMap<String, String>>,
    pub additional_instructions: Option<Vec<String>>,
    pub system_prompt: DecompiledSystemPrompt,
    pub tool_access_policy: Option<meerkat_core::ops::ToolAccessPolicy>,
    pub web_search_override: meerkat_core::ToolCategoryOverride,
    pub application_tool_policy: meerkat_core::ApplicationToolPolicyBinding,
    /// Rehydrated UNSEALED context (serde cannot mint the seal) — visibility
    /// composition only; dispatch authority is controlling-side (R6).
    pub mob_tool_authority_context: Option<meerkat_core::service::MobToolAuthorityContext>,
    pub auth_binding: Option<meerkat_core::AuthBindingRef>,
    /// ADJ-1: the digest-covered overlay budget is the ONE budget carrier.
    pub budget_limits: Option<meerkat_core::BudgetLimits>,
    /// The member's own resolved policy — the O3 Inherit-resolution source
    /// for child spawns through the member-operator forwarding dispatcher.
    pub requester_resolved_policy: Option<WireResolvedToolAccessPolicy>,
}

fn wire_runtime_mode_to_domain(
    mode: meerkat_contracts::wire::WireMobRuntimeMode,
) -> MobRuntimeMode {
    match mode {
        meerkat_contracts::wire::WireMobRuntimeMode::AutonomousHost => {
            MobRuntimeMode::AutonomousHost
        }
        meerkat_contracts::wire::WireMobRuntimeMode::TurnDriven => MobRuntimeMode::TurnDriven,
    }
}

fn wire_resume_override_to_domain(
    field: meerkat_contracts::wire::WireMobResumeOverrideField,
) -> ResumeOverrideField {
    match field {
        meerkat_contracts::wire::WireMobResumeOverrideField::Model => ResumeOverrideField::Model,
        meerkat_contracts::wire::WireMobResumeOverrideField::Provider => {
            ResumeOverrideField::Provider
        }
        meerkat_contracts::wire::WireMobResumeOverrideField::ProviderParams => {
            ResumeOverrideField::ProviderParams
        }
        meerkat_contracts::wire::WireMobResumeOverrideField::ReasoningEffort => {
            ResumeOverrideField::ReasoningEffort
        }
    }
}

fn decompile_mcp_servers(
    decls: &BTreeMap<String, PortableMcpDecl>,
    env_lookup: &impl Fn(&str) -> Option<String>,
) -> Result<Vec<meerkat_core::mcp_config::McpServerConfig>, MaterializeDecompileError> {
    let mut servers = Vec::with_capacity(decls.len());
    for (name, decl) in decls {
        match decl {
            PortableMcpDecl::Stdio {
                command,
                args,
                required_env_keys,
                connect_timeout_secs,
                tool_names,
                access,
            } => {
                // Values never travel (A10): declared stdio env keys are
                // satisfied from the HOST's own process environment; a
                // missing key is a typed error (preflight verified presence,
                // this read is the value fetch).
                let mut env = HashMap::with_capacity(required_env_keys.len());
                for key in required_env_keys {
                    let value = env_lookup(key).ok_or_else(|| {
                        MaterializeDecompileError::McpEnvKeyMissing {
                            server: name.clone(),
                            key: key.clone(),
                        }
                    })?;
                    env.insert(key.clone(), value);
                }
                let mut server = meerkat_core::mcp_config::McpServerConfig::stdio(
                    name.clone(),
                    command.clone(),
                    args.clone(),
                    env,
                );
                server.tool_names = tool_names.clone();
                server.access = access.clone();
                if let Some(secs) = connect_timeout_secs {
                    server.connect_timeout_secs = Some(u32::try_from(*secs).map_err(|_| {
                        MaterializeDecompileError::McpTimeoutOutOfRange {
                            server: name.clone(),
                        }
                    })?);
                }
                server.validate_access()?;
                servers.push(server);
            }
            PortableMcpDecl::Http {
                url,
                http_transport,
                oauth_account,
                required_header_names,
                connect_timeout_secs,
                tool_names,
                access,
            } => {
                // v1 compiles header names empty (spec-compiler rule); a
                // non-empty set has no host-side value source — fail closed,
                // never strip.
                if !required_header_names.is_empty() {
                    return Err(MaterializeDecompileError::McpHeaderNamesUnsupported {
                        server: name.clone(),
                    });
                }
                let server = meerkat_core::mcp_config::McpServerConfig {
                    name: name.clone(),
                    transport: meerkat_core::mcp_config::McpTransportConfig::Http(
                        meerkat_core::mcp_config::McpHttpConfig {
                            url: url.clone(),
                            headers: HashMap::new(),
                            transport: *http_transport,
                            oauth_account: oauth_account.clone(),
                            oauth_account_selection: None,
                        },
                    ),
                    tool_names: tool_names.clone(),
                    access: access.clone(),
                    // Portable HTTP servers never carry a connector binding.
                    connector: None,
                    account: None,
                    connect_timeout_secs: connect_timeout_secs
                        .map(|seconds| {
                            u32::try_from(seconds).map_err(|_| {
                                MaterializeDecompileError::McpTimeoutOutOfRange {
                                    server: name.clone(),
                                }
                            })
                        })
                        .transpose()?,
                };
                server.validate_access()?;
                servers.push(server);
            }
        }
    }
    Ok(servers)
}

fn decompile_portable_spec_with_env(
    spec: &PortableMemberSpec,
    env_lookup: &impl Fn(&str) -> Option<String>,
) -> Result<DecompiledMemberBuild, MaterializeDecompileError> {
    let output_schema = spec
        .profile
        .output_schema
        .as_ref()
        .map(|envelope| {
            let value =
                envelope
                    .to_value()
                    .map_err(|err| MaterializeDecompileError::OutputSchema {
                        detail: err.to_string(),
                    })?;
            meerkat_core::MeerkatSchema::new(value).map_err(|err| {
                MaterializeDecompileError::OutputSchema {
                    detail: err.to_string(),
                }
            })
        })
        .transpose()?;

    let mut profile = Profile {
        model_fallback: spec.profile.model_fallback.clone(),
        model: spec.profile.model.clone(),
        // Provider is REQUIRED on the portable profile (R4): the member host
        // never re-infers a provider for the model id.
        provider: Some(spec.profile.provider),
        self_hosted_server_id: spec.profile.self_hosted_server_id.clone(),
        // A placed member resolves its credentials here, on its member host:
        // the spec overlay's binding applies, never a profile's.
        auth_binding: None,
        image_generation_provider: spec.profile.image_generation_provider,
        auto_compact_threshold: spec.profile.auto_compact_threshold,
        resume_overrides: spec
            .profile
            .resume_overrides
            .iter()
            .copied()
            .map(wire_resume_override_to_domain)
            .collect(),
        skills: spec.profile.skills.clone(),
        tools: ToolConfig {
            builtins: spec.profile.tools.builtins,
            shell: spec.profile.tools.shell,
            comms: spec.profile.tools.comms,
            memory: spec.profile.tools.memory,
            workgraph: spec.profile.tools.workgraph,
            mob: spec.profile.tools.mob,
            schedule: spec.profile.tools.schedule,
            image_generation: spec.profile.tools.image_generation,
            web_search: spec.profile.tools.web_search,
            read_only: spec.profile.tools.read_only,
            deny: spec.profile.tools.deny.clone(),
            // Nor does the portable spec carry a discovery choice: a member
            // placed on this host is built with none.
            discovery: Default::default(),
            // The host-surface MCP allowlist and rust bundles are
            // structurally absent from the portable vocabulary (A4) —
            // nothing to map.
            mcp: Vec::new(),
            mcp_servers: decompile_mcp_servers(&spec.profile.tools.mcp_servers, env_lookup)?,
            rust_bundles: Vec::new(),
            bundles: Vec::new(),
            grant_gated: Default::default(),
            placed_work_orders: false,
        },
        peer_description: spec.profile.peer_description.clone(),
        external_addressable: spec.profile.external_addressable,
        // Placement is not backend vocabulary; binding is machine-owned.
        backend: None,
        runtime_mode: wire_runtime_mode_to_domain(spec.profile.runtime_mode),
        max_inline_peer_notifications: spec.profile.max_inline_peer_notifications,
        output_schema,
        provider_params: spec.profile.provider_params.clone().map(Into::into),
        durable: spec.profile.durable,
    };
    let category_overrides = spec.overlay.tool_category_overrides;
    profile.tools.builtins = category_overrides.builtins.resolve(profile.tools.builtins);
    profile.tools.shell = category_overrides.shell.resolve(profile.tools.shell);
    profile.tools.comms = category_overrides.comms.resolve(profile.tools.comms);
    profile.tools.mob = category_overrides.mob.resolve(profile.tools.mob);
    profile.tools.memory = category_overrides.memory.resolve(profile.tools.memory);
    profile.tools.schedule = category_overrides.schedule.resolve(profile.tools.schedule);
    profile.tools.workgraph = category_overrides
        .workgraph
        .resolve(profile.tools.workgraph);
    profile.tools.image_generation = category_overrides
        .image_generation
        .resolve(profile.tools.image_generation);
    profile.tools.web_search = category_overrides
        .web_search
        .to_override()
        .or(profile.tools.web_search);

    // Minimal definition shim: exactly the extract facts the compiler reads.
    let mut definition = MobDefinition::explicit(spec.mob_id.as_str());
    definition.models = spec.definition_extract.models.clone();
    definition.image_generation_provider = spec.definition_extract.image_generation_provider;
    definition.skills = spec
        .definition_extract
        .skills
        .iter()
        .map(|(name, source)| {
            let PortableSkillSource::Inline { content } = source;
            // `Path` is unrepresentable on the wire — the compiler's fs read
            // is unreachable by construction for materialized members.
            (
                name.clone(),
                SkillSource::Inline {
                    content: content.clone(),
                },
            )
        })
        .collect();
    for name in &spec.definition_extract.profile_names {
        // The compiler reads only the KEYS of `definition.profiles` (the
        // default spawn-profile grant roster); the binding value is never
        // resolved on this path.
        definition.profiles.insert(
            crate::ids::ProfileName::from(name.as_str()),
            ProfileBinding::RealmRef {
                realm_profile: name.clone(),
            },
        );
    }

    let context = spec
        .overlay
        .context
        .as_ref()
        .map(|envelope| {
            envelope
                .to_value()
                .map_err(|err| MaterializeDecompileError::Context {
                    detail: err.to_string(),
                })
        })
        .transpose()?;

    let system_prompt = match &spec.overlay.system_prompt {
        PortableSystemPrompt::Set { text } => DecompiledSystemPrompt::Replace(text.clone()),
        PortableSystemPrompt::Disable => DecompiledSystemPrompt::Disable,
    };

    let tool_access_policy = spec.overlay.tool_access_policy.as_ref().map(|policy| {
        // `Inherit` is decode-unrepresentable (O3); the compiler's
        // `Inherit → None` trap is unreachable here.
        match policy {
            WireResolvedToolAccessPolicy::AllowList(names) => {
                meerkat_core::ops::ToolAccessPolicy::AllowList(names.iter().cloned().collect())
            }
            WireResolvedToolAccessPolicy::DenyList(names) => {
                meerkat_core::ops::ToolAccessPolicy::DenyList(names.iter().cloned().collect())
            }
            WireResolvedToolAccessPolicy::ReadOnly => meerkat_core::ops::ToolAccessPolicy::ReadOnly,
            WireResolvedToolAccessPolicy::Constraints(constraints) => {
                meerkat_core::ops::ToolAccessPolicy::Constraints(
                    constraints
                        .iter()
                        .map(|constraint| match constraint {
                            meerkat_contracts::wire::WireToolAccessConstraint::AllowNames(
                                names,
                            ) => meerkat_core::ops::ToolAccessConstraint::AllowNames(
                                names.iter().cloned().collect(),
                            ),
                            meerkat_contracts::wire::WireToolAccessConstraint::DenyNames(names) => {
                                meerkat_core::ops::ToolAccessConstraint::DenyNames(
                                    names.iter().cloned().collect(),
                                )
                            }
                            meerkat_contracts::wire::WireToolAccessConstraint::ReadOnly => {
                                meerkat_core::ops::ToolAccessConstraint::ReadOnly
                            }
                        })
                        .collect(),
                )
            }
        }
    });

    // Rehydrate through the serde lane: the wire projection carries exactly
    // the serde-visible facts; the private generation seal cannot be minted
    // by this conversion (the factory's `UnresolvedInherit`-style backstops
    // treat the context as unsealed input). Deliberately NOT a typed
    // `TryFrom`: the core type's fields are private and its only constructor
    // is cfg-gated to the generated-authority bridge, so deserialization is
    // the SINGLE unsealed mint — a public unsealed constructor would weaken
    // that invariant more than this one-off Value round-trip costs.
    let mob_tool_authority_context = spec
        .overlay
        .mob_tool_authority_context
        .as_ref()
        .map(|wire| {
            serde_json::to_value(wire)
                .and_then(serde_json::from_value::<meerkat_core::service::MobToolAuthorityContext>)
                .map_err(|err| MaterializeDecompileError::AuthorityContext {
                    detail: err.to_string(),
                })
        })
        .transpose()?;

    Ok(DecompiledMemberBuild {
        mob_id: crate::ids::MobId::from(spec.mob_id.as_str()),
        profile_name: crate::ids::ProfileName::from(spec.profile_name.as_str()),
        agent_identity: crate::ids::AgentIdentity::from(spec.agent_identity.as_str()),
        profile,
        definition,
        context,
        labels: spec.overlay.labels.clone(),
        additional_instructions: spec.overlay.additional_instructions.clone(),
        system_prompt,
        tool_access_policy,
        web_search_override: category_overrides.web_search,
        application_tool_policy: spec.overlay.application_tool_policy.clone(),
        mob_tool_authority_context,
        auth_binding: spec
            .overlay
            .auth_binding
            .clone()
            .map(meerkat_core::AuthBindingRef::from),
        budget_limits: spec.overlay.budget_limits.clone(),
        requester_resolved_policy: spec.overlay.tool_access_policy.clone(),
    })
}

// ---------------------------------------------------------------------------
// Preflight observation assembly (DEC-P3H-8) — pure shell-read facts
// ---------------------------------------------------------------------------

/// Shell-read preflight facts plus the first offending concrete detail per
/// fact (the machine owns the verdict kind; the shell owns the reason
/// string).
pub struct MaterializePreflightObservations {
    pub model_resolvable: bool,
    pub binding_resolvable: bool,
    pub env_keys_present: bool,
    pub stdio_commands_present: bool,
    pub engine_protocol_supported: bool,
    pub durable_sessions_required: bool,
    pub realm_backend_persistent: bool,
    pub memory_required: bool,
    pub memory_capability: bool,
    pub first_missing_env_key: Option<String>,
    pub first_missing_stdio_server: Option<String>,
}

fn stdio_command_discoverable(command: &str) -> bool {
    let path = std::path::Path::new(command);
    if path.is_absolute() || command.contains(std::path::MAIN_SEPARATOR) {
        return path.is_file();
    }
    let Some(search) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&search).any(|dir| dir.join(command).is_file())
}

/// The identity the Tier-2 preflight checks for a resumed member, and the
/// durable identity it resumes from.
///
/// The identity is the resume merge's (the one the member build seats). The
/// durable identity goes to the probe with it, so a resume that switches
/// provider keeps the durable credential account in the preflight exactly as
/// it does in the build.
fn resumed_preflight_identity(
    candidate: meerkat_core::SessionLlmIdentity,
    metadata: &meerkat_core::session::SessionMetadata,
    resume_overrides: &[meerkat_contracts::wire::WireMobResumeOverrideField],
) -> (
    meerkat_core::SessionLlmIdentity,
    meerkat_core::SessionLlmIdentity,
) {
    let mut mask = meerkat_core::service::ResumeOverrideMask::default();
    for field in resume_overrides {
        match field {
            meerkat_contracts::wire::WireMobResumeOverrideField::Model => {
                mask.model = true;
            }
            meerkat_contracts::wire::WireMobResumeOverrideField::Provider => {
                mask.provider = true;
            }
            meerkat_contracts::wire::WireMobResumeOverrideField::ProviderParams => {
                mask.provider_params = true;
            }
            meerkat_contracts::wire::WireMobResumeOverrideField::ReasoningEffort => {
                mask.reasoning_effort = true;
            }
        }
    }
    (
        crate::build::effective_resumed_session_llm_identity(candidate, metadata, mask),
        metadata.llm_identity(),
    )
}

/// Assemble the tier-2 preflight observations. Every field is an observed
/// host fact, never a pre-decision (A11/RMAT read discipline); the generated
/// `ResolveMaterializePreflight` arms compose the verdict.
pub async fn assemble_preflight_observations(
    spec: &PortableMemberSpec,
    launch: &MaterializeLaunchMode,
    protocol_version: meerkat_contracts::wire::supervisor_bridge::BridgeProtocolVersion,
    substrate: &HostMemberSubstrate,
    capability_facts: HostCapabilityFacts,
) -> Result<MaterializePreflightObservations, ProviderPresenceProbeError> {
    let candidate_identity = meerkat_core::SessionLlmIdentity {
        model: spec.profile.model.clone(),
        provider: spec.profile.provider,
        self_hosted_server_id: spec.profile.self_hosted_server_id.clone(),
        provider_params: spec.profile.provider_params.clone().map(Into::into),
        auth_binding: spec
            .overlay
            .auth_binding
            .clone()
            .map(meerkat_core::AuthBindingRef::from),
    };
    let identity = match launch {
        MaterializeLaunchMode::Fresh {} => Some((candidate_identity, None)),
        MaterializeLaunchMode::Resume { session_id, .. } => match SessionId::parse(session_id) {
            Err(_) => {
                // The materializer owns the stable typed invalid-id reply.
                // No identity can be authoritatively derived before that.
                None
            }
            Ok(session_id) => match substrate
                .session_service
                .load_persisted_session_metadata(&session_id)
                .await
                .map_err(|error| ProviderPresenceProbeError::PreflightInput {
                    detail: format!(
                        "resume session '{session_id}' metadata preflight failed: {error}"
                    ),
                })? {
                Some(view) => {
                    let metadata = view.session_metadata.ok_or_else(|| {
                        ProviderPresenceProbeError::PreflightInput {
                            detail: format!(
                                "resume session '{session_id}' has no durable session metadata"
                            ),
                        }
                    })?;
                    let (identity, durable) = resumed_preflight_identity(
                        candidate_identity,
                        &metadata,
                        &spec.profile.resume_overrides,
                    );
                    Some((identity, Some(durable)))
                }
                // Let the materializer return ResumeSessionNotFound through
                // its existing typed launch seam; do not probe credentials
                // for a build that cannot occur.
                None => None,
            },
        },
    };
    let preferred_realm = meerkat_core::mob_realm_id(&spec.mob_id).map_err(|error| {
        ProviderPresenceProbeError::PreflightInput {
            detail: format!("invalid mob identity '{}': {error}", spec.mob_id),
        }
    })?;
    let auth_lease_handle = substrate.runtime_adapter.generated_auth_lease_handle();
    let (model_resolvable, binding_resolvable) = match identity {
        Some((identity, resume_prior)) => match substrate
            .preflight_probe
            .preflight_llm_identity(
                &identity,
                resume_prior.as_ref(),
                &spec.definition_extract.models,
                Some(&preferred_realm),
                &auth_lease_handle,
            )
            .await?
        {
            MaterializeLlmPreflightOutcome::Resolved => (true, true),
            MaterializeLlmPreflightOutcome::ModelUnresolvable => (false, true),
            MaterializeLlmPreflightOutcome::BindingUnresolvable => (true, false),
        },
        None => (true, true),
    };

    let mut first_missing_env_key = None;
    for key in &spec.required_env_keys {
        if std::env::var_os(key).is_none() {
            first_missing_env_key = Some(key.clone());
            break;
        }
    }

    let mut first_missing_stdio_server = None;
    for (server, decl) in &spec.profile.tools.mcp_servers {
        if let PortableMcpDecl::Stdio { command, .. } = decl
            && !stdio_command_discoverable(command)
        {
            first_missing_stdio_server = Some(server.clone());
            break;
        }
    }

    Ok(MaterializePreflightObservations {
        model_resolvable,
        binding_resolvable,
        env_keys_present: first_missing_env_key.is_none(),
        stdio_commands_present: first_missing_stdio_server.is_none(),
        first_missing_env_key,
        first_missing_stdio_server,
        engine_protocol_supported: protocol_version.supports_multi_host(),
        durable_sessions_required: matches!(launch, MaterializeLaunchMode::Resume { .. })
            || matches!(
                spec.overlay.continuity_intent,
                WireSpawnContinuityIntent::DurableIdentity { .. }
            ),
        realm_backend_persistent: substrate.realm_backend_persistent,
        memory_required: spec.profile.tools.memory,
        memory_capability: capability_facts.memory_store,
    })
}

// ---------------------------------------------------------------------------
// The materializer (owner-task inline, DEC-P3H-1)
// ---------------------------------------------------------------------------

/// One live materialized member runtime plus the Ed25519 keypair the
/// acceptor demux signs acks with for this identity. The keypair is the SAME
/// durable per-session key material the runtime loaded from the member
/// identity dir (DEC-P3H-3); pubkey equality is verified at build, so the
/// two can never name different identities.
#[derive(Clone)]
pub struct LiveMemberRuntime {
    pub runtime: Arc<meerkat_comms::CommsRuntime>,
    pub ack_keypair: Arc<meerkat_comms::Keypair>,
}

/// Outcome of one successful member build — the ack material plus the
/// concrete runtime handle the actor registers post-commit (DEC-P3H-7).
pub struct MaterializedBuildOutcome {
    pub session_id: SessionId,
    /// Stable residency transaction acquired before any old incarnation is
    /// quiesced and retained until the host actor durably records this build.
    pub residency_update: meerkat_runtime::meerkat_machine::MemberResidencyUpdate,
    /// Exact B+M publication transaction. The attachment remains
    /// non-admitting until the host actor commits both its durable row and
    /// residency, then consumes this lease with
    /// `commit_serving_with_residency`.
    pub(super) runtime_publication: Option<CommittedRuntimeSessionPublicationLease>,
    pub member_runtime: Arc<meerkat_comms::CommsRuntime>,
    /// Acceptor-demux ack keypair for the member identity (registry
    /// registration material, DEC-P3H-7).
    pub ack_keypair: Arc<meerkat_comms::Keypair>,
    pub member_pubkey: String,
    pub member_peer_id: String,
    pub launch_outcome: MaterializeLaunchOutcome,
    pub resolved_auth_binding: Option<WireAuthBindingRef>,
    /// First durable event seq belonging to this materialization generation.
    pub generation_start_seq: u64,
    /// The first turn of the session a `Resume` launch adopted, read from
    /// the snapshot that launch loaded. `None` on a `Fresh` launch.
    pub adopted_first_turn: Option<crate::runtime::bridge_protocol::BridgeAdoptedFirstTurn>,
}

/// Machine-admitted authority facts for one materialization attempt.
/// Keeping the tuple intact makes it harder for callers to transpose a
/// generation/fence or host/binding-generation pair.
pub struct MaterializeServingContext<'a> {
    pub generation: u64,
    pub fence_token: u64,
    pub host_id: &'a str,
    pub host_binding_generation: u64,
    pub supervisor: &'a BridgePeerIdentity,
    pub epoch: u64,
    /// The prompt-context fork a V7 `MaterializeMember` carries: the
    /// child's session records its seed and its create build the typed
    /// source.
    pub prompt_context_fork: Option<MaterializePromptContextFork<'a>>,
    /// The operator-instruction snapshot a V7 `Fresh` `MaterializeMember`
    /// carries: the session the launch mints is born with it, recorded
    /// before anything else.
    pub instruction_target: Option<meerkat_core::InstructionTargetRecord>,
}

/// The prompt-context fork a member build records: the seed the child's
/// first run delivers ([`meerkat_core::fork_notice::SESSION_FORK_SEED_KEY`]),
/// as the controller serialized it, and the fork's typed source.
pub struct MaterializePromptContextFork<'a> {
    pub seed: serde_json::Value,
    pub source: &'a meerkat_core::PromptContextForkSource,
}

pub struct RevivedMemberOutcome {
    pub member: LiveMemberRuntime,
    /// `Some` when revival repaired or rebuilt the runtime residency and the
    /// host actor must atomically publish the recovered incarnation+journal.
    pub residency_update: Option<meerkat_runtime::meerkat_machine::MemberResidencyUpdate>,
    /// Present only when revival rebuilt the runtime. An already-serving
    /// idempotent replay has no unpublished attachment to commit.
    pub(super) runtime_publication: Option<CommittedRuntimeSessionPublicationLease>,
}

/// Builds (and revives) member sessions on the daemon's substrate. One
/// instance per actor; every method runs inline on the single owner task, so
/// the internal live-runtime index needs no interior mutability.
pub struct HostMemberMaterializer {
    substrate: HostMemberSubstrate,
    disposal: MemberSessionDisposalArc,
    /// Shell capability index of materializer-owned concrete comms runtimes,
    /// keyed by member session id. Never lifecycle truth (the authority's
    /// materialized rows are); used for replay ensure and release teardown.
    live_runtimes: HashMap<SessionId, LiveMemberRuntime>,
    /// Atomically sampled upcall authority tuple for each mounted dispatcher.
    upcall_binding_stamps: HashMap<SessionId, Arc<MemberUpcallBindingStamp>>,
    /// Executor-residency sidecars (ADJ-23), shared with the disposal arc so
    /// release/dispose clears exactly the entries the materializer
    /// registered. Transport-only owner context — never lifecycle truth.
    runtime_sessions: Arc<tokio::sync::RwLock<HashMap<SessionId, Arc<RuntimeSessionState>>>>,
    /// The routes of the surface gates this materializer installed.
    surface_gate_routes: super::registration_hook::MemberSurfaceGateRoutes,
    /// Whether this host serves the work order tools of the members it
    /// builds: the host's own option, off unless it was started with it
    /// ([`Self::with_member_work_orders`]).
    member_work_orders: bool,
}

const fn member_runtime_is_healthy(
    materializer_runtime: bool,
    executor_resident: bool,
    machine_serving: bool,
    service_live: bool,
) -> bool {
    materializer_runtime && executor_resident && machine_serving && service_live
}

/// Refuse the member of `spec` where the spec gives it the work order tools
/// and the host does not serve them (`serves` is the host's own option).
///
/// The controlling host recorded the tools for that spawn, so the member is
/// never built without them: the refusal is typed and crosses as a decompile
/// refusal does (wire cause `unsupported`, the text naming the member). It
/// is made where a member is built or revived, by the materializer that
/// holds the host's option, and not by [`decompile_portable_spec`]: a spec
/// with the tools decompiles on every host, so a host that was started
/// without the option still starts, and only that member is not revived.
fn refuse_work_orders_not_served(
    spec: &PortableMemberSpec,
    serves: bool,
) -> Result<(), MaterializeServeError> {
    if spec.overlay.work_orders && !serves {
        return Err(MaterializeServeError::Decompile(
            MaterializeDecompileError::WorkOrdersNotServed {
                agent_identity: spec.agent_identity.clone(),
            },
        ));
    }
    Ok(())
}

impl HostMemberMaterializer {
    pub fn new(substrate: HostMemberSubstrate) -> Self {
        let runtime_sessions = Arc::new(tokio::sync::RwLock::new(HashMap::new()));
        let disposal = MemberSessionDisposalArc::with_runtime_sessions(
            Arc::clone(&substrate.session_service),
            Some(Arc::clone(&substrate.runtime_adapter)),
            Arc::clone(&runtime_sessions),
        );
        Self {
            substrate,
            disposal,
            live_runtimes: HashMap::new(),
            upcall_binding_stamps: HashMap::new(),
            runtime_sessions,
            surface_gate_routes: Default::default(),
            member_work_orders: false,
        }
    }

    /// State whether this host serves the work order tools of the members
    /// it builds. A host that does not serve them (the default) refuses to
    /// build or revive a member whose spec gives it the tools. The host
    /// actor passes the option it states the capability on the wire with
    /// (`MobHostActorOptions::with_member_work_orders`), so the two cannot
    /// differ.
    #[must_use]
    pub(crate) fn with_member_work_orders(mut self, serves: bool) -> Self {
        self.member_work_orders = serves;
        self
    }

    /// Refuse a member whose spec gives it the work order tools on a host
    /// that does not serve them ([`refuse_work_orders_not_served`]).
    fn refuse_work_orders_not_served(
        &self,
        spec: &PortableMemberSpec,
    ) -> Result<(), MaterializeServeError> {
        refuse_work_orders_not_served(spec, self.member_work_orders)
    }

    /// Acquire B only after prior-incarnation quiescence, then re-prove that
    /// all process carriers are still vacant while B excludes actor creation.
    /// This closes the quiesce -> prepare gap without ever using a broad
    /// SessionId cleanup against a possible replacement.
    async fn acquire_vacant_materialization_boundary(
        &self,
        session_id: &SessionId,
    ) -> Result<RuntimeTurnFinalizationBoundaryLease, MaterializeServeError> {
        let boundary = RuntimeTurnFinalizationBoundaryLease::acquire(
            &self.substrate.session_service,
            session_id,
        )
        .await
        .map_err(MaterializeServeError::Build)?;
        let machine_registered = self
            .substrate
            .runtime_adapter
            .contains_session(session_id)
            .await;
        let sidecar_registered = self.runtime_sessions.read().await.contains_key(session_id);
        let actor_registered = self
            .substrate
            .session_service
            .live_session_actor_registered(session_id)
            .await
            .map_err(MaterializeServeError::SessionService)?;
        if machine_registered || sidecar_registered || actor_registered {
            return Err(MaterializeServeError::Bindings {
                detail: format!(
                    "session {session_id} acquired a replacement process carrier before exact host materialization could claim B"
                ),
            });
        }
        Ok(boundary)
    }

    /// ADJ-23 — hold a materialized session EXECUTOR-ATTACHED: the SAME
    /// residency every local session-backed member has. `RegisterSession`
    /// happened at binding preparation; this attaches the production
    /// `MobSessionRuntimeExecutor` so (a) external Message-class peer ingress
    /// classifies between turns (an idle attached session, exactly like a
    /// local member), and (b) queued `DeliverMemberInput` is executed by the
    /// runtime loop's wake. No bespoke turn runner exists on the member host.
    async fn attach_member_executor(
        &mut self,
        session_id: &SessionId,
        transaction: PreparedServiceActorTransaction,
    ) -> Result<CommittedRuntimeSessionPublicationLease, MaterializeServeError> {
        let result = transaction
            .prepare_host_runtime_publication_owned(
                Arc::clone(&self.substrate.runtime_adapter),
                Arc::clone(&self.runtime_sessions),
            )
            .await
            .map_err(|error| MaterializeServeError::ExecutorAttach {
                detail: error.to_string(),
            });
        match result {
            Ok(publication) => Ok(publication),
            Err(original) => match self.quiesce_unrecorded_session(session_id).await {
                Ok(()) => Err(original),
                Err(cleanup) => Err(MaterializeServeError::UnrecordedSessionCleanup {
                    session_id: session_id.to_string(),
                    original: original.to_string(),
                    cleanup,
                }),
            },
        }
    }

    /// Commit the controller-owned member incarnation into the local
    /// MeerkatMachine before executor attachment. Local session resources are
    /// prepared first for factory construction, but only this exact tuple is
    /// authoritative for terminal-publication fencing on a remote host.
    async fn prepare_member_runtime_placement(
        &self,
        session_id: &SessionId,
        agent_identity: &crate::ids::AgentIdentity,
        generation: u64,
        fence_token: u64,
    ) -> Result<(), MaterializeServeError> {
        let agent_runtime_id = crate::ids::AgentRuntimeId::new(
            agent_identity.clone(),
            crate::ids::Generation::new(generation),
        );
        self.substrate
            .runtime_adapter
            .prepare_runtime_placement_binding(
                session_id.clone(),
                meerkat_runtime::identifiers::LogicalRuntimeId::new(agent_runtime_id.to_string()),
                fence_token,
                generation,
            )
            .await
            .map_err(|error| MaterializeServeError::Bindings {
                detail: error.to_string(),
            })
    }

    pub fn substrate(&self) -> &HostMemberSubstrate {
        &self.substrate
    }

    /// Release every live member's participant route because this host is going
    /// away.
    ///
    /// HOST TEARDOWN ONLY. Per-session disposal deliberately does NOT release
    /// here: those paths remove and in some cases re-establish the index entry,
    /// and retiring the route there took a live member's name away from it -
    /// measured as "local member session exposes a comms runtime" failing. A
    /// disposed member's own route release belongs with whatever also settles
    /// its session claim, which is separate work.
    ///
    /// A member route outlives the actor without this. It is held by the
    /// member's comms drain, which runs in PersistentHost mode inside a detached
    /// task holding an owned `Arc`, so dropping the actor never brings the
    /// refcount to zero and `Drop` never fires. Through 0.8.23 that leak was
    /// harmless because a successor holding the same durable identity was
    /// allowed to rebind over the still-published name; the 0.8.24 one claim
    /// rule removed that arm on purpose, so an orphaned route now REFUSES its
    /// own successor - and the successor has no handle to it and nothing it can
    /// do to clear it.
    ///
    /// This is the member-axis analogue of the supervisor bridge's
    /// shutdown-time `retire_inproc_route`, which the member path never got.
    /// Retirement is generation-exact, so this can only ever remove routes this
    /// host published.
    /// Releases the NAMES only, and deliberately leaves the index intact.
    ///
    /// Clearing `live_runtimes` here was wrong: callers still read a member's
    /// comms runtime after the host stops serving (the fixtures assert "local
    /// member session exposes a comms runtime"), and taking the map turned a
    /// name release into a missing-runtime failure. The index dies with the
    /// actor anyway, so the only thing that must happen here is giving up the
    /// registry claims, which is what a successor needs.
    pub fn release_live_member_routes(&mut self) {
        for (session_id, live) in &self.live_runtimes {
            if live.runtime.retire_inproc_route() {
                tracing::debug!(
                    %session_id,
                    "released a member participant route on host teardown"
                );
            }
        }
    }

    pub fn live_runtime(&self, session_id: &SessionId) -> Option<&LiveMemberRuntime> {
        self.live_runtimes.get(session_id)
    }

    /// Refresh the private supervisor authority on an already-live member
    /// after its host binding is rebound. Returns `false` when this
    /// materializer has no live runtime for the recorded session; the durable
    /// row still carries the new endpoint and boot/replay revival will seed it.
    pub async fn refresh_live_supervisor(
        &mut self,
        recorded_session_id: &str,
        supervisor: &TrustedPeerDescriptor,
        epoch: u64,
        host_id: &str,
        host_binding_generation: u64,
    ) -> Result<bool, MaterializeServeError> {
        let session_id = SessionId::parse(recorded_session_id).map_err(|error| {
            MaterializeServeError::ResumeSessionIdInvalid {
                session_id: recorded_session_id.to_string(),
                detail: error.to_string(),
            }
        })?;
        let Some(live) = self.live_runtimes.get(&session_id).cloned() else {
            return Ok(false);
        };
        meerkat_runtime::comms_drain::authorize_supervisor_for_materialized_session(
            self.substrate.runtime_adapter.as_ref(),
            &session_id,
            live.runtime.as_ref() as &dyn CoreCommsRuntime,
            supervisor,
            epoch,
        )
        .await
        .map_err(|error| MaterializeServeError::SupervisorBind {
            detail: error.to_string(),
        })?;
        if let Some(binding_stamp) = self.upcall_binding_stamps.get(&session_id) {
            let current = binding_stamp.snapshot();
            binding_stamp.update(
                current.generation,
                current.fence_token,
                host_id,
                host_binding_generation,
                current.member_session_id,
            );
        }
        Ok(true)
    }

    /// Whether this materializer still owns a serving runtime incarnation.
    ///
    /// Health requires the materializer's exact concrete comms runtime, its
    /// executor-residency sidecar, and the runtime adapter's canonical serving
    /// witness, plus the live session-service actor that actually executes
    /// turns. The machine-local witness jointly requires an ingress-
    /// admissible lifecycle, an Active executor registration with live runtime-
    /// loop channels, and a live mob-owned drain for the exact comms runtime.
    /// Registry membership alone is insufficient because `Idle`, `Stopped`, and
    /// `Retired` registrations can survive after the executor incarnation stops
    /// serving. Likewise, a durable session snapshot without its live service
    /// actor is resumable state, not a currently serving member.
    pub async fn session_live(&self, session_id: &SessionId) -> bool {
        let Some(live) = self.live_runtimes.get(session_id) else {
            return false;
        };
        let comms_runtime: Arc<dyn CoreCommsRuntime> = live.runtime.clone();
        let sidecar = self.runtime_sessions.read().await.get(session_id).cloned();
        let machine_witness = self
            .substrate
            .runtime_adapter
            .current_executor_attachment_witness(session_id)
            .await;
        let executor_resident = sidecar.as_ref().is_some_and(|state| {
            machine_witness.as_ref().is_some_and(|witness| {
                state.witness() == witness && state.attachment_is_active(witness)
            })
        });
        let service_live = match self
            .substrate
            .session_service
            .live_session_actor_registered(session_id)
            .await
        {
            Ok(live) => live,
            Err(error) => {
                tracing::warn!(
                    %session_id,
                    error = %error,
                    "mob host: failed to read live member session-service witness"
                );
                false
            }
        };
        let machine_serving = match self
            .substrate
            .runtime_adapter
            .materialized_member_runtime_is_serving(session_id, &comms_runtime)
            .await
        {
            Ok(serving) => serving,
            Err(error) => {
                tracing::warn!(
                    %session_id,
                    error = %error,
                    "mob host: failed to read materialized member serving witness"
                );
                false
            }
        };
        member_runtime_is_healthy(true, executor_resident, machine_serving, service_live)
    }

    /// Quiesce one non-serving materializer incarnation before rebuilding the
    /// same SessionId. Runtime-stop cleanup is scheduled outside the runtime
    /// loop so unregister can join that loop; this method waits for all three
    /// old process carriers (machine registration, live service actor, and
    /// executor sidecar) to disappear before a replacement can be created.
    async fn quiesce_nonserving_incarnation(
        &mut self,
        session_id: &SessionId,
    ) -> Result<(), MaterializeServeError> {
        let deadline = tokio::time::Instant::now() + NONSERVING_CLEANUP_GRACE;
        tokio::time::timeout_at(
            deadline,
            self.quiesce_nonserving_incarnation_until(session_id, deadline),
        )
        .await
        .map_err(|_| MaterializeServeError::Bindings {
            detail: format!(
                "non-serving incarnation {session_id} did not quiesce within {}s",
                NONSERVING_CLEANUP_GRACE.as_secs()
            ),
        })?
    }

    /// Execute every exact quiescence phase under the one deadline minted at
    /// entry. Runtime unregister calls transfer their work to process-owned
    /// exact coordinators before waiting, so caller expiry drops only this
    /// observation future and never the retained cleanup authority.
    async fn quiesce_nonserving_incarnation_until(
        &mut self,
        session_id: &SessionId,
        deadline: tokio::time::Instant,
    ) -> Result<(), MaterializeServeError> {
        let old_state = self.runtime_sessions.read().await.get(session_id).cloned();
        let unregister_error = if let Some(old_state) = old_state.as_ref() {
            match self
                .substrate
                .runtime_adapter
                .unregister_executor_attachment_if_current(old_state.witness())
                .await
            {
                Ok(true) => None,
                Ok(false)
                    if self
                        .substrate
                        .runtime_adapter
                        .current_executor_attachment_witness(session_id)
                        .await
                        .is_none() =>
                {
                    None
                }
                Ok(false) => {
                    return Err(MaterializeServeError::Bindings {
                        detail: format!(
                            "non-serving incarnation {session_id} changed executor attachment before quiescence; refusing to touch the replacement"
                        ),
                    });
                }
                Err(error) => Some(error),
            }
        } else {
            let current_attachment = self
                .substrate
                .runtime_adapter
                .current_executor_attachment_witness(session_id)
                .await;
            let service_live = self
                .substrate
                .session_service
                .live_session_actor_registered(session_id)
                .await
                .map_err(MaterializeServeError::SessionService)?;
            if current_attachment.is_some() {
                return Err(MaterializeServeError::Bindings {
                    detail: format!(
                        "non-serving incarnation {session_id} has a current executor attachment without its exact host sidecar; refusing to touch a possible replacement"
                    ),
                });
            }
            let registration = self
                .substrate
                .runtime_adapter
                .current_session_registration_witness(session_id)
                .await;
            match registration {
                Some(registration) => match self
                    .substrate
                    .runtime_adapter
                    .unregister_terminal_session_registration_if_current(&registration)
                    .await
                {
                    Ok(true) => None,
                    Ok(false) => {
                        return Err(MaterializeServeError::Bindings {
                            detail: format!(
                                "non-serving incarnation {session_id} changed terminal registration before exact quiescence"
                            ),
                        });
                    }
                    // Post-stop cleanup removes the exact actor and sidecar
                    // before it marks the retained machine registration
                    // cleanup-complete. Let the bounded exact-witness loop
                    // below join that in-progress handoff instead of treating
                    // its transient admission rejection as terminal.
                    Err(
                        meerkat_runtime::RuntimeDriverError::ValidationFailed { .. }
                        | meerkat_runtime::RuntimeDriverError::UnregisterInProgress { .. }
                        | meerkat_runtime::RuntimeDriverError::RuntimeStopInProgress { .. },
                    ) => None,
                    Err(error) => Some(error),
                },
                None if service_live => {
                    return Err(MaterializeServeError::Bindings {
                        detail: format!(
                            "non-serving incarnation {session_id} has a live service actor without exact machine registration authority"
                        ),
                    });
                }
                None => None,
            }
        };

        let fallback_result = async {
            // Exact attachment unregister owns actor + sidecar cleanup. There
            // is deliberately no SessionId-only fallback: if that exact hook
            // cannot prove quiescence, a delayed broad discard could erase the
            // next incarnation after this method returns.
            tokio::time::timeout_at(deadline, async {
                loop {
                    let runtime_registered = self
                        .substrate
                        .runtime_adapter
                        .contains_session(session_id)
                        .await;
                    let service_live = self
                        .substrate
                        .session_service
                        .live_session_actor_registered(session_id)
                        .await
                        .map_err(MaterializeServeError::SessionService)?;
                    let executor_resident =
                        self.runtime_sessions.read().await.contains_key(session_id);
                    if !runtime_registered && !service_live && !executor_resident {
                        return Ok::<(), MaterializeServeError>(());
                    }
                    // A runtime-loop watcher can remove the exact actor and
                    // sidecar, then yield before publishing cleanup-complete
                    // on the retained terminal registration. Re-sample and
                    // compare-remove that exact registration once no serving
                    // attachment or surface carrier remains. A replacement
                    // has a different witness (and normally non-terminal
                    // authority), so this can never erase it.
                    if runtime_registered && !service_live && !executor_resident {
                        let current_attachment = self
                            .substrate
                            .runtime_adapter
                            .current_executor_attachment_witness(session_id)
                            .await;
                        if current_attachment.is_none()
                            && let Some(registration) = self
                                .substrate
                                .runtime_adapter
                                .current_session_registration_witness(session_id)
                                .await
                        {
                            match self
                                .substrate
                                .runtime_adapter
                                .unregister_terminal_session_registration_if_current(&registration)
                                .await
                            {
                                Ok(_)
                                | Err(
                                    meerkat_runtime::RuntimeDriverError::NotFound { .. }
                                    | meerkat_runtime::RuntimeDriverError::ValidationFailed {
                                        ..
                                    }
                                    | meerkat_runtime::RuntimeDriverError::UnregisterInProgress {
                                        ..
                                    }
                                    | meerkat_runtime::RuntimeDriverError::RuntimeStopInProgress {
                                        ..
                                    },
                                ) => {}
                                Err(error) => {
                                    return Err(MaterializeServeError::Bindings {
                                        detail: format!(
                                            "non-serving incarnation {session_id} exact terminal registration cleanup failed: {error}"
                                        ),
                                    });
                                }
                            }
                        }
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await
            .map_err(|_| MaterializeServeError::Bindings {
                detail: format!(
                    "non-serving incarnation {session_id} did not quiesce within {}s",
                    NONSERVING_CLEANUP_GRACE.as_secs()
                ),
            })??;

            self.live_runtimes.remove(session_id);
            self.upcall_binding_stamps.remove(session_id);
            Ok(())
        }
        .await;
        combine_unregister_cleanup_result(
            session_id,
            "non-serving incarnation quiescence",
            unregister_error,
            fallback_result,
        )
    }

    /// Full member-session disposal through the extracted provisioner arc
    /// (DEC-P3H-5): outer quiesce → ownership-discriminated archive →
    /// runtime unregister. The comms-runtime identity claim releases via the
    /// dropped handle's RAII.
    pub async fn dispose(
        &mut self,
        session_id: &SessionId,
    ) -> Result<MemberSessionDisposalVerdict, SessionError> {
        let verdict = self.disposal.dispose(session_id).await?;
        self.live_runtimes.remove(session_id);
        self.upcall_binding_stamps.remove(session_id);
        Ok(verdict)
    }

    /// End the work a member's session has admitted, ahead of the member's
    /// retirement (the cancels of the disposal arc, without its archive):
    /// the session stays live and registered on this host.
    pub(super) async fn cancel_admitted_work_before_retire_until(
        &self,
        session_id: &SessionId,
        deadline: std::time::Instant,
    ) -> Result<(), SessionError> {
        self.disposal
            .cancel_admitted_work_before_retire_until(session_id, deadline)
            .await
    }

    /// Runtime-retire-only disposal (non-persistent backend arm, DEC-P3H-6):
    /// runtime retire + binding release; no durable archive exists to write.
    pub async fn release_runtime_only(
        &mut self,
        session_id: &SessionId,
    ) -> Result<(), SessionError> {
        self.disposal.release_runtime_only(session_id).await?;
        self.live_runtimes.remove(session_id);
        self.upcall_binding_stamps.remove(session_id);
        Ok(())
    }

    /// Close one live session incarnation and wait for its durable event
    /// projection to consume every queued envelope before a higher
    /// materialization generation reuses the same SessionId.
    async fn quiesce_generation_cutover(
        &mut self,
        session_id: &SessionId,
        projection_witness_required: bool,
    ) -> Result<(), MaterializeServeError> {
        // Reuse the same three-carrier quiescence fence as exact replay.
        // Runtime unregister can make the old loop schedule detached cleanup;
        // rebuilding immediately after a second, uncoordinated discard would
        // let that delayed task ABA-delete the higher-generation service
        // actor. Any terminal event from the old incarnation remains part of
        // the OLD generation and is drained below before the replacement floor
        // is captured.
        self.quiesce_nonserving_incarnation(session_id).await?;

        const PROJECTION_DRAIN_GRACE: std::time::Duration = std::time::Duration::from_secs(30);
        let witnessed = tokio::time::timeout(
            PROJECTION_DRAIN_GRACE,
            self.substrate
                .session_service
                .await_event_projection_drain(session_id),
        )
        .await
        .map_err(|_| MaterializeServeError::EventFloor {
            detail: format!(
                "generation cutover event projection did not drain within {}s",
                PROJECTION_DRAIN_GRACE.as_secs()
            ),
        })?
        .map_err(|error| MaterializeServeError::EventFloor {
            detail: format!("generation cutover event projection failed: {error}"),
        })?;
        if projection_witness_required && !witnessed {
            return Err(MaterializeServeError::EventFloor {
                detail: "generation cutover lost the live projection drain witness".to_string(),
            });
        }
        Ok(())
    }

    /// Force one unsuccessfully-published incarnation inert while preserving
    /// the already-durable session document for discovery and explicit resume.
    async fn quiesce_unrecorded_session(&mut self, session_id: &SessionId) -> Result<(), String> {
        self.quiesce_nonserving_incarnation(session_id)
            .await
            .map_err(|error| {
                format!("failed to quiesce session while preserving its durable snapshot: {error}")
            })
    }

    /// Forget only the materializer-local handles after the exact retained
    /// publication transaction has quiesced (or fail-closed while attempting
    /// to quiesce) its machine attachment, service actor, and sidecar under B.
    /// This method deliberately performs no SessionId-wide lifecycle action.
    pub fn forget_runtime_after_exact_publication_abort(&mut self, session_id: &SessionId) {
        self.live_runtimes.remove(session_id);
        self.upcall_binding_stamps.remove(session_id);
    }

    /// Quiesce a superseded live incarnation while its durable row and
    /// snapshot still own recovery. Archival is forbidden until the replacing
    /// row and exact runtime residency have both committed.
    pub async fn quiesce_before_superseding_record(
        &mut self,
        session_id: &SessionId,
    ) -> Result<(), String> {
        self.quiesce_unrecorded_session(session_id).await
    }

    /// Dispose a superseded snapshot only after a different-session
    /// replacement has committed its durable row and runtime residency.
    pub async fn dispose_after_superseding_commit(
        &mut self,
        session_id: &SessionId,
    ) -> Result<(), String> {
        let first_disposal_error = self
            .dispose(session_id)
            .await
            .err()
            .map(|error| error.to_string());

        if let Err(error) = self.quiesce_nonserving_incarnation(session_id).await {
            return Err(match first_disposal_error {
                Some(disposal) => format!(
                    "initial superseded-session disposal failed ({disposal}); forced runtime quiescence also failed ({error})"
                ),
                None => format!(
                    "forced runtime quiescence failed after superseded-session disposal: {error}"
                ),
            });
        }

        if let Some(first_error) = first_disposal_error
            && let Err(retry_error) = self.dispose(session_id).await
        {
            return Err(format!(
                "initial superseded-session disposal failed ({first_error}); runtime quiesced, but archive retry failed ({retry_error})"
            ));
        }
        Ok(())
    }

    async fn preserve_snapshot_after_revival_failure(
        &mut self,
        session_id: &SessionId,
        original: MaterializeServeError,
    ) -> MaterializeServeError {
        match self.quiesce_unrecorded_session(session_id).await {
            Ok(()) => original,
            Err(cleanup) => MaterializeServeError::UnrecordedSessionCleanup {
                session_id: session_id.to_string(),
                original: original.to_string(),
                cleanup,
            },
        }
    }

    /// Roll a pre-actor materialization back while still holding B.
    ///
    /// Keeping B here is safe only while no actor witness is published: a
    /// concurrent raw unregister's surface cleanup
    /// (`MobPreparedSessionActorCleanupHandle`) then returns without taking
    /// B, so it never waits on the B this rollback holds while the rollback
    /// waits for that saga's live lifecycle lease (#1814). Actor-owning
    /// cleanups release B before they roll back
    /// (`PreparedServiceActorTransaction`).
    async fn rollback_prepared_session_after_failure(
        &self,
        prepared: &mut meerkat_runtime::PreparedSessionMaterialization,
        actor_witness_slot: &meerkat_session::LiveSessionActorWitnessSlot,
        original: MaterializeServeError,
    ) -> MaterializeServeError {
        debug_assert_no_published_actor(actor_witness_slot);
        let session_id = prepared.session_id().clone();
        if let Some(refusal) =
            published_actor_rollback_refusal(&session_id, actor_witness_slot, &original)
        {
            return refusal;
        }
        let rollback_result = prepared
            .rollback_now_under_turn_finalization_boundary()
            .await;
        combine_prepared_session_unregister_result(
            &session_id,
            original,
            rollback_result.map(|_| ()),
        )
    }

    /// Build one member session from the admitted payload facts (§4.3).
    /// Machine admission + preflight have ALREADY run; this is shell effect
    /// work between preflight-admit and `RecordMaterializedMember`.
    pub async fn materialize(
        &mut self,
        spec: &PortableMemberSpec,
        launch: &MaterializeLaunchMode,
        context: MaterializeServingContext<'_>,
    ) -> Result<MaterializedBuildOutcome, MaterializeServeError> {
        let MaterializeServingContext {
            generation,
            fence_token,
            host_id,
            host_binding_generation,
            supervisor,
            epoch,
            prompt_context_fork,
            instruction_target,
        } = context;
        let decompiled = decompile_portable_spec(spec)?;
        // Before anything is built: a spec that gives the work order tools
        // is built only on a host that serves them.
        self.refuse_work_orders_not_served(spec)?;
        // The carrier of the session a Fresh launch mints.
        let mut born_session = None;
        // Step 2 — session id + launch resolution (the provisioner template).
        let (
            session_id,
            resumed_session,
            resume_materialization,
            resume_authority,
            resume_preparation,
            resume_from_role,
            launch_outcome,
            generation_start_seq,
            residency_update,
            mut materialization_boundary,
        ) = match launch {
            MaterializeLaunchMode::Fresh {} => {
                let id = SessionId::new();
                // The launch mints its session on a carrier of this id. A
                // build on a carrier takes its preloaded skills as a build
                // on every stock surface does: a skill this host cannot
                // resolve is left out and reported, where a build on no
                // session would fail the launch. The member's
                // operator-instruction snapshot, when the materialize
                // carried one, is recorded on the carrier before anything
                // else, so a refusal leaves no effect.
                born_session = Some(born_session_carrier(&id, instruction_target)?);
                let boundary = self.acquire_vacant_materialization_boundary(&id).await?;
                let residency_update = self
                    .substrate
                    .runtime_adapter
                    .begin_member_residency_update(id.clone())
                    .await;
                (
                    id,
                    None,
                    None,
                    None,
                    None,
                    None,
                    MaterializeLaunchOutcome::Fresh,
                    1,
                    residency_update,
                    Some(boundary),
                )
            }
            MaterializeLaunchMode::Resume {
                session_id,
                resume_from_role,
            } => {
                // A resumed session is recorded by delivery, never seeded:
                // the decode refused a snapshot on a Resume launch.
                if instruction_target.is_some() {
                    return Err(MaterializeServeError::Bindings {
                        detail: "an operator-instruction snapshot at birth rides only a Fresh \
                                 launch"
                            .to_string(),
                    });
                }
                let id = SessionId::parse(session_id).map_err(|err| {
                    MaterializeServeError::ResumeSessionIdInvalid {
                        session_id: session_id.clone(),
                        detail: err.to_string(),
                    }
                })?;
                // Acquire the stable residency slot BEFORE quiescing the old
                // runtime. A delayed G1 effect either completes before this
                // point or observes the final G2/vacant state afterward; it
                // can never validate G1 and then mutate the replacement.
                let residency_update = self
                    .substrate
                    .runtime_adapter
                    .begin_member_residency_update(id.clone())
                    .await;
                // Higher-generation same-session Resume is a real cutover,
                // never an in-place live rebind. Quiesce every old producer,
                // await the durable projection drain, then capture the floor
                // and rebuild from the persisted snapshot. Exact-tuple replay
                // is answered by the actor before entering this materializer.
                // The materializer-owned runtime map is the local live-owner
                // fact. Check it first so no richer durable/live authority read
                // is needed while the old turn is intentionally parked. A
                // known live runtime must proceed directly to machine-
                // authorized quiescence so unregister can interrupt that turn.
                let was_live = if self.live_runtimes.contains_key(&id) {
                    true
                } else {
                    self.substrate
                        .session_service
                        .live_session_actor_registered(&id)
                        .await
                        .map_err(MaterializeServeError::SessionService)?
                };
                self.quiesce_generation_cutover(&id, was_live).await?;
                let boundary = self.acquire_vacant_materialization_boundary(&id).await?;
                let log = self.substrate.durable_event_log.as_ref().ok_or_else(|| {
                    MaterializeServeError::EventFloor {
                        detail: "resume requires a durable event projection".to_string(),
                    }
                })?;
                let latest_seq = log.latest_seq(&id).await.map_err(|error| {
                    MaterializeServeError::EventFloor {
                        detail: error.to_string(),
                    }
                })?;
                let generation_start_seq = generation_start_seq_after(latest_seq)?;
                // The materialization boundary holds the session's turn
                // boundary, so the verdict's convergence does not wait for it.
                match self
                    .substrate
                    .session_service
                    .materialize_session_resume_verdict_under_runtime_turn_boundary(&id)
                    .await?
                {
                    crate::runtime::SessionResumeVerdict::ResumeAuthorized {
                        authority,
                        materialization,
                        session,
                        preparation,
                        ..
                    } => {
                        if !preparation.matches_authority(&authority) {
                            return Err(MaterializeServeError::Bindings {
                                detail: format!(
                                    "resume preparation receipt for '{id}' was not issued for its carried authority"
                                ),
                            });
                        }
                        (
                            id,
                            Some(*session),
                            Some(materialization),
                            Some(authority),
                            Some(preparation),
                            resume_from_role.as_deref().map(ProfileName::from),
                            MaterializeLaunchOutcome::ResumedFromSnapshot,
                            generation_start_seq,
                            residency_update,
                            Some(boundary),
                        )
                    }
                    crate::runtime::SessionResumeVerdict::Rejected(rejection) => {
                        return Err(MaterializeServeError::ResumeRejected(rejection));
                    }
                }
            }
        };

        // The first turn of the adopted session, read from the snapshot this
        // Resume launch loaded, before the build consumes it. Every Resume
        // build records it; the ack reports it only when asked.
        let adopted_first_turn = resumed_session.as_ref().map(|session| {
            crate::runtime::bridge_protocol::BridgeAdoptedFirstTurn::from(
                crate::runtime::handle::AdoptedFirstTurn::of(session),
            )
        });
        let mut config = self
            .compile_member_config(
                &decompiled,
                &session_id,
                resumed_session,
                resume_from_role.as_ref(),
            )
            .await?;

        // Step 2 tail — runtime bindings for the (possibly pre-created) id.
        let mut prepared = self
            .substrate
            .runtime_adapter
            .prepare_local_session_materialization(session_id.clone())
            .await
            .map_err(|err| MaterializeServeError::Bindings {
                detail: err.to_string(),
            })?;
        let actor_witness_slot = meerkat_session::LiveSessionActorWitnessSlot::default();
        if let Err(error) =
            crate::runtime::provisioner::install_prepared_mob_session_executor_handles(
                Arc::clone(&self.substrate.session_service),
                Arc::clone(&self.substrate.runtime_adapter),
                &prepared,
                actor_witness_slot.clone(),
            )
            .await
        {
            // Pre-actor: keeping B is safe (see
            // `rollback_prepared_session_after_failure`).
            debug_assert_no_published_actor(&actor_witness_slot);
            let refusal = published_actor_rollback_refusal(
                &session_id,
                &actor_witness_slot,
                format_args!("failed to install prepared session handles: {error}"),
            );
            if let Some(refusal) = refusal {
                return Err(refusal);
            }
            let rollback_error = prepared
                .rollback_now_under_turn_finalization_boundary()
                .await
                .err();
            return Err(MaterializeServeError::Bindings {
                detail: rollback_error.map_or_else(
                    || format!("failed to install prepared session handles: {error}"),
                    |rollback| {
                        format!(
                            "failed to install prepared session handles: {error}; exact rollback failed: {rollback}"
                        )
                    },
                ),
            });
        }
        let bindings = prepared.bindings_clone();
        let claim_handle = Arc::clone(bindings.session_claim_handle());

        // Step 3 — member comms runtime (DEC-P3H-3): durable per-session
        // keypair under the daemon identity root ⇒ pubkey stable across
        // restart revival (A20).
        let live = self
            .build_member_comms_runtime(&config, &session_id, claim_handle)
            .await;
        let live = match live {
            Ok(live) => live,
            Err(error) => {
                return Err(self
                    .rollback_prepared_session_after_failure(
                        &mut prepared,
                        &actor_witness_slot,
                        error,
                    )
                    .await);
            }
        };
        let member_runtime = Arc::clone(&live.runtime);

        // The host-seeded supervisor bind below publishes a trust edge into
        // this runtime, and the runtime validates that write against ITS
        // installed generated trust owner (fail-closed). Install the
        // session's generated peer-comms authority NOW — the factory's own
        // install at create_session re-installs the same generated owner
        // idempotently.
        if let Err(detail) = bindings.install_peer_comms_on(member_runtime.as_ref()) {
            let original = MaterializeServeError::Comms { detail };
            return Err(self
                .rollback_prepared_session_after_failure(
                    &mut prepared,
                    &actor_witness_slot,
                    original,
                )
                .await);
        }
        config.runtime_build_mode =
            meerkat_core::runtime_epoch::RuntimeBuildMode::SessionOwned(bindings);

        if let Some(expected) = resume_authority.as_ref() {
            let revalidation_error =
                match revalidate_session_resume_authority_after_machine_prepare(
                    &self.substrate.session_service,
                    &session_id,
                    expected,
                    &prepared,
                )
                .await
                {
                    Ok(Ok(())) => None,
                    Ok(Err(rejection)) => Some(MaterializeServeError::ResumeRejected(rejection)),
                    Err(error) => Some(MaterializeServeError::SessionService(error)),
                };
            if let Some(original) = revalidation_error {
                return Err(self
                    .rollback_prepared_session_after_failure(
                        &mut prepared,
                        &actor_witness_slot,
                        original,
                    )
                    .await);
            }
        }

        // Consume the preparation receipt immediately after the exact
        // machine-owned lifecycle transition. The supervisor bind below is
        // a separate durable authority mutation and must not occur inside
        // the lifecycle-only observation bracket carried by this receipt.
        let route = match (resume_materialization, resume_preparation) {
            (None, None) => {
                crate::runtime::session_service::SessionActorMaterializationRoute::Fresh
            }
            (Some(crate::runtime::SessionResumeMaterialization::Active), Some(preparation)) => {
                crate::runtime::session_service::SessionActorMaterializationRoute::Resume {
                    preparation,
                }
            }
            (Some(crate::runtime::SessionResumeMaterialization::Revivable), Some(preparation)) => {
                let authorization = match prepared.archived_resume_authorization() {
                    Ok(authorization) => authorization,
                    Err(error) => {
                        return Err(self
                            .rollback_prepared_session_after_failure(
                                &mut prepared,
                                &actor_witness_slot,
                                MaterializeServeError::Bindings {
                                    detail: format!(
                                        "failed to mint archived-resume authority for '{session_id}': {error}"
                                    ),
                                },
                            )
                            .await);
                    }
                };
                crate::runtime::session_service::SessionActorMaterializationRoute::Revivable {
                    authorization,
                    preparation,
                }
            }
            _ => {
                return Err(MaterializeServeError::Bindings {
                    detail: format!(
                        "materialization for session {session_id} lost its typed resume preparation receipt"
                    ),
                });
            }
        };
        let route = match route
            .advance_resume_preparation_after_machine_prepare(&prepared)
            .await
        {
            Ok(route) => route,
            Err(error) => {
                return Err(self
                    .rollback_prepared_session_after_failure(
                        &mut prepared,
                        &actor_witness_slot,
                        MaterializeServeError::SessionService(error),
                    )
                    .await);
            }
        };

        // Resolve the host-adjudicated supervisor descriptor now, but defer
        // its durable machine bind until actor creation consumes the resume
        // receipt below. No BindMember round trip ever happens.
        let supervisor_desc = supervisor.clone().into_trusted_peer_descriptor();
        self.mount_member_operator_tools(
            &mut config,
            &decompiled,
            &session_id,
            generation,
            fence_token,
            host_id,
            host_binding_generation,
            &supervisor_desc,
            &member_runtime,
            spec.overlay.work_orders,
        );

        // Inject the pre-built runtime through the type-erasure seam; the
        // factory verifies the comms name and skips config-mode construction.
        config.session_comms_runtime_override = Some(
            meerkat::encode_session_comms_runtime_override_for_service(Arc::clone(&member_runtime)),
        );

        // Step 5 — create. Kickoff arrives later via DeliverMemberInput
        // (§15.3): Defer + Discard are pinned by `to_create_session_request`.
        let mut req = crate::build::to_create_session_request(
            &config,
            meerkat_core::types::ContentInput::Text(String::new()),
        );
        if let Some(fork) = prompt_context_fork {
            // A fork child's create request always carries a build; a seed
            // with nowhere to go is an error, never a silent drop.
            let Some(build) = req.build.as_mut() else {
                return Err(MaterializeServeError::Bindings {
                    detail: format!(
                        "the create request of fork child session {session_id} has no build \
                         to record its fork seed on"
                    ),
                });
            };
            build.prompt_context_fork_source = Some(fork.source.clone());
            build.initial_metadata_entries.insert(
                meerkat_core::fork_notice::SESSION_FORK_SEED_KEY.to_string(),
                fork.seed,
            );
        }
        if let Some(carrier) = born_session {
            // The build mints the session on this carrier: the pre-assigned
            // id, and the member's operator-instruction snapshot when the
            // materialize carried one.
            let Some(build) = req.build.as_mut() else {
                return Err(MaterializeServeError::Bindings {
                    detail: format!(
                        "the create request of member session {session_id} has no build to \
                         mint its session on"
                    ),
                });
            };
            build.resume_session = Some(carrier);
            build.resume_session_intent = meerkat_core::SessionBuildIntent::Mint;
        }
        let boundary = materialization_boundary.take().ok_or_else(|| {
            MaterializeServeError::Bindings {
                detail: format!(
                    "materialization for session {session_id} lost its exact service boundary before actor creation"
                ),
            }
        })?;
        let actor_transaction = PreparedServiceActorTransaction::new(
            session_id.clone(),
            Arc::clone(&self.substrate.session_service),
            prepared,
            boundary,
            actor_witness_slot,
        )
        .map_err(MaterializeServeError::Build)?;
        let (created, actor_transaction) = actor_transaction
            .create_owned_with_route(
                req,
                route,
                self.substrate
                    .member_runtime_registration_hook
                    .as_ref()
                    .map(|hook| {
                        (
                            Arc::clone(&self.substrate.runtime_adapter),
                            Arc::clone(hook),
                            self.surface_gate_routes.clone(),
                        )
                    }),
                // A host materializes a placed member without the mob's
                // durable resume gate: the mob binds it on its own
                // provisions only.
                None,
                None,
                None,
            )
            .await
            .map_err(|error| classify_materialize_create_error(error, spec))?;
        if created.session_id != session_id {
            let original = MaterializeServeError::IdentityMismatch {
                expected: session_id.to_string(),
                created: created.session_id.to_string(),
            };
            drop(config);
            drop(member_runtime);
            drop(live);
            if let Err(cleanup) = actor_transaction.abort().await {
                return Err(MaterializeServeError::UnrecordedSessionCleanup {
                    session_id: session_id.to_string(),
                    original: original.to_string(),
                    cleanup: format!(
                        "exact actor/materialization transaction cleanup failed: {cleanup}"
                    ),
                });
            }
            return Err(original);
        }

        // The actor has now consumed the lifecycle-only resume receipt. Bind
        // supervisor authority only after that exact observation bracket is
        // closed, while Prepared+B and the actor transaction still own
        // synchronous rollback for every failure.
        if let Err(error) = meerkat_runtime::comms_drain::bind_supervisor_for_materialized_session(
            self.substrate.runtime_adapter.as_ref(),
            &session_id,
            member_runtime.as_ref() as &dyn CoreCommsRuntime,
            &supervisor_desc,
            epoch,
        )
        .await
        {
            let original = MaterializeServeError::SupervisorBind {
                detail: error.to_string(),
            };
            drop(config);
            drop(member_runtime);
            drop(live);
            if let Err(cleanup) = actor_transaction.abort().await {
                return Err(MaterializeServeError::UnrecordedSessionCleanup {
                    session_id: session_id.to_string(),
                    original: original.to_string(),
                    cleanup: format!(
                        "exact actor/materialization transaction cleanup failed: {cleanup}"
                    ),
                });
            }
            return Err(original);
        }

        // Keep Prepared+B as the single volatile-cleanup owner while every
        // fallible placement, drain, and auth read completes. The durable
        // session document is not compensation-owned. Executor attachment is
        // deliberately the final build operation; it returns a retained B+M
        // publication lease instead of exposing a serving runtime early.
        let pre_attach = async {
            self.prepare_member_runtime_placement(
                &session_id,
                &decompiled.agent_identity,
                generation,
                fence_token,
            )
            .await?;
            self.substrate
                .runtime_adapter
                .maybe_spawn_mob_comms_drain(
                    &session_id,
                    Arc::clone(&member_runtime) as Arc<dyn CoreCommsRuntime>,
                    meerkat_runtime::meerkat_machine::dsl::MobId::from(spec.mob_id.clone()),
                )
                .await
                .map_err(|error| MaterializeServeError::Comms {
                    detail: format!("member peer-ingress drain spawn failed: {error}"),
                })?;

            // Step 6 — ack material. `Some(ref)` iff a configured
            // lease-bearing binding resolved, else `None` (env_default).
            self.read_resolved_auth_binding(&session_id).await
        }
        .await;
        let resolved_auth_binding = match pre_attach {
            Ok(resolved) => resolved,
            Err(original) => {
                if let Err(cleanup) = actor_transaction.abort().await {
                    return Err(MaterializeServeError::UnrecordedSessionCleanup {
                        session_id: session_id.to_string(),
                        original: original.to_string(),
                        cleanup: format!(
                            "exact actor/materialization transaction cleanup failed: {cleanup}"
                        ),
                    });
                }
                return Err(original);
            }
        };
        let runtime_publication = match self
            .attach_member_executor(&session_id, actor_transaction)
            .await
        {
            Ok(publication) => publication,
            Err(original) => return Err(original),
        };
        let member_pubkey = member_runtime.public_key().to_pubkey_string();
        let member_peer_id = member_runtime.public_key().to_peer_id().as_str();
        let ack_keypair = Arc::clone(&live.ack_keypair);
        self.live_runtimes.insert(session_id.clone(), live);

        Ok(MaterializedBuildOutcome {
            session_id,
            residency_update,
            runtime_publication: Some(runtime_publication),
            member_runtime,
            ack_keypair,
            member_pubkey,
            member_peer_id,
            launch_outcome,
            resolved_auth_binding,
            generation_start_seq,
            adopted_first_turn,
        })
    }

    /// Ensure a replayed/recovered member is actually alive (ADJ-9): when the
    /// recorded session is dead and a substrate exists, recompose it from the
    /// durable spec row, then let the caller ack the RECORDED response
    /// verbatim. Boot revival (A20) rides the same path with the recovered
    /// binding facts — zero bridge traffic.
    #[allow(clippy::too_many_arguments)] // one exact persisted incarnation's revival facts
    pub async fn revive_from_row(
        &mut self,
        spec: &PortableMemberSpec,
        recorded_session_id: &str,
        recorded_member_pubkey: &str,
        generation: u64,
        fence_token: u64,
        host_id: &str,
        host_binding_generation: u64,
        supervisor: &TrustedPeerDescriptor,
        epoch: u64,
    ) -> Result<RevivedMemberOutcome, MaterializeServeError> {
        let decompiled = decompile_portable_spec(spec)?;
        self.revive_decompiled_from_row(
            spec,
            decompiled,
            recorded_session_id,
            recorded_member_pubkey,
            generation,
            fence_token,
            host_id,
            host_binding_generation,
            supervisor,
            epoch,
        )
        .await
    }

    /// Boot-revival variant whose durable spec was fully decompiled before
    /// the host descriptor/registry publication boundary. This prevents a
    /// deterministic durable-row conversion error from being discovered only
    /// after the daemon has become public.
    #[allow(clippy::too_many_arguments)] // one exact persisted incarnation's revival facts
    pub async fn revive_prepared_from_row(
        &mut self,
        spec: &PortableMemberSpec,
        decompiled: DecompiledMemberBuild,
        recorded_session_id: &str,
        recorded_member_pubkey: &str,
        generation: u64,
        fence_token: u64,
        host_id: &str,
        host_binding_generation: u64,
        supervisor: &TrustedPeerDescriptor,
        epoch: u64,
    ) -> Result<RevivedMemberOutcome, MaterializeServeError> {
        self.revive_decompiled_from_row(
            spec,
            decompiled,
            recorded_session_id,
            recorded_member_pubkey,
            generation,
            fence_token,
            host_id,
            host_binding_generation,
            supervisor,
            epoch,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)] // one exact persisted incarnation's revival facts
    async fn revive_decompiled_from_row(
        &mut self,
        spec: &PortableMemberSpec,
        decompiled: DecompiledMemberBuild,
        recorded_session_id: &str,
        recorded_member_pubkey: &str,
        generation: u64,
        fence_token: u64,
        host_id: &str,
        host_binding_generation: u64,
        supervisor: &TrustedPeerDescriptor,
        epoch: u64,
    ) -> Result<RevivedMemberOutcome, MaterializeServeError> {
        // A retained spec that gives the work order tools is revived only
        // on a host that serves them, as it is built only there.
        self.refuse_work_orders_not_served(spec)?;
        let session_id = SessionId::parse(recorded_session_id).map_err(|err| {
            MaterializeServeError::ResumeSessionIdInvalid {
                session_id: recorded_session_id.to_string(),
                detail: err.to_string(),
            }
        })?;
        if self.session_live(&session_id).await {
            // Already serving under this materializer — idempotent. Reuse the
            // same canonical witness as HostStatus/replay admission so a
            // stopped, draining, or task-dead incarnation can never bypass the
            // repair path merely because its service actor or handles remain.
            if let Some(live) = self.live_runtimes.get(&session_id) {
                if let Some(stamp) = self.upcall_binding_stamps.get(&session_id) {
                    stamp.update(
                        generation,
                        fence_token,
                        host_id,
                        host_binding_generation,
                        session_id.to_string(),
                    );
                }
                let expected =
                    meerkat_contracts::wire::supervisor_bridge::BridgeMemberIncarnation {
                        mob_id: spec.mob_id.clone(),
                        agent_identity: spec.agent_identity.clone(),
                        host_id: host_id.to_string(),
                        binding_generation: host_binding_generation,
                        member_session_id: session_id.to_string(),
                        generation,
                        fence_token,
                    };
                if self
                    .substrate
                    .runtime_adapter
                    .member_incarnation(&session_id)
                    .as_ref()
                    == Some(&expected)
                {
                    return Ok(RevivedMemberOutcome {
                        member: live.clone(),
                        residency_update: None,
                        runtime_publication: None,
                    });
                }
                // A residency repair cannot safely publish from this sampled
                // live state: between the sample and the actor's later commit,
                // attachment A could be replaced by B. Rebuild through the
                // quiesce -> B -> pending exact attachment transaction below
                // so the repair carries a non-clone A/B witness all the way to
                // publication instead of binding A's incarnation to B's M.
            }
        }
        if let Ok(
            state @ (meerkat_runtime::RuntimeState::Retired
            | meerkat_runtime::RuntimeState::Destroyed),
        ) = self
            .substrate
            .runtime_adapter
            .runtime_state(&session_id)
            .await
        {
            return Err(MaterializeServeError::ResumeSessionNonRecoverable {
                session_id: recorded_session_id.to_string(),
                state: state.to_string(),
            });
        }
        // A dead SERVICE session can leave this materializer's runtime
        // residue alive: the machine session registration (executor-attached,
        // so a fresh create's LLM hydration would be guard-rejected), the
        // runtime loop, the comms drain, and the session-identity claim (a
        // second runtime for the same session id fails typed "session
        // identity already active"). Recomposition needs the SAME clean slate
        // a daemon restart produces: unregister the machine session (tearing
        // down its loop + drain and releasing the identity claim through the
        // dropped runtime's RAII) and drop this materializer's handles —
        // never a runtime RETIRE, whose terminal phase would fail-close the
        // rebuild's hydration. Durable session data is untouched, and the
        // durable per-session keypair file keeps the member pubkey stable
        // across the rebuild (A20).
        // The canonical serving witness above already failed. Quiesce
        // unconditionally: even if adapter registration and the executor
        // sidecar disappeared just before a lingering service actor, that
        // third carrier must be discarded before same-SessionId rebuild. A
        // preflight residue predicate would create an ABA window between its
        // last observation and `create_session`.
        let residency_update = self
            .substrate
            .runtime_adapter
            .begin_member_residency_update(session_id.clone())
            .await;
        self.quiesce_nonserving_incarnation(&session_id).await?;
        let mut materialization_boundary = Some(
            self.acquire_vacant_materialization_boundary(&session_id)
                .await?,
        );
        // Read the recovery snapshot only after the prior incarnation is
        // quiescent and B excludes same-SessionId actor replacement. Reading
        // earlier can capture a snapshot while the old actor is still
        // committing its final turn, then recreate from stale durable state.
        // B is the session's turn boundary, so the verdict's convergence does
        // not wait for it.
        let authorized = self
            .substrate
            .session_service
            .materialize_session_resume_verdict_under_runtime_turn_boundary(&session_id)
            .await?
            .into_authorized()
            .map_err(MaterializeServeError::ResumeRejected)?;
        let crate::runtime::AuthorizedSessionResume {
            authority: resume_authority,
            materialization: resume_materialization,
            session,
            preparation: resume_preparation,
            ..
        } = authorized;
        if !resume_preparation.matches_authority(&resume_authority) {
            return Err(MaterializeServeError::Bindings {
                detail: format!(
                    "resume preparation receipt for '{session_id}' was not issued for its carried authority"
                ),
            });
        }
        let session = match resume_materialization {
            crate::runtime::SessionResumeMaterialization::Active => *session,
            crate::runtime::SessionResumeMaterialization::Revivable => {
                let session = *session;
                if !session
                    .lifecycle_terminal()
                    .is_some_and(meerkat_core::SessionLifecycleTerminal::is_archived)
                {
                    // A non-archived Revivable shape is the store-owned
                    // witness for a Retired runtime whose document never
                    // reached archive. It may be resumed by a NEW generation,
                    // but replaying this recorded row is the same terminal
                    // incarnation and must not reinterpret retirement as a
                    // transient liveness failure after registry cleanup.
                    return Err(MaterializeServeError::ResumeSessionNonRecoverable {
                        session_id: recorded_session_id.to_string(),
                        state: meerkat_runtime::RuntimeState::Retired.to_string(),
                    });
                }
                session
            }
        };

        let mut config = self
            .compile_member_config(&decompiled, &session_id, Some(session), None)
            .await?;
        let mut prepared = match self
            .substrate
            .runtime_adapter
            .prepare_local_session_materialization(session_id.clone())
            .await
        {
            Ok(prepared) => prepared,
            Err(error) => {
                let original = MaterializeServeError::Bindings {
                    detail: error.to_string(),
                };
                drop(materialization_boundary.take());
                return Err(self
                    .preserve_snapshot_after_revival_failure(&session_id, original)
                    .await);
            }
        };
        let actor_witness_slot = meerkat_session::LiveSessionActorWitnessSlot::default();
        if let Err(error) =
            crate::runtime::provisioner::install_prepared_mob_session_executor_handles(
                Arc::clone(&self.substrate.session_service),
                Arc::clone(&self.substrate.runtime_adapter),
                &prepared,
                actor_witness_slot.clone(),
            )
            .await
        {
            // Pre-actor: keeping B is safe (see
            // `rollback_prepared_session_after_failure`).
            debug_assert_no_published_actor(&actor_witness_slot);
            let refusal = published_actor_rollback_refusal(
                &session_id,
                &actor_witness_slot,
                format_args!("failed to install prepared session handles: {error}"),
            );
            if let Some(refusal) = refusal {
                drop(materialization_boundary.take());
                return Err(self
                    .preserve_snapshot_after_revival_failure(&session_id, refusal)
                    .await);
            }
            let rollback_error = prepared
                .rollback_now_under_turn_finalization_boundary()
                .await
                .err();
            let original = MaterializeServeError::Bindings {
                detail: rollback_error.map_or_else(
                    || format!("failed to install prepared session handles: {error}"),
                    |rollback| {
                        format!(
                            "failed to install prepared session handles: {error}; exact rollback failed: {rollback}"
                        )
                    },
                ),
            };
            drop(materialization_boundary.take());
            return Err(self
                .preserve_snapshot_after_revival_failure(&session_id, original)
                .await);
        }
        let bindings = prepared.bindings_clone();
        let claim_handle = Arc::clone(bindings.session_claim_handle());

        let live = match self
            .build_member_comms_runtime(&config, &session_id, claim_handle)
            .await
        {
            Ok(live) => live,
            Err(error) => {
                let error = self
                    .rollback_prepared_session_after_failure(
                        &mut prepared,
                        &actor_witness_slot,
                        error,
                    )
                    .await;
                drop(materialization_boundary.take());
                return Err(self
                    .preserve_snapshot_after_revival_failure(&session_id, error)
                    .await);
            }
        };
        let member_runtime = Arc::clone(&live.runtime);
        // Same identity root ⇒ SAME member pubkey; divergence is durable
        // store corruption and fails closed.
        let derived = member_runtime.public_key().to_pubkey_string();
        if derived != recorded_member_pubkey {
            let original = MaterializeServeError::RevivedIdentityDiverged {
                recorded: recorded_member_pubkey.to_string(),
                derived,
            };
            drop(member_runtime);
            drop(live);
            let original = self
                .rollback_prepared_session_after_failure(
                    &mut prepared,
                    &actor_witness_slot,
                    original,
                )
                .await;
            drop(materialization_boundary.take());
            return Err(self
                .preserve_snapshot_after_revival_failure(&session_id, original)
                .await);
        }

        // Same install-before-bind discipline as `materialize`: the
        // supervisor bind's trust publication validates against the target
        // runtime's installed generated trust owner.
        if let Err(detail) = bindings.install_peer_comms_on(member_runtime.as_ref()) {
            drop(member_runtime);
            drop(live);
            let original = self
                .rollback_prepared_session_after_failure(
                    &mut prepared,
                    &actor_witness_slot,
                    MaterializeServeError::Comms { detail },
                )
                .await;
            drop(materialization_boundary.take());
            return Err(self
                .preserve_snapshot_after_revival_failure(&session_id, original)
                .await);
        }
        config.runtime_build_mode =
            meerkat_core::runtime_epoch::RuntimeBuildMode::SessionOwned(bindings);

        let revalidation_error = match revalidate_session_resume_authority_after_machine_prepare(
            &self.substrate.session_service,
            &session_id,
            &resume_authority,
            &prepared,
        )
        .await
        {
            Ok(Ok(())) => None,
            Ok(Err(rejection)) => Some(MaterializeServeError::ResumeRejected(rejection)),
            Err(error) => Some(MaterializeServeError::SessionService(error)),
        };
        if let Some(original) = revalidation_error {
            drop(config);
            drop(member_runtime);
            drop(live);
            let original = self
                .rollback_prepared_session_after_failure(
                    &mut prepared,
                    &actor_witness_slot,
                    original,
                )
                .await;
            drop(materialization_boundary.take());
            return Err(self
                .preserve_snapshot_after_revival_failure(&session_id, original)
                .await);
        }

        let route = match resume_materialization {
            crate::runtime::SessionResumeMaterialization::Active => {
                crate::runtime::session_service::SessionActorMaterializationRoute::Resume {
                    preparation: resume_preparation,
                }
            }
            crate::runtime::SessionResumeMaterialization::Revivable => {
                let authorization = match prepared.archived_resume_authorization() {
                    Ok(authorization) => authorization,
                    Err(error) => {
                        drop(config);
                        drop(member_runtime);
                        drop(live);
                        let original = self
                            .rollback_prepared_session_after_failure(
                                &mut prepared,
                                &actor_witness_slot,
                                MaterializeServeError::Bindings {
                                    detail: format!(
                                        "failed to mint archived-resume authority for '{session_id}': {error}"
                                    ),
                                },
                            )
                            .await;
                        drop(materialization_boundary.take());
                        return Err(self
                            .preserve_snapshot_after_revival_failure(&session_id, original)
                            .await);
                    }
                };
                crate::runtime::session_service::SessionActorMaterializationRoute::Revivable {
                    authorization,
                    preparation: resume_preparation,
                }
            }
        };
        let route = match route
            .advance_resume_preparation_after_machine_prepare(&prepared)
            .await
        {
            Ok(route) => route,
            Err(error) => {
                drop(config);
                drop(member_runtime);
                drop(live);
                let original = self
                    .rollback_prepared_session_after_failure(
                        &mut prepared,
                        &actor_witness_slot,
                        MaterializeServeError::SessionService(error),
                    )
                    .await;
                drop(materialization_boundary.take());
                return Err(self
                    .preserve_snapshot_after_revival_failure(&session_id, original)
                    .await);
            }
        };

        self.mount_member_operator_tools(
            &mut config,
            &decompiled,
            &session_id,
            generation,
            fence_token,
            host_id,
            host_binding_generation,
            supervisor,
            &member_runtime,
            spec.overlay.work_orders,
        );
        config.session_comms_runtime_override = Some(
            meerkat::encode_session_comms_runtime_override_for_service(Arc::clone(&member_runtime)),
        );
        let req = crate::build::to_create_session_request(
            &config,
            meerkat_core::types::ContentInput::Text(String::new()),
        );
        let boundary = materialization_boundary.take().ok_or_else(|| {
            MaterializeServeError::Bindings {
                detail: format!(
                    "revival for session {session_id} lost its exact service boundary before actor creation"
                ),
            }
        })?;
        let actor_transaction = PreparedServiceActorTransaction::new(
            session_id.clone(),
            Arc::clone(&self.substrate.session_service),
            prepared,
            boundary,
            actor_witness_slot,
        )
        .map_err(MaterializeServeError::Build)?;
        let (created, actor_transaction) = actor_transaction
            .create_owned_with_route(
                req,
                route,
                self.substrate
                    .member_runtime_registration_hook
                    .as_ref()
                    .map(|hook| {
                        (
                            Arc::clone(&self.substrate.runtime_adapter),
                            Arc::clone(hook),
                            self.surface_gate_routes.clone(),
                        )
                    }),
                // A host materializes a placed member without the mob's
                // durable resume gate: the mob binds it on its own
                // provisions only.
                None,
                None,
                None,
            )
            .await
            .map_err(|error| classify_materialize_create_error(error, spec))?;
        if created.session_id != session_id {
            let original = MaterializeServeError::IdentityMismatch {
                expected: session_id.to_string(),
                created: created.session_id.to_string(),
            };
            drop(config);
            drop(member_runtime);
            drop(live);
            if let Err(cleanup) = actor_transaction.abort().await {
                return Err(MaterializeServeError::UnrecordedSessionCleanup {
                    session_id: session_id.to_string(),
                    original: original.to_string(),
                    cleanup: format!(
                        "exact actor/materialization transaction cleanup failed: {cleanup}"
                    ),
                });
            }
            return Err(original);
        }

        if let Err(error) = meerkat_runtime::comms_drain::bind_supervisor_for_materialized_session(
            self.substrate.runtime_adapter.as_ref(),
            &session_id,
            member_runtime.as_ref() as &dyn CoreCommsRuntime,
            supervisor,
            epoch,
        )
        .await
        {
            let original = MaterializeServeError::SupervisorBind {
                detail: error.to_string(),
            };
            drop(config);
            drop(member_runtime);
            drop(live);
            if let Err(cleanup) = actor_transaction.abort().await {
                return Err(MaterializeServeError::UnrecordedSessionCleanup {
                    session_id: session_id.to_string(),
                    original: original.to_string(),
                    cleanup: format!(
                        "exact actor/materialization transaction cleanup failed: {cleanup}"
                    ),
                });
            }
            return Err(original);
        }

        // Finish every fallible placement/drain step while Prepared+B still
        // owns exact volatile cleanup. The final attachment commit returns the
        // B+M lease that the replay/boot actor carries through residency
        // publication; the durable document remains resume-owned throughout.
        let pre_attach = async {
            self.prepare_member_runtime_placement(
                &session_id,
                &decompiled.agent_identity,
                generation,
                fence_token,
            )
            .await?;
            self.substrate
                .runtime_adapter
                .maybe_spawn_mob_comms_drain(
                    &session_id,
                    Arc::clone(&member_runtime) as Arc<dyn CoreCommsRuntime>,
                    meerkat_runtime::meerkat_machine::dsl::MobId::from(spec.mob_id.clone()),
                )
                .await
                .map_err(|error| MaterializeServeError::Comms {
                    detail: format!("revived member peer-ingress drain spawn failed: {error}"),
                })?;
            Ok::<(), MaterializeServeError>(())
        }
        .await;
        if let Err(error) = pre_attach {
            drop(config);
            drop(member_runtime);
            drop(live);
            if let Err(cleanup) = actor_transaction.abort().await {
                return Err(MaterializeServeError::UnrecordedSessionCleanup {
                    session_id: session_id.to_string(),
                    original: error.to_string(),
                    cleanup: format!(
                        "exact actor/materialization transaction cleanup failed: {cleanup}"
                    ),
                });
            }
            return Err(error);
        }
        let mut runtime_publication = match self
            .attach_member_executor(&session_id, actor_transaction)
            .await
        {
            Ok(publication) => publication,
            Err(original) => return Err(original),
        };
        // A recovered driver normalizes interrupted nonterminal inputs back to
        // queued state. They still belong to the dead predecessor attachment:
        // replacement B must never execute them. Fence the complete recovered
        // request set while B is still non-serving and M is retained. This is
        // deliberately silent (no runless terminal outbox), so the controller's
        // existing typed timeout remains the externally visible outcome.
        let abandoned_predecessor_inputs = runtime_publication
            .abandon_recovered_predecessor_inputs()
            .await
            .map_err(|error| MaterializeServeError::ExecutorAttach {
                detail: error.to_string(),
            })?;
        if abandoned_predecessor_inputs != 0 {
            tracing::info!(
                %session_id,
                abandoned_predecessor_inputs,
                "mob host revival abandoned requests owned by the interrupted attachment"
            );
        }
        self.live_runtimes.insert(session_id, live.clone());
        Ok(RevivedMemberOutcome {
            member: live,
            residency_update: Some(residency_update),
            runtime_publication: Some(runtime_publication),
        })
    }

    /// Run the ONE compiler over the decompiled spec + apply the post-compile
    /// stamps the spec does not carry (§4.2 tail).
    async fn compile_member_config(
        &self,
        decompiled: &DecompiledMemberBuild,
        session_id: &SessionId,
        resumed_session: Option<meerkat_core::Session>,
        resume_from_role: Option<&ProfileName>,
    ) -> Result<meerkat::AgentBuildConfig, MaterializeServeError> {
        let base = BuildAgentConfigParams {
            mob_id: &decompiled.mob_id,
            profile_name: &decompiled.profile_name,
            agent_identity: &decompiled.agent_identity,
            profile: &decompiled.profile,
            definition: &decompiled.definition,
            // The decompiled definition binds the role to the portable
            // profile the controlling host sent, which already carries the
            // role's restriction.
            realm_profile_store: None,
            // The member-operator FORWARDING dispatcher (D-X2) binds to the
            // member's OWN comms runtime, which is constructed after this
            // compile — `mount_member_operator_tools` sets
            // `config.external_tools` once the runtime exists.
            external_tools: None,
            compaction_curator_override: None,
            context: decompiled.context.clone(),
            labels: decompiled.labels.clone(),
            additional_instructions: decompiled.additional_instructions.clone(),
            // shell_env never travels (A2): shell subprocess env is
            // host-local process env; nothing to inject per-member.
            shell_env: None,
            mob_tool_authority_context: decompiled.mob_tool_authority_context.clone(),
            // This host does not run the controlling mob: no incarnation to
            // bind a default spawn-profile scope to. The member's operator
            // calls go through the upcall lane, re-minted controlling-side.
            mob_incarnation: None,
            // Inherited tool filters are hard-deny superseded for remote
            // spawns (ADJ-6) — structurally absent from the spec.
            inherited_tool_filter: None,
            tool_access_policy: decompiled.tool_access_policy.clone(),
            system_prompt_override: match &decompiled.system_prompt {
                DecompiledSystemPrompt::Replace(text) => {
                    Some(SpawnSystemPromptOverride::Replace(text.clone()))
                }
                DecompiledSystemPrompt::Disable => Some(SpawnSystemPromptOverride::Disable),
            },
        };

        // No composition of local tool sources precedes this build, so it is
        // handed no tool discovery choice and reads the role itself. It calls
        // the build's own function, so that the build is polled at the depth
        // it had on this worker stack before the handed pair existed.
        let mut config = match resumed_session {
            Some(session) => {
                crate::build::build_resumed_agent_config_reading(
                    BuildResumedAgentConfigParams {
                        base,
                        expected_session_id: session_id,
                        resume_from_role,
                        resumed_session: session,
                    },
                    None,
                )
                .await?
            }
            None => crate::build::build_agent_config_reading(base, None).await?,
        };

        if matches!(decompiled.system_prompt, DecompiledSystemPrompt::Disable)
            && config
                .resume_session
                .as_ref()
                .is_none_or(|s| s.messages().is_empty())
        {
            // The compiler has no Disable arm; the overlay's resolved
            // Disable is applied post-compile (R3: the controlling host
            // resolved inheritance; this host never guesses).
            config.system_prompt = meerkat::SystemPromptOverride::Disable;
        }

        // Post-compile stamps (spec-adjacent, not spec-carried):
        // ADJ-17 / A1 — spec-built sessions are byte-pinned; the factory's
        // skill-inventory extra section is suppressed.
        config.host_prompt_sections = meerkat_core::service::HostPromptSections::SpecPinned;
        // ADJ-1 — the digest-covered overlay budget is the ONE carrier.
        config.budget_limits = decompiled.budget_limits.clone();
        // ADJ-23 — executor-attached residency: EVERY materialized member
        // stays resident on this host regardless of runtime mode. A parked
        // TurnDriven session would sit phase-Idle where external
        // Message-class ingress is machine-refused and queued deliveries
        // have no turn runner — the daemon (not a controlling-side caller)
        // is the only party that can hold the session attached. The
        // overlay's runtime_mode still steers agent behavior.
        config.keep_alive = true;
        // Realm-scoped auth binding resolves on THIS host at factory build.
        config.auth_binding = decompiled.auth_binding.clone();
        crate::build::apply_spawn_web_search_override(&mut config, decompiled.web_search_override);
        config.application_tool_policy = decompiled.application_tool_policy.clone();
        config.tool_consequence_policy_registry =
            self.substrate.tool_consequence_policy_registry.clone();

        Ok(config)
    }

    /// Mount the member-operator forwarding dispatcher onto a compiled config
    /// once the member's concrete comms runtime exists (D-X2 seam): it
    /// replaces the controlling host's in-process
    /// `MobOperatorToolDispatcher` composition, which requires a `MobHandle`
    /// that does not exist on this host. Dispatcher internals are the upcall
    /// lane's deliverable; the mount call is the materializer's.
    #[allow(clippy::too_many_arguments)] // one compiled member's authority/mount facts
    fn mount_member_operator_tools(
        &mut self,
        config: &mut meerkat::AgentBuildConfig,
        decompiled: &DecompiledMemberBuild,
        session_id: &SessionId,
        generation: u64,
        fence_token: u64,
        host_id: &str,
        host_binding_generation: u64,
        supervisor: &TrustedPeerDescriptor,
        member_runtime: &Arc<meerkat_comms::CommsRuntime>,
        // The spec's `overlay.work_orders`: the controlling host gave this
        // member the work order tools.
        work_orders: bool,
    ) {
        if !decompiled.profile.tools.mob && !work_orders {
            return;
        }
        let supervisor_route = meerkat_core::comms::PeerRoute::with_display_name(
            supervisor.peer_id,
            supervisor.name.clone(),
        );
        let binding_stamp = self
            .upcall_binding_stamps
            .entry(session_id.clone())
            .or_insert_with(|| {
                Arc::new(MemberUpcallBindingStamp::new(
                    generation,
                    fence_token,
                    host_id,
                    host_binding_generation,
                    session_id.to_string(),
                ))
            });
        binding_stamp.update(
            generation,
            fence_token,
            host_id,
            host_binding_generation,
            session_id.to_string(),
        );
        let binding_stamp = Arc::clone(binding_stamp);
        let dispatcher = crate::runtime::member_upcall::MemberUpcallToolDispatcher::new(
            decompiled.agent_identity.clone(),
            binding_stamp,
            supervisor_route,
            Arc::clone(member_runtime),
            decompiled.requester_resolved_policy.clone(),
        )
        // The families the spec asks for: the operator tools where it
        // resolves `tools.mob`, the work order tools where its overlay
        // carries them. Neither implies the other.
        .offering(decompiled.profile.tools.mob, work_orders);
        config.external_tools =
            Some(Arc::new(dispatcher) as Arc<dyn meerkat_core::AgentToolDispatcher>);
    }

    /// Build the member's session-scoped comms runtime (DEC-P3H-3): the
    /// factory's own Inproc recipe with the daemon's durable identity root
    /// and the runtime-binding claim handle (§19.L6 — the member host's
    /// machine registry claims each materialized session at construction).
    async fn build_member_comms_runtime(
        &self,
        config: &meerkat::AgentBuildConfig,
        session_id: &SessionId,
        claim_handle: Arc<dyn meerkat_core::handles::SessionClaimHandle>,
    ) -> Result<LiveMemberRuntime, MaterializeServeError> {
        let comms_name =
            config
                .comms_name
                .as_deref()
                .ok_or_else(|| MaterializeServeError::Comms {
                    detail: "compiled member config carries no comms name".to_string(),
                })?;
        let namespace = config
            .realm_id
            .as_ref()
            .map(|realm| realm.as_str().to_string());
        let silent_intents = Arc::new(
            config
                .silent_comms_intents
                .iter()
                .cloned()
                .collect::<std::collections::HashSet<String>>(),
        );
        let mut runtime =
            meerkat_comms::CommsRuntime::inproc_only_session_scoped_with_silent_intents(
                comms_name,
                namespace,
                self.substrate.member_identity_root.clone(),
                session_id,
                silent_intents,
                claim_handle,
            )
            .await
            .map_err(
                |err| match crate::error::comms_name_occupancy_holder(&err) {
                    Some(holder_pubkey) => MaterializeServeError::ParticipantNameOccupied {
                        participant_name: comms_name.to_string(),
                        holder_pubkey,
                    },
                    None => MaterializeServeError::Comms {
                        detail: err.to_string(),
                    },
                },
            )?;
        if let Some(meta) = config.peer_meta.clone() {
            runtime.set_peer_meta(meta);
        }
        // The member's sends read what they attach from the store its
        // session's owner gives the session, and until that is given (the
        // session is built after this runtime) and where none is given,
        // from the host machine's own blob store. On a machine without one
        // (an ephemeral machine) a session no owner gave a store has none,
        // and such a member's attachments stay refused as not readable.
        runtime.set_blob_store(
            self.substrate
                .runtime_adapter
                .peer_attachment_blob_store_for_sends(session_id),
        );
        // Acceptor-demux ack keypair: the durable per-session key FILE the
        // runtime just loaded/persisted is the identity owner; this second
        // read observes the same fact for registry registration
        // (DEC-P3H-7). Divergence from the runtime's own key is identity
        // material corruption and fails closed.
        let identity_dir = self
            .substrate
            .member_identity_root
            .join(session_id.to_string());
        let ack_keypair = meerkat_comms::Keypair::load_or_generate(&identity_dir)
            .await
            .map_err(|err| MaterializeServeError::Comms {
                detail: format!("member ack keypair load failed: {err}"),
            })?;
        if ack_keypair.public_key() != runtime.public_key() {
            return Err(MaterializeServeError::Comms {
                detail: format!(
                    "member ack keypair for session '{session_id}' does not match the \
                     runtime identity (durable key material diverged)"
                ),
            });
        }
        Ok(LiveMemberRuntime {
            runtime: Arc::new(runtime),
            ack_keypair: Arc::new(ack_keypair),
        })
    }

    /// Read the factory's persisted binding stamp back from session metadata
    /// (gotcha 12): `Some(configured ref)` or `None` for env_default.
    async fn read_resolved_auth_binding(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<WireAuthBindingRef>, MaterializeServeError> {
        let session = self
            .substrate
            .session_service
            .load_persisted_session_tolerating_tail(session_id)
            .await?
            .ok_or_else(|| {
                MaterializeServeError::SessionService(SessionError::NotFound {
                    id: session_id.clone(),
                })
            })?;
        Ok(session
            .session_metadata()
            .and_then(|metadata| metadata.auth_binding)
            .filter(|binding| {
                matches!(
                    binding.origin,
                    meerkat_core::connection::BindingOrigin::Configured
                )
            })
            .map(WireAuthBindingRef::from))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use meerkat_contracts::wire::{
        PortableDefinitionExtract, PortableProfile, PortableSpawnOverlay, PortableToolConfig,
        WireMobToolAuthorityContext,
    };
    use std::collections::BTreeSet;

    #[test]
    fn resume_generation_floor_rejects_sequence_exhaustion_without_aliasing_max() {
        assert_eq!(generation_start_seq_after(None).unwrap(), 1);
        assert_eq!(
            generation_start_seq_after(Some(u64::MAX - 1)).unwrap(),
            u64::MAX
        );
        let error = generation_start_seq_after(Some(u64::MAX))
            .expect_err("MAX has no strictly later generation floor");
        assert!(matches!(error, MaterializeServeError::EventFloor { .. }));
        assert!(error.to_string().contains("sequence space is exhausted"));
    }

    #[test]
    fn unregister_cleanup_result_composition_preserves_every_failure() {
        let session_id = SessionId::new();

        assert!(
            combine_unregister_cleanup_result(&session_id, "test cleanup", None, Ok(())).is_ok()
        );
        let fallback_only = combine_unregister_cleanup_result(
            &session_id,
            "test cleanup",
            None,
            Err(MaterializeServeError::Comms {
                detail: "fallback-only failure".to_string(),
            }),
        )
        .expect_err("a fallback failure must remain visible");
        assert!(matches!(
            fallback_only,
            MaterializeServeError::Comms { ref detail }
                if detail == "fallback-only failure"
        ));

        let missing_runtime = meerkat_runtime::RuntimeDriverError::NotFound {
            runtime_id: meerkat_runtime::identifiers::LogicalRuntimeId::new("missing-runtime"),
        };
        assert!(
            combine_unregister_cleanup_result(
                &session_id,
                "test cleanup",
                Some(missing_runtime.clone()),
                Ok(()),
            )
            .is_ok(),
            "NotFound is benign only after the fallback proves every carrier absent"
        );
        let missing_with_failed_fallback = combine_unregister_cleanup_result(
            &session_id,
            "test cleanup",
            Some(missing_runtime),
            Err(MaterializeServeError::Comms {
                detail: "absence proof failed".to_string(),
            }),
        )
        .expect_err("NotFound cannot hide a failed fallback absence proof");
        let missing_with_failed_fallback = missing_with_failed_fallback.to_string();
        assert!(missing_with_failed_fallback.contains("Runtime not found: missing-runtime"));
        assert!(missing_with_failed_fallback.contains("absence proof failed"));

        let unregister_only = combine_unregister_cleanup_result(
            &session_id,
            "test cleanup",
            Some(meerkat_runtime::RuntimeDriverError::Internal(
                "unregister-only failure".to_string(),
            )),
            Ok(()),
        )
        .expect_err("a non-NotFound unregister failure must remain visible");
        let unregister_only = unregister_only.to_string();
        assert!(unregister_only.contains("test cleanup"));
        assert!(unregister_only.contains("unregister-only failure"));

        let dual_failure = combine_unregister_cleanup_result(
            &session_id,
            "test cleanup",
            Some(meerkat_runtime::RuntimeDriverError::Internal(
                "primary unregister failure".to_string(),
            )),
            Err(MaterializeServeError::Comms {
                detail: "secondary fallback failure".to_string(),
            }),
        )
        .expect_err("both cleanup failures must remain visible");
        let dual_failure = dual_failure.to_string();
        assert!(dual_failure.contains("primary unregister failure"));
        assert!(dual_failure.contains("secondary fallback failure"));
    }

    #[test]
    fn prepared_session_unregister_failure_retains_original_error() {
        let session_id = SessionId::new();
        let combined = combine_prepared_session_unregister_result(
            &session_id,
            MaterializeServeError::Comms {
                detail: "original comms failure".to_string(),
            },
            Err(meerkat_runtime::RuntimeDriverError::Internal(
                "cleanup unregister failure".to_string(),
            )),
        );

        match combined {
            MaterializeServeError::UnrecordedSessionCleanup {
                session_id: recorded_session_id,
                original,
                cleanup,
            } => {
                assert_eq!(recorded_session_id, session_id.to_string());
                assert!(original.contains("original comms failure"));
                assert!(cleanup.contains("cleanup unregister failure"));
            }
            other => panic!("expected composed unrecorded-session cleanup, got {other:?}"),
        }
    }

    #[test]
    fn host_health_requires_runtime_executor_and_admissibly_live_machine() {
        assert!(member_runtime_is_healthy(true, true, true, true));
        assert!(!member_runtime_is_healthy(false, true, true, true));
        assert!(!member_runtime_is_healthy(true, false, true, true));
        assert!(!member_runtime_is_healthy(true, true, false, true));
        assert!(!member_runtime_is_healthy(true, true, true, false));
    }

    fn sample_spec() -> PortableMemberSpec {
        PortableMemberSpec {
            mob_id: "mob-1".to_string(),
            profile_name: "worker".to_string(),
            agent_identity: "worker-1".to_string(),
            profile: PortableProfile {
                model_fallback: None,
                model: "claude-opus-4-8".to_string(),
                provider: meerkat_core::Provider::Anthropic,
                self_hosted_server_id: None,
                image_generation_provider: Some(meerkat_core::Provider::Gemini),
                auto_compact_threshold: std::num::NonZeroU64::new(60_000),
                resume_overrides: vec![meerkat_contracts::wire::WireMobResumeOverrideField::Model],
                skills: vec!["review".to_string()],
                tools: PortableToolConfig {
                    builtins: true,
                    shell: false,
                    comms: true,
                    memory: false,
                    workgraph: false,
                    mob: true,
                    schedule: false,
                    image_generation: false,
                    web_search: None,
                    read_only: false,
                    deny: Vec::new(),
                    mcp_servers: BTreeMap::new(),
                    non_portable_disabled: Vec::new(),
                },
                peer_description: "reviews things".to_string(),
                external_addressable: false,
                runtime_mode: meerkat_contracts::wire::WireMobRuntimeMode::TurnDriven,
                max_inline_peer_notifications: Some(3),
                output_schema: None,
                provider_params: None,
                durable: false,
            },
            definition_extract: PortableDefinitionExtract {
                models: BTreeMap::new(),
                image_generation_provider: None,
                skills: BTreeMap::from([(
                    "review".to_string(),
                    PortableSkillSource::Inline {
                        content: "# Review skill".to_string(),
                    },
                )]),
                profile_names: vec!["worker".to_string()],
            },
            overlay: PortableSpawnOverlay {
                context: None,
                labels: Some(BTreeMap::from([("team".to_string(), "alpha".to_string())])),
                additional_instructions: Some(vec!["Be terse.".to_string()]),
                system_prompt: PortableSystemPrompt::Set {
                    text: "You are worker-1.".to_string(),
                },
                tool_access_policy: Some(WireResolvedToolAccessPolicy::AllowList(vec![
                    "member_status".to_string(),
                ])),
                tool_category_overrides: meerkat_core::ToolCategoryOverrides::default(),
                application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
                mob_tool_authority_context: Some(WireMobToolAuthorityContext {
                    principal_token: "principal-token-1".to_string(),
                    can_create_mobs: false,
                    can_mutate_profiles: false,
                    can_run_adaptive_packs: false,
                    managed_mob_scope: BTreeSet::from(["mob-1".to_string()]),
                    spawn_profile_scope: BTreeMap::from([(
                        "mob-1".to_string(),
                        BTreeSet::from(["worker".to_string()]),
                    )]),
                    caller_provenance: None,
                    audit_invocation_id: Some("audit-1".to_string()),
                }),
                auth_binding: None,
                budget_limits: Some(meerkat_core::BudgetLimits {
                    max_tokens: Some(100_000),
                    max_duration: None,
                    max_turn_duration: None,
                    max_tool_calls: Some(50),
                }),
                runtime_mode: meerkat_contracts::wire::WireMobRuntimeMode::TurnDriven,
                work_orders: false,
                continuity_intent: WireSpawnContinuityIntent::Ephemeral,
            },
            required_env_keys: Vec::new(),
        }
    }

    fn spec_with_work_order_tools() -> PortableMemberSpec {
        let mut spec = sample_spec();
        spec.overlay.work_orders = true;
        spec
    }

    /// A member whose spec gives it the work order tools is refused by a
    /// host that does not serve them, as a decompile refusal: its wire
    /// cause is `unsupported` and its text names the member. A host that
    /// serves them refuses nothing, and neither host refuses a member whose
    /// spec asks for nothing.
    #[test]
    fn a_host_that_does_not_serve_work_orders_refuses_a_member_given_them() {
        let error = refuse_work_orders_not_served(&spec_with_work_order_tools(), false)
            .expect_err("the member is refused on a host that does not serve the tools");
        assert!(
            matches!(
                &error,
                MaterializeServeError::Decompile(
                    MaterializeDecompileError::WorkOrdersNotServed { agent_identity }
                ) if agent_identity == "worker-1"
            ),
            "{error:?}"
        );
        assert!(!error.requires_actor_fail_stop());
        let (cause, reason) = error.wire_cause();
        assert_eq!(
            cause,
            meerkat_contracts::wire::supervisor_bridge::BridgeRejectionCause::Unsupported
        );
        assert!(
            reason.contains("'worker-1'"),
            "the text names the member: {reason}"
        );

        refuse_work_orders_not_served(&spec_with_work_order_tools(), true)
            .expect("a host that serves the tools builds the member");
        for serves in [false, true] {
            refuse_work_orders_not_served(&sample_spec(), serves)
                .expect("a member that asks for nothing is built on every host");
        }
    }

    /// The refusal is the materializer's, made with the host's own option,
    /// and not the decompile's: a spec with the work order tools decompiles
    /// on every host. A host start decompiles every recorded member and
    /// takes any decompile error but a missing environment key as a corrupt
    /// record that fails the start; so a host restarted without the option
    /// must not meet this refusal there. It meets it at the revival of that
    /// one member, which leaves the member unrevived and the host up.
    #[test]
    fn a_spec_with_work_order_tools_decompiles_on_every_host() {
        let spec = spec_with_work_order_tools();
        validate_portable_spec_structure(&spec).expect("the spec is structurally valid");
        decompile_portable_spec(&spec).expect("the spec decompiles");
    }

    #[test]
    fn post_preflight_llm_failure_is_typed_and_wire_diagnostic_is_sanitized() {
        let spec = sample_spec();
        let secret_stderr = "sk-secret-from-command-stderr";
        let error = classify_materialize_create_error(
            crate::error::MobError::SessionError(SessionError::build_llm_identity_unresolvable(
                format!("command failed: {secret_stderr}"),
            )),
            &spec,
        );

        assert!(matches!(
            &error,
            MaterializeServeError::AuthBindingUnresolvable { .. }
        ));
        let (cause, reason) = error.wire_cause();
        assert_eq!(
            cause,
            meerkat_contracts::wire::supervisor_bridge::BridgeRejectionCause::AuthBindingUnresolvable {
                realm: "env_default".to_string(),
                binding: "anthropic".to_string(),
            }
        );
        assert!(
            !reason.contains(secret_stderr),
            "raw provider/command diagnostics must remain local"
        );
    }

    #[test]
    fn post_preflight_provider_auth_failure_preserves_typed_wire_cause() {
        let spec = sample_spec();
        let failure = SessionProviderAuthFailure {
            kind: meerkat_core::AuthErrorKind::InteractiveLoginRequired,
            provider: meerkat_core::Provider::Anthropic,
            realm_id: Some(meerkat_core::RealmId::parse("global").expect("realm")),
            binding_id: Some(meerkat_core::BindingId::parse("anthropic").expect("binding")),
        };
        let error = classify_materialize_create_error(
            crate::error::MobError::SessionError(SessionError::provider_auth_failure(
                failure.clone(),
            )),
            &spec,
        );

        assert!(matches!(
            &error,
            MaterializeServeError::ProviderAuth(actual) if actual == &failure
        ));
        let (cause, reason) = error.wire_cause();
        assert_eq!(
            cause,
            meerkat_contracts::wire::supervisor_bridge::BridgeRejectionCause::MaterializeBuildRejected {
                cause: meerkat_contracts::wire::supervisor_bridge::MemberBuildRejection::from_provider_auth_failure(
                    &failure,
                ),
            }
        );
        assert!(reason.contains("interactive_login_required"));
        assert!(reason.contains("global/anthropic"));
        assert!(!reason.contains("credential"));
    }

    #[test]
    fn resume_rejection_wire_cause_preserves_verdict_terminality() {
        use meerkat_contracts::wire::supervisor_bridge::BridgeRejectionCause;

        let session_id = SessionId::new();
        let crate::runtime::SessionResumeVerdict::Rejected(transient) =
            crate::runtime::SessionResumeVerdict::authority_changed_during_materialization(
                &session_id,
                crate::runtime::SessionResumeAuthority::default(),
            )
        else {
            panic!("authority change must produce a typed rejection");
        };

        let (cause, _) = MaterializeServeError::ResumeRejected(transient.clone()).wire_cause();
        assert_eq!(cause, BridgeRejectionCause::Unavailable);

        let mut stable = transient;
        stable.terminality = crate::runtime::ResumeVerdictTerminality::StableParkable;
        let (cause, _) = MaterializeServeError::ResumeRejected(stable).wire_cause();
        assert_eq!(cause, BridgeRejectionCause::ResumeSessionNotFound);
    }

    // T21 — decompile totality over the contracts fixture: every carried
    // field lands in its build destination.
    #[test]
    fn decompile_maps_every_portable_field() {
        let spec = sample_spec();
        let decompiled = decompile_portable_spec(&spec).expect("decompile");
        assert_eq!(decompiled.mob_id.as_str(), spec.mob_id);
        assert_eq!(decompiled.profile_name.as_str(), spec.profile_name);
        assert_eq!(decompiled.agent_identity.as_str(), spec.agent_identity);
        assert_eq!(decompiled.profile.model, spec.profile.model);
        assert_eq!(decompiled.profile.provider, Some(spec.profile.provider));
        assert_eq!(
            decompiled.profile.image_generation_provider,
            spec.profile.image_generation_provider
        );
        assert_eq!(
            decompiled.profile.auto_compact_threshold,
            spec.profile.auto_compact_threshold
        );
        assert_eq!(decompiled.profile.skills, spec.profile.skills);
        assert_eq!(
            decompiled.profile.tools.builtins,
            spec.profile.tools.builtins
        );
        assert_eq!(decompiled.profile.tools.mob, spec.profile.tools.mob);
        assert!(decompiled.profile.tools.mcp.is_empty());
        assert!(decompiled.profile.tools.rust_bundles.is_empty());
        assert_eq!(
            decompiled.profile.peer_description,
            spec.profile.peer_description
        );
        assert_eq!(decompiled.profile.backend, None);
        assert_eq!(
            decompiled.profile.max_inline_peer_notifications,
            spec.profile.max_inline_peer_notifications
        );
        assert_eq!(
            decompiled.definition.models.len(),
            spec.definition_extract.models.len()
        );
        assert_eq!(
            decompiled.definition.skills.len(),
            spec.definition_extract.skills.len()
        );
        for name in &spec.definition_extract.profile_names {
            assert!(
                decompiled
                    .definition
                    .profiles
                    .contains_key(&crate::ids::ProfileName::from(name.as_str()))
            );
        }
        assert_eq!(decompiled.labels, spec.overlay.labels);
        assert_eq!(
            decompiled.additional_instructions,
            spec.overlay.additional_instructions
        );
        assert_eq!(decompiled.budget_limits, spec.overlay.budget_limits);
        assert!(decompiled.mob_tool_authority_context.is_some());
        assert_eq!(decompiled.auth_binding, None);
    }

    // T21 — the resolved policy mapping never produces Inherit.
    #[test]
    fn decompiled_tool_access_policy_is_never_inherit() {
        let spec = sample_spec();
        let decompiled = decompile_portable_spec(&spec).expect("decompile");
        match decompiled.tool_access_policy {
            Some(meerkat_core::ops::ToolAccessPolicy::AllowList(names)) => {
                assert_eq!(names.len(), 1);
                assert!(names.contains("member_status"));
            }
            other => panic!("expected AllowList, got {other:?}"),
        }
    }

    // T21 — system prompt mapping: Set → Replace, Disable → Disable.
    #[test]
    fn decompiled_system_prompt_maps_set_and_disable() {
        let mut spec = sample_spec();
        let decompiled = decompile_portable_spec(&spec).expect("decompile");
        assert!(matches!(
            decompiled.system_prompt,
            DecompiledSystemPrompt::Replace(ref text) if text == "You are worker-1."
        ));
        spec.overlay.system_prompt = PortableSystemPrompt::Disable;
        let decompiled = decompile_portable_spec(&spec).expect("decompile");
        assert!(matches!(
            decompiled.system_prompt,
            DecompiledSystemPrompt::Disable
        ));
    }

    #[test]
    fn decompile_http_header_names_fail_closed() {
        let mut spec = sample_spec();
        spec.profile.tools.mcp_servers.insert(
            "remote".to_string(),
            PortableMcpDecl::Http {
                url: "https://mcp.example".to_string(),
                http_transport: None,
                oauth_account: None,
                required_header_names: vec!["authorization".to_string()],
                connect_timeout_secs: None,
                tool_names: BTreeMap::new(),
                access: None,
            },
        );
        assert!(matches!(
            decompile_portable_spec(&spec),
            Err(MaterializeDecompileError::McpHeaderNamesUnsupported { .. })
        ));
    }

    #[test]
    fn decompile_preserves_sse_transport_and_nondefault_timeout() {
        let mut spec = sample_spec();
        spec.profile.tools.mcp_servers.insert(
            "remote".to_string(),
            PortableMcpDecl::Http {
                url: "https://mcp.example/events".to_string(),
                http_transport: Some(meerkat_core::mcp_config::McpHttpTransport::Sse),
                oauth_account: None,
                required_header_names: Vec::new(),
                connect_timeout_secs: Some(23),
                tool_names: BTreeMap::new(),
                access: None,
            },
        );

        let decompiled = decompile_portable_spec(&spec).expect("SSE declaration decompiles");
        let server = decompiled
            .profile
            .tools
            .mcp_servers
            .iter()
            .find(|server| server.name == "remote")
            .expect("decompiled remote MCP server");
        assert_eq!(
            server.transport_kind(),
            meerkat_core::mcp_config::McpTransportKind::Sse
        );
        assert_eq!(server.connect_timeout_secs, Some(23));
    }

    #[test]
    fn decompile_preserves_explicit_tool_names_for_both_transports() {
        let names = BTreeMap::from([("search".into(), "home_search".into())]);
        let decls = BTreeMap::from([
            (
                "local".into(),
                PortableMcpDecl::Stdio {
                    command: "echo".into(),
                    args: vec![],
                    required_env_keys: vec![],
                    connect_timeout_secs: None,
                    tool_names: names.clone(),
                    access: None,
                },
            ),
            (
                "remote".into(),
                PortableMcpDecl::Http {
                    url: "https://example.invalid/mcp".into(),
                    http_transport: None,
                    oauth_account: None,
                    required_header_names: vec![],
                    connect_timeout_secs: None,
                    tool_names: names.clone(),
                    access: None,
                },
            ),
        ]);
        let servers = decompile_mcp_servers(&decls, &|_| None).expect("names are portable");
        assert_eq!(servers.len(), 2);
        assert!(servers.iter().all(|server| server.tool_names == names));
    }

    #[test]
    fn decompile_preserves_selected_oauth_account() {
        let mut spec = sample_spec();
        spec.profile.tools.mcp_servers.insert(
            "remote".to_string(),
            PortableMcpDecl::Http {
                url: "https://mcp.example/mcp".to_string(),
                http_transport: None,
                oauth_account: Some("provider-subject-42".to_string()),
                required_header_names: Vec::new(),
                connect_timeout_secs: None,
                tool_names: BTreeMap::new(),
                access: None,
            },
        );

        let decompiled = decompile_portable_spec(&spec).expect("selected account decompiles");
        let server = decompiled
            .profile
            .tools
            .mcp_servers
            .iter()
            .find(|server| server.name == "remote")
            .expect("decompiled remote MCP server");
        assert!(matches!(
            &server.transport,
            meerkat_core::mcp_config::McpTransportConfig::Http(http)
                if http.oauth_account.as_deref() == Some("provider-subject-42")
        ));
    }

    #[test]
    fn stdio_command_path_walk_finds_absolute_and_path_entries() {
        assert!(!stdio_command_discoverable("/definitely/not/a/real/binary"));
        assert!(!stdio_command_discoverable("definitely-not-a-real-binary"));
    }

    /// R9 (member host). A resume whose profile moved to Anthropic preflights
    /// the merged Anthropic identity without the durable OpenAI binding, and
    /// hands the probe the durable identity, so the factory applies the same
    /// account affinity in the preflight as in the build.
    #[test]
    fn resumed_preflight_identity_drops_the_old_binding_and_carries_the_durable_identity() {
        let openai = meerkat_core::AuthBindingRef {
            realm: meerkat_core::RealmId::global(),
            binding: meerkat_core::BindingId::parse("openai").unwrap(),
            profile: None,
            origin: meerkat_core::BindingOrigin::Configured,
        };
        let metadata = meerkat_core::session::SessionMetadata {
            model_fallback: None,
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: "gpt-5.4".to_string(),
            max_tokens: 4096,
            structured_output_retries: 2,
            provider: meerkat_core::Provider::OpenAI,
            self_hosted_server_id: None,
            provider_params: None,
            tooling: Default::default(),
            keep_alive: false,
            comms_name: None,
            peer_meta: None,
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: Some(openai),
            mob_member_binding: None,
        };
        let candidate = meerkat_core::SessionLlmIdentity {
            model: "claude-sonnet-4-6".to_string(),
            provider: meerkat_core::Provider::Anthropic,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: None,
        };
        let (identity, durable) = resumed_preflight_identity(
            candidate,
            &metadata,
            &[
                meerkat_contracts::wire::WireMobResumeOverrideField::Model,
                meerkat_contracts::wire::WireMobResumeOverrideField::Provider,
            ],
        );
        assert_eq!(
            (
                identity.provider,
                identity.model.as_str(),
                identity.auth_binding
            ),
            (meerkat_core::Provider::Anthropic, "claude-sonnet-4-6", None),
            "the preflight checks the switched identity, not the OpenAI binding"
        );
        assert_eq!(durable, metadata.llm_identity());
    }
}
