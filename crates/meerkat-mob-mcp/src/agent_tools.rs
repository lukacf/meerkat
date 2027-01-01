//! Agent-facing mob tool surface for delegation and orchestration.
//!
//! `AgentMobToolSurface` provides the agent-internal mob tools (delegate,
//! mob_create, mob_destroy, mob_spawn_member, mob_retire_member,
//! mob_check_member, mob_member_inbox, mob_member_input_cause,
//! mob_list_members, mob_list) composed
//! into the tool gateway by `build_agent()`.
//!
//! `archive_session_with_mob_cleanup()` is a helper that archives a session
//! and destroys its owned mobs in a single call.

use async_trait::async_trait;
use meerkat_contracts::wire::{MobDefinitionInput, MobProfileInput, WireContentInput, WireHostRef};
use meerkat_core::error::ToolError;
use meerkat_core::service::{MobToolAuthorityContext, SessionError};
use meerkat_core::types::{
    ContentInput, SessionId, ToolCallView, ToolDef, ToolProvenance, ToolResult, ToolSourceKind,
};
use meerkat_core::{AgentToolDispatcher, ToolUnavailableReason};
use meerkat_mob::machines::mob_machine::HostId;
use meerkat_mob::{
    AgentIdentity, BoundedResultSpec, DelegationExecutionError, DelegationExecutionRequest,
    DelegationExecutionService, DelegationMemberOptions, DelegationParentContext, MobBackendKind,
    MobDefinition, MobError, MobHandle, MobId, MobRuntimeMode, ProfileBinding, ProfileName,
    SpawnMemberSpec, SpawnResult, runtime::MobSessionService,
};
use schemars::{JsonSchema, schema_for};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{future::Future, pin::Pin, sync::Arc};

#[cfg(target_arch = "wasm32")]
use crate::tokio::{
    self,
    sync::{RwLock, oneshot},
};
#[cfg(not(target_arch = "wasm32"))]
use ::tokio::{
    self,
    sync::{RwLock, oneshot},
};

use crate::MobMcpState;
use crate::detached_delivery::DetachedCompletionOwner;
use crate::temporary_council::{
    MergeBackPolicy, TemporaryCouncilBounds, TemporaryCouncilDeadline, TemporaryCouncilError,
    TemporaryCouncilParticipantSpec, TemporaryCouncilRequest, TemporaryCouncilStructuredContract,
};
use meerkat_core::comms::{
    CommsCommand, CommsTrustMutation, CommsTrustMutationResult, PeerId, PeerName, PeerRoute,
    SendError, TrustedPeerDescriptor,
};

// ─── Tool name constants ─────────────────────────────────────────────────

const TOOL_DELEGATE: &str = "delegate";
const TOOL_CONCLUDE_OBJECTIVE: &str = "conclude_objective";
const TOOL_MOB_CREATE: &str = "mob_create";
const TOOL_MOB_DESTROY: &str = "mob_destroy";
const TOOL_MOB_SPAWN_MEMBER: &str = "mob_spawn_member";
pub(crate) const TOOL_FORK_OFF: &str = "fork_off";
pub(crate) const TOOL_COUNCIL: &str = "council";
const TOOL_MOB_RETIRE_MEMBER: &str = "mob_retire_member";
const TOOL_MOB_CHECK_MEMBER: &str = "mob_check_member";
const TOOL_MOB_MEMBER_INBOX: &str = "mob_member_inbox";
const TOOL_MOB_MEMBER_INPUT_CAUSE: &str = "mob_member_input_cause";
const TOOL_MOB_MEMBER_LOAD: &str = "mob_member_load";
const TOOL_MOB_LIST_MEMBERS: &str = "mob_list_members";
const TOOL_MOB_LIST: &str = "mob_list";
const TOOL_MOB_WIRE: &str = "mob_wire";
const TOOL_MOB_UNWIRE: &str = "mob_unwire";
const TOOL_MOB_PROFILE_CREATE: &str = "mob_profile_create";
const TOOL_MOB_PROFILE_GET: &str = "mob_profile_get";
const TOOL_MOB_PROFILE_LIST: &str = "mob_profile_list";
const TOOL_MOB_PROFILE_UPDATE: &str = "mob_profile_update";
const TOOL_MOB_PROFILE_DELETE: &str = "mob_profile_delete";
const TOOL_MOB_PROFILE_LIST_SOURCES: &str = "mob_profile_list_sources";

#[cfg(not(target_arch = "wasm32"))]
type AgentDispatchFuture<'a> =
    Pin<Box<dyn Future<Output = Result<meerkat_core::ToolDispatchOutcome, ToolError>> + Send + 'a>>;
#[cfg(target_arch = "wasm32")]
type AgentDispatchFuture<'a> =
    Pin<Box<dyn Future<Output = Result<meerkat_core::ToolDispatchOutcome, ToolError>> + 'a>>;

#[cfg(not(target_arch = "wasm32"))]
type AgentOperationFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
#[cfg(target_arch = "wasm32")]
type AgentOperationFuture<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

#[cfg(not(target_arch = "wasm32"))]
type MobCreateFuture =
    Pin<Box<dyn Future<Output = Result<crate::CreatedMob, MobError>> + Send + 'static>>;
#[cfg(target_arch = "wasm32")]
type MobCreateFuture = Pin<Box<dyn Future<Output = Result<crate::CreatedMob, MobError>> + 'static>>;

// Construct each large concrete async state machine behind an inline-resistant
// heap boundary. `Box::pin(self.dispatch_...)` inside the dispatch match still
// materializes the concrete future as a stack temporary in debug builds.
macro_rules! boxed_agent_dispatch {
    ($boxed:ident, $inner:ident $(, $arg:ident : $arg_ty:ty)*) => {
        #[inline(never)]
        fn $boxed<'a>(
            &'a self,
            call: ToolCallView<'a>,
            $($arg: $arg_ty),*
        ) -> AgentDispatchFuture<'a> {
            Box::pin(self.$inner(call, $($arg),*))
        }
    };
}

/// The wait of a `delegate` call that names no `max_run_secs` and whose
/// outside bound cannot be resolved (a dispatch with no resolved plan, or a
/// plan whose deadlines are all unbounded), so that no call waits unbounded.
const DELEGATE_UNBOUNDED_CALL_MAX_RUN: std::time::Duration = std::time::Duration::from_mins(30);

/// How long before its call's outside bound a `delegate` ends by itself, so
/// that its own typed answer (after the helper's cancel and retirement)
/// comes before that bound cuts the call: this long, or a quarter of the
/// bound when that is shorter.
const DELEGATE_SETTLE_MARGIN: std::time::Duration = std::time::Duration::from_secs(15);

/// The least wait a nested `delegate` is started with. A `delegate` made by
/// a helper of another `delegate` runs under what that caller has left (the
/// helper's session carries it as an outer bound on its tool calls). A wait
/// under this floor leaves too little to seat a helper, run it and hear its
/// report, so the call is refused before anything is started. Only a wait
/// narrowed by the caller's bound is held to it: a caller's own short
/// `max_run_secs`, or an operator's short deadline, stands as given.
const DELEGATE_NESTED_WAIT_FLOOR: std::time::Duration = std::time::Duration::from_secs(30);

/// What the agent loop resolved for one `delegate` call: when the call
/// entered the tool, the bound the call runs under from outside, which is
/// the narrowest deadline of its resolved plan (the loop's tool deadline, an
/// operator's `tools.tool_timeouts.delegate`, a host's own bound, what the
/// delegate that waits for the calling session has left), when the
/// dispatcher started the timer that bound counts from, if it said so, and
/// what the calling session's own caller allows the call, if the session
/// runs for one.
#[derive(Debug, Clone, Copy)]
struct DelegateCallBound {
    entered: meerkat_core::time_compat::Instant,
    outside: Option<std::time::Duration>,
    dispatch_started: Option<meerkat_core::time_compat::Instant>,
    caller_bound: Option<std::time::Duration>,
}

impl DelegateCallBound {
    /// How much of the outside bound the call had used when it entered the
    /// tool: the time its plan's resolution, its wait for a dispatch slot
    /// and every check above the tool took. Zero when the dispatcher did
    /// not say when its timer started.
    fn spent_before_entry(&self) -> std::time::Duration {
        self.dispatch_started
            .map_or(std::time::Duration::ZERO, |started| {
                self.entered.saturating_duration_since(started)
            })
    }

    /// Whether the call's outside bound is what the calling session's own
    /// caller has left: the session is a helper of a `delegate`, and that
    /// bound is the narrowest deadline of the call.
    fn narrowed_by_caller(&self) -> bool {
        match (self.caller_bound, self.outside) {
            (Some(caller), Some(outside)) => caller <= outside,
            _ => false,
        }
    }
}

/// How long one `delegate` call waits for its helper, from the call's entry
/// into the tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DelegateWait {
    max_run: std::time::Duration,
    /// How long, after the wait, the call waits for the helper's cancel and
    /// retirement before it answers that they are still under way.
    end_within: std::time::Duration,
    /// Whether the caller's `max_run_secs` was above what the call's outside
    /// bound allows, and was clamped to it.
    clamped_to_call_deadline: bool,
}

impl DelegateWait {
    /// The margin a call under the outside bound `outside` keeps for ending
    /// its helper and answering.
    fn settle_margin(outside: Option<std::time::Duration>) -> std::time::Duration {
        outside.map_or(DELEGATE_SETTLE_MARGIN, |outside| {
            DELEGATE_SETTLE_MARGIN.min(outside / 4)
        })
    }

    /// The longest wait the outside bound `outside` allows a call that had
    /// used `spent` of it when it entered the tool: the bound less its
    /// settle margin, less `spent`. `None` with no outside bound.
    fn allowed(
        outside: Option<std::time::Duration>,
        spent: std::time::Duration,
    ) -> Option<std::time::Duration> {
        outside.map(|outside| {
            outside
                .saturating_sub(Self::settle_margin(Some(outside)))
                .saturating_sub(spent)
        })
    }

    /// With an outside bound, the call waits what that bound still allows
    /// at the call's entry (the bound less its settle margin, less what the
    /// call had used of it before it reached the tool, `spent`), or the
    /// caller's `max_run_secs` when that is shorter; a longer one is
    /// clamped. With no outside bound the caller's `max_run_secs` stands,
    /// and a call that names none waits [`DELEGATE_UNBOUNDED_CALL_MAX_RUN`].
    /// The helper's end is waited for three quarters of the settle margin,
    /// so that the answer comes before the bound either way.
    ///
    /// `None` when the outside bound allows no wait at all: the call
    /// reached the tool with its settle margin or less left.
    fn derive(
        requested: Option<std::time::Duration>,
        outside: Option<std::time::Duration>,
        spent: std::time::Duration,
    ) -> Option<Self> {
        let margin = Self::settle_margin(outside);
        let end_within = margin / 4 * 3;
        let allowed = Self::allowed(outside, spent);
        if allowed.is_some_and(|allowed| allowed.is_zero()) {
            return None;
        }
        let (max_run, clamped_to_call_deadline) = match (requested, allowed) {
            (Some(requested), Some(allowed)) if requested > allowed => (allowed, true),
            (Some(requested), _) => (requested, false),
            (None, Some(allowed)) => (allowed, false),
            (None, None) => (DELEGATE_UNBOUNDED_CALL_MAX_RUN, false),
        };
        Some(Self {
            max_run,
            end_within,
            clamped_to_call_deadline,
        })
    }

    /// The wait in whole seconds, as an answer reports it: rounded to the
    /// nearest second (at least 1), so that the few milliseconds a call
    /// spends before it reaches the tool do not show as a second less.
    fn secs(&self) -> u64 {
        self.max_run
            .saturating_add(std::time::Duration::from_millis(500))
            .as_secs()
            .max(1)
    }

    /// What is left of the wait at this moment for a call that entered the
    /// tool at `entered`.
    fn remaining(&self, entered: meerkat_core::time_compat::Instant) -> std::time::Duration {
        self.max_run
            .saturating_sub(entered.elapsed())
            .max(std::time::Duration::from_millis(1))
    }

    /// The answer of a call whose steps before its helper's run (the
    /// implicit mob's creation, the helper's tooling and policy) used up
    /// the wait: the call times out before any helper is seated, as a call
    /// cut by the agent loop's tool deadline does.
    fn timed_out(&self, tool_name: &str) -> ToolError {
        ToolError::timeout(
            tool_name,
            u64::try_from(self.max_run.as_millis()).unwrap_or(u64::MAX),
        )
    }

    /// Write the wait into a result or an error's data.
    fn describe(&self, data: &mut serde_json::Value) {
        data["max_run_secs"] = json!(self.secs());
        if self.clamped_to_call_deadline {
            data["max_run_limited_by"] = json!("call_deadline");
        }
    }
}

/// What one `delegate` call runs once its session's implicit mob exists.
struct DelegateRun {
    task: String,
    placement: Option<WireHostRef>,
    additional_instructions: Option<String>,
    tooling: meerkat_mob::SpawnTooling,
    result_spec: BoundedResultSpec,
    wait: DelegateWait,
    entered: meerkat_core::time_compat::Instant,
    first_delegate: bool,
}

/// The answer of a `delegate` whose call ended without the helper's result
/// (`data.kind` is `delegate_helper_ended`).
struct DelegateHelperEnded<'a> {
    /// Why the call has no result: `max_run_elapsed`, `turn_failed`,
    /// `not_started` or `run_lost`.
    reason: &'static str,
    /// What became of the helper.
    helper: meerkat_mob::DelegationHelperEnd,
    message: String,
    wait: Option<&'a DelegateWait>,
    /// Whether the host's member tool audience shows the helper to the
    /// caller: the helper's addressable ref and its session are written
    /// only then.
    shown: bool,
    /// Whether the calling session holds manage scope over the helper's mob
    /// at its live incarnation: what the member tools admit on. The answer
    /// carries it as `session_manages_mob` and words what the caller can do
    /// about the helper by it. It reports the scope; it grants none.
    session_manages_mob: bool,
    session_id: Option<&'a SessionId>,
    /// Texts of the mob's own failures. They are written only for a mob
    /// with no member tool audience.
    error: Option<String>,
    cancel_error: Option<String>,
    retirement_error: Option<String>,
}

/// Whether the member tools (`mob_check_member`, `mob_retire_member`) reach
/// the helper of a `delegate` for the calling session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MemberToolsReach {
    /// The session manages the mob, and the helper is shown to it.
    Reach,
    /// The session holds no manage scope over the mob: the tools are
    /// refused for a helper that is a member.
    NoScope,
    /// The host's member tool audience hides the helper from the session:
    /// the tools answer as for a name the mob does not hold.
    Hidden,
}

#[inline(never)]
fn mob_create_with_owner_bridge_boxed(
    state: Arc<MobMcpState>,
    definition: MobDefinition,
    owner_bridge_session_id: SessionId,
) -> MobCreateFuture {
    // Mob creation (definition validation, store bootstrap, actor start)
    // is reached from inside the calling agent's tool-dispatch poll; its
    // opt-level=0 poll frames are large, so run it on its own task instead
    // of stacking those frames onto the caller's run-loop chain (2 MiB
    // production worker-stack budget).
    Box::pin(meerkat_runtime::stack_relief::relieve_caller_stack(
        move || async move {
            state
                .create_mob_for_owner_bridge_session(
                    definition,
                    owner_bridge_session_id,
                    true,
                    false,
                    crate::SessionCreateCaller::Session,
                )
                .await
        },
    ))
}

// ─── ResolvedSpawnTooling ────────────────────────────────────────────────

/// Result of resolving `SpawnTooling` into concrete values for spawning.
#[derive(Debug, Clone)]
pub struct ResolvedSpawnTooling {
    /// Parent/composition-authorized inherited tool filter for the child session.
    pub inherited_tool_filter: Option<meerkat_core::InheritedToolVisibilityAuthority>,
    /// Override profile resolved from `SpawnTooling::Profile` source.
    /// When set, the spawn path uses this profile instead of the definition's.
    pub override_profile: Option<meerkat_mob::Profile>,
}

/// Resolve a child's effective call-level tool access policy at the spawn seam.
///
/// - An explicit `AllowList`/`DenyList` is admitted as-is (presence is already
///   the MobMachine-privileged admission fact; this function does not change
///   admission).
/// - `Inherit` or absent resolves to the PARENT's persisted effective policy
///   (transitive containment: a restricted parent cannot mint an unrestricted
///   child by spawning). The parent's effective policy is itself never
///   `Inherit` — the factory fails the build closed before persisting one —
///   so the result of this function is always resolved.
/// - No parent policy (`parent_effective = None`) means unrestricted.
pub(crate) fn effective_child_tool_access_policy(
    requested: Option<meerkat_core::ops::ToolAccessPolicy>,
    parent_effective: Option<meerkat_core::ops::ToolAccessPolicy>,
) -> Option<meerkat_core::ops::ToolAccessPolicy> {
    match requested {
        Some(meerkat_core::ops::ToolAccessPolicy::Inherit) | None => parent_effective,
        explicit => explicit,
    }
}

fn lower_wire_placement(placement: Option<WireHostRef>) -> Option<HostId> {
    placement.map(|host| HostId::from(host.0))
}

// ─── AgentMobToolSurface ─────────────────────────────────────────────────

#[derive(Clone)]
enum ParentToolAccessPolicySource {
    /// AgentFactory supplied the already-resolved effective parent policy
    /// through its opaque parent-composition authority.
    Resolved(Option<meerkat_core::ops::ToolAccessPolicy>),
    /// Compatibility path for public constructors that predate the opaque
    /// authority handoff. Resolve from durable session metadata at dispatch.
    LegacySessionMetadata,
}

/// The route a session's `delegate` helpers run on: the model, provider,
/// self-hosted server and auth binding of the session's identity when the
/// call runs (see `AgentMobToolSurface::current_route`).
struct DelegateRoute {
    model: String,
    provider: Option<meerkat_core::Provider>,
    self_hosted_server_id: Option<String>,
    auth_binding: Option<meerkat_core::AuthBindingRef>,
}

/// A member whose seat was read again on the handle for the same incarnation.
struct ToolCallerMember {
    handle: MobHandle,
    seat: crate::SessionMemberMatch,
    role: ProfileName,
}

/// A standalone answer requires both a complete hosted lookup and the mint
/// the session's current actor still holds. Unknown has no permissive arm.
enum ToolCaller {
    Member(ToolCallerMember),
    Standalone,
}

/// The hosted set can prove a member, not the ownership of a session outside it.
#[derive(Debug, thiserror::Error)]
enum ToolCallerLookupError {
    #[error("the session owner or current member seat could not be verified")]
    Unverified,
    /// The session's build names no member, or its stored metadata names
    /// none, and a complete read of the hosted rosters seats it nowhere. Its
    /// service attests no standalone actor of it (a session a host resumed,
    /// or one minted under a supplied id), so no council is convened from
    /// it. No identity row is its own, so a child it spawns is capped by
    /// what it sees.
    #[error("the session names no member and no hosted mob seats it")]
    NoMember,
    #[error("the retained session metadata could not be read: {0}")]
    Metadata(SessionError),
    #[error("the hosted member lookup failed: {0}")]
    Lookup(MobError),
    #[error("the member's mob could not be bound: {0:?}")]
    Bind(crate::AgentMobLookupRefusal),
}

/// A binding identifies a member, not the current role. Even a factory
/// binding cannot make a retained archive, another session or another
/// owner current. A service without a retained reader supplies no veto.
fn retained_tool_member_hint<'a>(
    session: &SessionId,
    built: Option<&'a meerkat_core::MobMemberBinding>,
    retained: Option<&'a meerkat_core::PersistedSessionMetadataView>,
) -> Result<Option<&'a meerkat_core::MobMemberBinding>, ToolCallerLookupError> {
    let Some(view) = retained else {
        return Ok(built);
    };
    if &view.session_id != session
        || view
            .lifecycle_terminal
            .is_some_and(|fact| fact.is_archived())
    {
        return Err(ToolCallerLookupError::Unverified);
    }
    let stored = view.mob_member_binding();
    if let (Some(built), Some(stored)) = (built, stored)
        && (built.mob_id != stored.mob_id || built.member != stored.member)
    {
        return Err(ToolCallerLookupError::Unverified);
    }
    Ok(built.or(stored))
}

/// Agent-internal tool surface for mob delegation and orchestration.
///
/// Composed by `build_agent()` into the tool gateway. Provides 8 tools
/// for implicit delegation (lazy mob creation) and explicit orchestration.
pub struct AgentMobToolSurface {
    state: Arc<MobMcpState>,
    /// Pre-seeded on resume; otherwise set by first delegate via get_or_create_implicit_mob.
    /// Read-only cache — MobMcpState is the canonical owner.
    cached_implicit_mob_id: RwLock<Option<MobId>>,
    /// Effective mob authority — shared handle owned by the agent/turn executor.
    /// Mob tools read from this for authorization. The agent is the sole writer
    /// (via apply_session_effects). Falls back to a local RwLock when no shared
    /// handle is provided (non-runtime test paths).
    effective_authority: Arc<std::sync::RwLock<MobToolAuthorityContext>>,
    parent_tool_access_policy_source: ParentToolAccessPolicySource,
    tools: Arc<[Arc<ToolDef>]>,
    tool_discovery: meerkat_core::ToolDiscovery,
    owner_bridge_session_id: SessionId,
    /// The model the owning agent was built on. A `delegate` runs its helper
    /// on the session's current route ([`Self::current_route`]); this one
    /// stands in only where the session service has no retained metadata for
    /// the session to read that route from.
    model: String,
    /// The provider the owning agent's build resolved for `model`, named with
    /// it on the build-time route. `None` on a surface built by [`Self::new`]
    /// or [`Self::new_with_effective_authority`]: its build-time route names
    /// the model alone, which validates only for a catalogued model.
    provider: Option<meerkat_core::Provider>,
    /// The self-hosted server the owning agent's build resolved for `model`,
    /// inherited with `provider`.
    self_hosted_server_id: Option<String>,
    /// Parent agent's comms name (for building TrustedPeerDescriptor when wiring helpers).
    comms_name: Option<String>,
    /// Parent agent's canonical comms peer ID.
    comms_peer_id: Option<PeerId>,
    /// Parent agent's comms runtime for bidirectional wiring.
    comms_runtime: Option<Arc<dyn meerkat_core::agent::CommsRuntime>>,
    /// Context for capturing a parent agent's tool scope snapshot.
    snapshot_context: meerkat_core::service::MobToolSnapshotContext,
    /// Chokepoint-(b) console principal for this surface (SD-7 / DEC-P5E-8):
    /// injected at build, never ambient. v1: a locally built session belongs
    /// to the building surface's principal (`Owner`); v2 derives it from the
    /// session's builder (owner-session equality against the machine owner
    /// fact — `MobControlPrincipal::from_owner_bridge_session`).
    control_principal: meerkat_mob::MobControlPrincipal,
}

impl AgentMobToolSurface {
    /// Acquire a mob handle bound to THIS surface's console principal
    /// (chokepoint-(b) principal minting; SD-7: this surface is gated
    /// exactly like the RPC/REST/MCP handlers). The agent-lane `ensure_*`
    /// gates on the machine-composed authority context stay, additive. The
    /// principal acts for the calling agent, so chokepoint (a) also applies
    /// the agent lane's own rules: a member command addressed to an
    /// identity entry is refused `identity_member`.
    /// A lookup that answers no handle answers the typed refusal an agent is
    /// told ([`crate::AgentMobLookupRefusal`]). A quarantined mob gets its
    /// on-demand restore re-attempt only when this surface's own authority
    /// names the mob id; [`Self::bound_own_handle`] is for a mob the caller
    /// did not name by argument.
    async fn bound_handle(
        &self,
        mob_id: &MobId,
    ) -> Result<MobHandle, crate::AgentMobLookupRefusal> {
        self.bound_handle_with(mob_id, self.authority_names_mob(mob_id))
            .await
    }

    /// [`Self::bound_handle`] for the mob this surface's session is seated
    /// in, created, or owns as its implicit mob: the id is the session's
    /// own, not an argument.
    async fn bound_own_handle(
        &self,
        mob_id: &MobId,
    ) -> Result<MobHandle, crate::AgentMobLookupRefusal> {
        self.bound_handle_with(mob_id, true).await
    }

    async fn bound_handle_with(
        &self,
        mob_id: &MobId,
        names_mob: bool,
    ) -> Result<MobHandle, crate::AgentMobLookupRefusal> {
        // The session that created a mob with its own create holds, after a
        // restart, an authority that names no mob: its grant is re-derived
        // from the mob's creation record while it may still create mobs
        // (`authority_over`). The same condition decides whether the lookup
        // asks that record of a quarantined mob for this session.
        let authority = self.authority_context_snapshot();
        let creator = (authority.is_generated_authority_context() && authority.can_create_mobs())
            .then(|| self.owner_bridge_session_id.clone());
        // Handle resolution (store restore + runtime rebind in
        // `MobMcpState::ensure_restored`) is reached from inside the calling
        // agent's tool-dispatch poll; run it on its own task so its
        // opt-level=0 poll frames do not stack onto the caller's run-loop
        // chain (2 MiB production worker-stack budget).
        let state = Arc::clone(&self.state);
        let mob_id = mob_id.clone();
        let handle = meerkat_runtime::stack_relief::relieve_caller_stack(move || async move {
            state
                .handle_for_agent(&mob_id, names_mob, creator.as_ref())
                .await
        })
        .await?;
        Ok(
            handle.with_command_authority(meerkat_mob::CommandAuthority::principal_for_agent(
                self.control_principal.clone(),
            )),
        )
    }

    /// Whether this surface's authority names the mob id at all: a manage
    /// grant, a spawn profile scope or a recorded incarnation under it.
    /// Read from the authority context alone, before any lookup.
    fn authority_names_mob(&self, mob_id: &MobId) -> bool {
        let authority = self.authority_context_snapshot();
        authority.managed_mob_scope().contains(mob_id.as_str())
            || authority
                .spawn_profile_scope()
                .contains_key(mob_id.as_str())
            || authority.mob_incarnations().contains_key(mob_id.as_str())
    }

    /// The answer of a tool whose lookup of the mob `mob_id` answered no
    /// handle. An unknown id is answered as before. A held or quarantined
    /// mob is answered its kind, its reason or class and whether a retry
    /// can help, and nothing else: no owner session and no cause. A lookup
    /// that failed is logged whole and answered as a fixed text.
    /// `admission` names the admission the lookup was made for, in the
    /// tools that say so in their refusal.
    fn map_lookup_refusal(
        tool_name: &str,
        admission: Option<&str>,
        mob_id: &MobId,
        refusal: crate::AgentMobLookupRefusal,
    ) -> ToolError {
        let failed = match admission {
            Some(admission) => format!("tool '{tool_name}' {admission} failed"),
            None => format!("tool '{tool_name}' failed"),
        };
        match refusal {
            crate::AgentMobLookupRefusal::NotFound => {
                let error = MobError::MobNotFound(mob_id.clone());
                let message = format!("{failed}: {error}");
                match (admission, error.structured_data()) {
                    (None, Some(data)) => ToolError::execution_failed_with_data(message, data),
                    _ => ToolError::execution_failed(message),
                }
            }
            crate::AgentMobLookupRefusal::Held { reason } => ToolError::execution_failed_with_data(
                format!("{failed}: mob {mob_id} is held before activation ({reason})"),
                json!({
                    "kind": MobError::HELD_BEFORE_ACTIVATION_KIND,
                    "code": "SESSION_RUNTIME_UNAVAILABLE",
                    "mob_id": mob_id.as_str(),
                    "reason": reason,
                    "content_retained": true,
                    "retryable": true,
                }),
            ),
            crate::AgentMobLookupRefusal::Quarantined { class } => {
                ToolError::execution_failed_with_data(
                    format!("{failed}: mob '{mob_id}' is quarantined ({class})"),
                    json!({
                        "kind": MobError::MOB_QUARANTINED_KIND,
                        "mob_id": mob_id.as_str(),
                        "class": class.as_str(),
                        "retryable": class.is_retryable(),
                        "content_retained": true,
                    }),
                )
            }
            crate::AgentMobLookupRefusal::Unshown(error) => {
                tracing::warn!(
                    mob_id = %mob_id,
                    tool = tool_name,
                    error = %error,
                    "an agent mob tool's mob lookup failed; the caller is answered a fixed \
                     text in place of this error"
                );
                ToolError::execution_failed(format!(
                    "{failed}: the mob could not be looked up. The call can be retried; the \
                     host's log has the cause."
                ))
            }
        }
    }

    /// Create a new agent mob tool surface.
    ///
    /// The surface names no provider for `model`. A `delegate` runs its
    /// helper on the session's current route as its durable metadata records
    /// it; where the session service records none, the implicit mob names
    /// `model` alone, which validates only for a catalogued model.
    /// [`AgentMobToolSurfaceFactory`] builds the surface with the provider
    /// route the agent's build resolved, so such a session on a model outside
    /// the catalog delegates too.
    ///
    /// # Arguments
    /// * `state` - Shared MobMcpState for mob lifecycle operations
    /// * `implicit_mob_id` - Pre-seeded implicit mob ID (resume case)
    /// * `model` - Model name inherited by spawned helpers
    /// * `owner_bridge_session_id` - Bridge session ID of the owning agent
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        state: Arc<MobMcpState>,
        implicit_mob_id: Option<MobId>,
        authority_context: MobToolAuthorityContext,
        model: String,
        owner_bridge_session_id: SessionId,
        comms_name: Option<String>,
        comms_peer_id: Option<PeerId>,
        comms_runtime: Option<Arc<dyn meerkat_core::agent::CommsRuntime>>,
    ) -> Self {
        Self::new_with_effective_authority(
            state,
            implicit_mob_id,
            Arc::new(std::sync::RwLock::new(authority_context)),
            model,
            owner_bridge_session_id,
            comms_name,
            comms_peer_id,
            comms_runtime,
            meerkat_core::service::MobToolSnapshotContext::Standalone,
        )
    }

    /// Create with a shared effective authority handle.
    ///
    /// The handle is owned by the agent and updated via `apply_session_effects`.
    /// Mob tools read from it for authorization checks.
    ///
    /// Like [`Self::new`], the surface names no provider for `model`; see
    /// [`AgentMobToolSurfaceFactory`] for one that does.
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_effective_authority(
        state: Arc<MobMcpState>,
        implicit_mob_id: Option<MobId>,
        effective_authority: Arc<std::sync::RwLock<MobToolAuthorityContext>>,
        model: String,
        owner_bridge_session_id: SessionId,
        comms_name: Option<String>,
        comms_peer_id: Option<PeerId>,
        comms_runtime: Option<Arc<dyn meerkat_core::agent::CommsRuntime>>,
        snapshot_context: meerkat_core::service::MobToolSnapshotContext,
    ) -> Self {
        Self::new_with_effective_authority_and_policy_source(
            state,
            implicit_mob_id,
            effective_authority,
            ParentToolAccessPolicySource::LegacySessionMetadata,
            model,
            None,
            None,
            owner_bridge_session_id,
            comms_name,
            comms_peer_id,
            comms_runtime,
            snapshot_context,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn new_with_effective_authority_and_policy_source(
        state: Arc<MobMcpState>,
        implicit_mob_id: Option<MobId>,
        effective_authority: Arc<std::sync::RwLock<MobToolAuthorityContext>>,
        parent_tool_access_policy_source: ParentToolAccessPolicySource,
        model: String,
        provider: Option<meerkat_core::Provider>,
        self_hosted_server_id: Option<String>,
        owner_bridge_session_id: SessionId,
        comms_name: Option<String>,
        comms_peer_id: Option<PeerId>,
        comms_runtime: Option<Arc<dyn meerkat_core::agent::CommsRuntime>>,
        snapshot_context: meerkat_core::service::MobToolSnapshotContext,
    ) -> Self {
        let has_profile_store = state.realm_profile_store().is_some();
        let has_snapshot_provider = matches!(
            &snapshot_context,
            meerkat_core::service::MobToolSnapshotContext::ParentOwned(_)
        );
        let authority_snapshot = effective_authority
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let has_generated_authority = authority_snapshot.is_generated_authority_context();
        let tools = if has_generated_authority {
            build_tool_defs_with_profile_support(
                has_profile_store,
                has_snapshot_provider,
                authority_snapshot.can_run_adaptive_packs(),
            )
        } else {
            Arc::<[Arc<ToolDef>]>::from([])
        };
        Self {
            state,
            cached_implicit_mob_id: RwLock::new(implicit_mob_id),
            effective_authority,
            parent_tool_access_policy_source,
            tools,
            tool_discovery: Default::default(),
            owner_bridge_session_id,
            model,
            provider,
            self_hosted_server_id,
            comms_name,
            comms_peer_id,
            comms_runtime,
            snapshot_context,
            // v1: every locally built session surface is the owner console
            // (A16); byte-identical single-user behavior. The field is the
            // v2 injection seam, not an ambient default at call sites.
            control_principal: meerkat_mob::MobControlPrincipal::Owner,
        }
    }

    /// Configure this source before the factory composes it for the member.
    fn with_tool_discovery(mut self, discovery: meerkat_core::ToolDiscovery) -> Self {
        self.tool_discovery = discovery;
        self
    }

    /// Usage instructions for agent mob tools to be added to the system prompt.
    pub fn usage_instructions() -> &'static str {
        "# Agent Delegation & Orchestration\n\n\
         You can delegate work to helper agents and orchestrate multi-agent mobs:\n\n\
         - delegate: Run one exact bounded helper task in an implicit mob, then retire the helper \
           (a wait that ends without its result starts the helper's cleanup; the error says \
           what became of the helper)\n\
         - conclude_objective: Publish the final answer for the current pre-addressed kickoff objective\n\
         - mob_create: Create an explicit mob with full control over profiles, wiring, and flows\n\
         - mob_destroy: Destroy an explicit mob (cannot destroy implicit delegation mob)\n\
         - mob_spawn_member: Spawn a member into any mob\n\
         - fork_off: Fork yourself into a durable child that runs one task in the background; you own it\n\
         - mob_retire_member: Archive a member and its session\n\
         - mob_check_member: Check a member's execution status and output\n\
         - mob_member_inbox: See what a member was sent that is queued, waiting or running, and from whom\n\
         - mob_member_input_cause: See what one of those inputs answers and what it replaced\n\
         - mob_member_load: See how loaded a member is: work in flight, deliveries parked, health, and the limit\n\
         - mob_list_members: List all members of a mob\n\
         - mob_list: List all mobs you manage\n\n\
         Use `delegate` for simple one-off helpers. Use explicit mob tools for complex multi-agent workflows."
    }

    fn encode_result(
        call: ToolCallView<'_>,
        value: serde_json::Value,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        Self::encode_result_with_effects(call, value, vec![])
    }

    fn encode_result_with_effects(
        call: ToolCallView<'_>,
        value: serde_json::Value,
        session_effects: Vec<meerkat_core::SessionEffect>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        // K1 structured egress: structured mob-tool output stays a typed
        // `ContentBlock::Structured` payload instead of being collapsed into
        // serialized text. Serialization faults propagate as typed errors.
        let block = meerkat_core::types::ContentBlock::structured(&value).map_err(|e| {
            ToolError::execution_failed(format!(
                "failed to serialize JSON tool output for '{}': {e}",
                call.name
            ))
        })?;
        Ok(meerkat_core::ToolDispatchOutcome::new(
            ToolResult::with_blocks(call.id.to_string(), vec![block], false),
            vec![],
            session_effects,
        ))
    }

    fn spawn_result_payload(mob_id: &MobId, result: &SpawnResult) -> serde_json::Value {
        let identity_str = result.agent_identity.to_string();
        json!({
            "agent_identity": result.agent_identity,
            "member_ref": meerkat_contracts::WireMemberRef::encode(mob_id.as_str(), &identity_str),
        })
    }

    fn map_mob_error(call: ToolCallView<'_>, error: MobError) -> ToolError {
        let message = format!("tool '{}' failed: {error}", call.name);
        match error.structured_data() {
            Some(data) => ToolError::execution_failed_with_data(message, data),
            None => ToolError::execution_failed(message),
        }
    }

    /// The refusal `error` the mob `handle` serves answered this call, as
    /// the calling agent is answered it: whole from a mob with no member
    /// tool audience, and from a mob that has one only when its type says
    /// that it names nothing but what the call names
    /// ([`crate::mob_refusal_for_agent`]). `named` are the members the call
    /// names by argument, which the tool asked the audience about before
    /// the mob, or which the call itself seats.
    fn map_mob_refusal(
        call: ToolCallView<'_>,
        handle: &MobHandle,
        named: &[&AgentIdentity],
        error: MobError,
    ) -> ToolError {
        Self::answer_mob_refusal(
            call,
            crate::mob_refusal_for_agent(
                call.name,
                handle.mob_id(),
                handle.has_member_tool_audience(),
                named,
                error,
            ),
        )
    }

    /// The tool error of a decided refusal: the mob's own refusal, or the
    /// fixed text with the refusal's class in its text and as `class` in
    /// its data when the refusal has one an agent may be told.
    fn answer_mob_refusal(call: ToolCallView<'_>, refusal: crate::AgentMobRefusal) -> ToolError {
        match refusal {
            crate::AgentMobRefusal::Whole(error) => Self::map_mob_error(call, error),
            crate::AgentMobRefusal::NotShown { class, retryable } => {
                let message = format!(
                    "tool '{}' failed: {}",
                    call.name,
                    crate::AgentMobRefusal::not_shown_text(class, retryable)
                );
                // The data holds the two typed facts kept of a refusal
                // that is not passed on, and nothing else of it.
                let mut data = serde_json::Map::new();
                if let Some(class) = class {
                    data.insert("class".to_string(), json!(class));
                }
                if retryable {
                    data.insert("retryable".to_string(), json!(true));
                }
                if data.is_empty() {
                    ToolError::execution_failed(message)
                } else {
                    ToolError::execution_failed_with_data(message, data.into())
                }
            }
        }
    }

    /// [`Self::map_mob_refusal`] for a refusal of the admission `admission`,
    /// which is answered as a text with no data.
    fn map_admission_refusal(
        tool_name: &str,
        admission: &str,
        handle: &MobHandle,
        error: MobError,
    ) -> ToolError {
        let refused = match crate::mob_refusal_for_agent(
            tool_name,
            handle.mob_id(),
            handle.has_member_tool_audience(),
            &[],
            error,
        ) {
            crate::AgentMobRefusal::Whole(error) => error.to_string(),
            crate::AgentMobRefusal::NotShown { class, retryable } => {
                crate::AgentMobRefusal::not_shown_text(class, retryable)
            }
        };
        ToolError::execution_failed(format!(
            "tool '{tool_name}' {admission} admission failed: {refused}"
        ))
    }

    /// A failure of this call on the mob `handle` serves whose form carries
    /// no typed refusal, as the calling agent is answered it: `text` from a
    /// mob with no member tool audience, the fixed text from a mob that has
    /// one ([`crate::mob_failure_text_for_agent`]).
    fn map_mob_failure_text(tool_name: &str, handle: &MobHandle, text: String) -> ToolError {
        ToolError::execution_failed(Self::mob_failure_text(tool_name, handle, text))
    }

    /// The text of [`Self::map_mob_failure_text`], for an answer that also
    /// carries data.
    fn mob_failure_text(tool_name: &str, handle: &MobHandle, text: String) -> String {
        crate::mob_failure_text_for_agent(
            tool_name,
            handle.mob_id(),
            handle.has_member_tool_audience(),
            text,
        )
    }

    /// The refusal of a create that the host could not admit because of a
    /// mob the call did not name: the creating session's provenance is
    /// not known while that mob's roster cannot be read. The agent is
    /// answered why, and not which mob that is; the refusal, which names
    /// the mob, is logged whole.
    fn map_unnamed_mob_refusal(tool_name: &str, error: &MobError) -> ToolError {
        tracing::warn!(
            tool = tool_name,
            error = %error,
            "an agent's create was refused because of a mob its call did not name; the \
             caller is answered the reason without that mob's id"
        );
        ToolError::execution_failed(format!(
            "tool '{tool_name}' failed: {}",
            crate::CREATOR_NOT_RECORDED
        ))
    }

    /// The refusal of a read that looks for this session's own seat across
    /// the mobs the state manages, before any mob is known. It can come
    /// from a mob the caller has nothing to do with, so it is answered
    /// whole only when its type says that it names nothing; otherwise it is
    /// logged whole and answered as a fixed text.
    fn map_seat_lookup_error(call: ToolCallView<'_>, error: MobError) -> ToolError {
        if crate::refusal_names_nothing(&error) {
            return Self::map_mob_error(call, error);
        }
        tracing::warn!(
            tool = call.name,
            error = %error,
            "an agent mob tool could not look up its session's seat; the caller is answered \
             a fixed text in place of this error"
        );
        ToolError::execution_failed(format!(
            "tool '{}' failed: the session's seat could not be looked up. The call can be \
             retried; the host's log has the cause.",
            call.name
        ))
    }

    fn map_destroy_error(call: ToolCallView<'_>, error: crate::MobMcpDestroyError) -> ToolError {
        match error {
            crate::MobMcpDestroyError::Incomplete { report } => {
                ToolError::execution_failed_with_data(
                    format!(
                        "tool '{}' failed: mob destroy incomplete: {}",
                        call.name,
                        crate::destroy_report_summary(&report)
                    ),
                    crate::MobMcpDestroyError::incomplete_error_data(&report),
                )
            }
            crate::MobMcpDestroyError::Mob(error) => Self::map_mob_error(call, error),
        }
    }

    fn map_bounded_member_run_error(
        call: ToolCallView<'_>,
        handle: &MobHandle,
        named: &[&AgentIdentity],
        error: meerkat_mob::BoundedMemberRunError,
    ) -> ToolError {
        match error {
            meerkat_mob::BoundedMemberRunError::Admission(error) => {
                Self::map_mob_refusal(call, handle, named, error)
            }
            other => Self::map_mob_failure_text(
                call.name,
                handle,
                format!(
                    "tool '{}' exact bounded child turn failed: {other}",
                    call.name
                ),
            ),
        }
    }

    /// The failure of a council, as the convener is answered it: whole when
    /// no source mob of its participants has a member tool audience
    /// (`guarded` is false), and otherwise logged whole and answered as the
    /// fixed text of [`crate::MOB_REFUSED`].
    fn map_council_error(
        call: ToolCallView<'_>,
        guarded: bool,
        error: TemporaryCouncilError,
    ) -> ToolError {
        ToolError::execution_failed(format!(
            "tool '{}' failed: {}",
            call.name,
            Self::council_failure_text(call.name, guarded, &error)
        ))
    }

    /// The text of a council's failure as its convener reads it, in the
    /// tool's answer and in a detached council's completion: the
    /// failure's own text, or the fixed text when a source mob of the
    /// participants has a member tool audience.
    fn council_failure_text(
        tool_name: &str,
        guarded: bool,
        error: &TemporaryCouncilError,
    ) -> String {
        if !guarded {
            return error.to_string();
        }
        tracing::warn!(
            tool = tool_name,
            error = %error,
            "a council over a mob with a member tool audience failed; the convener is \
             answered a fixed text in place of this failure"
        );
        crate::MOB_REFUSED.to_string()
    }

    fn authority_context_snapshot(&self) -> MobToolAuthorityContext {
        self.effective_authority
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// The operator authority this surface's session holds over the mob
    /// `handle` serves: the effective authority as the turn owner committed
    /// it, or, when that holds no manage scope over the mob's incarnation and
    /// the mob's creation record at that incarnation proves this session
    /// created the mob with its own `mob_create`
    /// ([`MobMcpState::session_is_recorded_creator`]), the effective
    /// authority with the creator's manage grant re-derived for that
    /// incarnation through the generated authority. A session's persisted
    /// authority binds no mob, so after a restart this is how a creator
    /// manages the mob it created. A mob a host created for the session is
    /// owned by it, not created by it, and gets no grant here. The
    /// re-derived grant serves this admission only and is derived again for
    /// the next one; nothing is written to the session. The creator's grant
    /// follows from its create capability, so it is re-derived only while
    /// the session may still create mobs: once its operator removes that
    /// capability, a restart leaves it no manage scope over the mobs it
    /// created.
    async fn authority_over(&self, mob_id: &MobId, handle: &MobHandle) -> MobToolAuthorityContext {
        let authority = self.authority_context_snapshot();
        if !authority.is_generated_authority_context()
            || !authority.can_create_mobs()
            || authority.can_manage_mob(mob_id.as_str(), handle.incarnation())
            || !self
                .state
                .session_is_recorded_creator(handle, &self.owner_bridge_session_id)
                .await
        {
            return authority;
        }
        match meerkat_runtime::mob_operator_authority::grant_manage_mob(
            &authority,
            mob_id.as_str(),
            handle.live_incarnation(),
        ) {
            Ok(granted) => granted,
            Err(error) => {
                tracing::warn!(
                    mob_id = %mob_id,
                    %error,
                    "generated mob operator authority rejected the creator's re-derived grant"
                );
                authority
            }
        }
    }

    async fn ensure_create_authority(&self, tool_name: &str) -> Result<(), ToolError> {
        // Pure observation extracted from the machine-minted operator-authority
        // projection (the create-mobs capability bit). MobMachine — not this
        // surface — decides the Allow/Deny verdict; we mirror it (Denied ->
        // access_denied). This operator-capability admission is not scoped to a
        // live mob, so it is resolved by a stateless MobMachine classification.
        // Fails closed.
        let can_create_mobs = self.authority_context_snapshot().can_create_mobs();
        let admission =
            meerkat_mob::mob_machine_create_mob_admission(can_create_mobs).map_err(|error| {
                ToolError::execution_failed(format!(
                    "tool '{tool_name}' create-mob admission failed: {error}"
                ))
            })?;
        match admission {
            meerkat_mob::CreateMobAdmission::Allowed => Ok(()),
            meerkat_mob::CreateMobAdmission::Denied => Err(ToolError::access_denied(tool_name)),
        }
    }

    async fn ensure_profile_mutation_authority(&self, tool_name: &str) -> Result<(), ToolError> {
        // Pure observation extracted from the machine-minted operator-authority
        // projection (the mutate-profiles capability bit). MobMachine — not this
        // surface — decides the Allow/Deny verdict; we mirror it (Denied ->
        // access_denied). This operator-capability admission is not scoped to a
        // live mob, so it is resolved by a stateless MobMachine classification.
        // Fails closed.
        let can_mutate_profiles = self.authority_context_snapshot().can_mutate_profiles();
        let admission = meerkat_mob::mob_machine_profile_mutation_admission(can_mutate_profiles)
            .map_err(|error| {
                ToolError::execution_failed(format!(
                    "tool '{tool_name}' profile-mutation admission failed: {error}"
                ))
            })?;
        match admission {
            meerkat_mob::ProfileMutationAdmission::Allowed => Ok(()),
            meerkat_mob::ProfileMutationAdmission::Denied => {
                Err(ToolError::access_denied(tool_name))
            }
        }
    }

    /// Capture the authenticated source's immutable creation facts, including
    /// when it delegates into another mob. Arguments never select the source.
    ///
    /// Creation facts are optional and confer no permission, so the outcome
    /// never changes spawn admission. A legitimately absent source and a
    /// failed read both record the child as unproven, but stay distinct: the
    /// failure is classified as a capture fault and traced at error level.
    async fn capture_creation_source(
        state: Arc<MobMcpState>,
        owner_bridge_session_id: SessionId,
    ) -> meerkat_mob::CreationSourceCapture {
        meerkat_mob::CreationSourceCapture::classify(
            Self::try_capture_creation_source(&state, &owner_bridge_session_id).await,
        )
    }

    async fn try_capture_creation_source(
        state: &MobMcpState,
        owner_bridge_session_id: &SessionId,
    ) -> Result<meerkat_mob::MemberCreationSourceWitness, meerkat_mob::MemberCreationError> {
        // A nonpersistent service may derive a metadata read through the
        // current session task, which is waiting for this tool. It has no
        // durable source authority to capture, so do not enter that read at
        // all. `supports_persistent_sessions` alone does not prove a durable
        // metadata authority (a host may run in-memory sessions under the
        // persistent mob contract), so the read itself goes through the
        // retained seam, which never derives from the live session.
        if !state.session_service().supports_persistent_sessions() {
            return Err(meerkat_mob::MemberCreationError::Absent(
                meerkat_mob::MemberCreationAbsence::NonDurableService,
            ));
        }
        let view = meerkat_mob::load_creation_source_metadata(
            state.session_service().as_ref(),
            owner_bridge_session_id,
        )
        .await?
        .ok_or(meerkat_mob::MemberCreationError::Unavailable(
            "source session metadata is missing",
        ))?;
        let Some(binding) = view.mob_member_binding() else {
            return Err(meerkat_mob::MemberCreationError::Absent(
                meerkat_mob::MemberCreationAbsence::SourceNotAMember,
            ));
        };
        let source = state
            .handle_for(&MobId::from(binding.mob_id.as_str()))
            .await?;
        source
            .capture_member_creation_source(owner_bridge_session_id)
            .await
    }

    /// The restriction a council source restriction puts on a council over
    /// `sources`, every one of which the existing admission has let through
    /// before this is asked.
    ///
    /// The restriction is an entry of the deny list (`council outside <mob>
    /// ...`) of an inline profile in the effective definition of the mob
    /// this surface's session is a member of, read under the profile its
    /// roster entry holds. A council with a source that entry does not name
    /// is refused with the answer the admission itself gives
    /// (`access_denied`), so a caller cannot tell the two apart; the host's
    /// log names the mob, the profile and the sources. A profile with no
    /// such entry is admitted as before. A lookup that fails refuses: the
    /// restriction is never skipped because it could not be read.
    ///
    /// A hosted roster speaks only for its own mob. An empty lookup leaves
    /// admission unchanged only if the session service also attests the exact
    /// live standalone actor. An absent member binding is not that evidence.
    /// A member must resolve to one current seat, even if its tools are served
    /// by another host. The binding identifies the owner, not the current role;
    /// the role is always read from that seat.
    ///
    /// The restriction is read when a council is convened. A council
    /// admitted before the mob's definition changed keeps running, and its
    /// recovery does not read the restriction again.
    ///
    /// It can only refuse. It reads the convener's own mob and the ids of
    /// the source mobs; no member, role or roster fact of a source mob.
    ///
    /// The refusal is composed here, after MobMachine's own verdict for
    /// every source, and is not a machine verdict: the machine has no
    /// input for a profile's deny list.
    async fn ensure_council_source_restriction_admits(
        &self,
        call: ToolCallView<'_>,
        sources: &[MobId],
    ) -> Result<(), ToolError> {
        let caller = self.tool_caller().await.map_err(|error| match error {
            ToolCallerLookupError::Lookup(error) => Self::map_seat_lookup_error(call, error),
            _ => ToolError::access_denied(call.name),
        })?;
        let ToolCaller::Member(ToolCallerMember { handle, seat, role }) = caller else {
            return Ok(()); // A verified standalone actor has no member profile.
        };
        let outside = handle
            .definition()
            .council_sources_outside_restriction(&role, sources);
        if outside.is_empty() {
            return Ok(());
        }
        tracing::warn!(
            tool = call.name,
            mob_id = seat.mob_id.as_str(),
            profile = role.as_str(),
            sources = ?outside,
            "a council is refused: the council source restriction of the convener's profile \
             does not name these source mobs"
        );
        Err(ToolError::access_denied(call.name))
    }

    /// Never queue a metadata export on the caller: it can be waiting for this
    /// tool. A factory binding identifies the mob to look for. Without one,
    /// the retained reader may still name it, for instance after seating.
    async fn tool_caller(&self) -> Result<ToolCaller, ToolCallerLookupError> {
        use crate::MemberLookupBinding;
        use meerkat_core::service::{MobToolSnapshotContext, SessionBuildIntent};

        let session = &self.owner_bridge_session_id;
        let (built_member, may_read_mint, built_under_this_id) = match &self.snapshot_context {
            MobToolSnapshotContext::ParentOwned(authority) => {
                let (built_session, intent, binding) = authority.session_member_binding();
                if built_session != session {
                    return Err(ToolCallerLookupError::Unverified);
                }
                (binding, matches!(intent, SessionBuildIntent::Mint), true)
            }
            _ => (None, true, false),
        };
        let service = self.state.session_service();
        let retained = match service.load_retained_session_metadata(session).await {
            Ok(view) => view,
            Err(SessionError::Unsupported(_)) => None,
            Err(error) => return Err(ToolCallerLookupError::Metadata(error)),
        };
        let owner = retained_tool_member_hint(session, built_member, retained.as_ref())?.map_or(
            MemberLookupBinding::Unavailable,
            MemberLookupBinding::Member,
        );
        // What says the session is no member's: the factory built it under
        // this id and named no member (a build that resumes a session takes
        // the member its stored metadata names), or its stored metadata is
        // read here and names none. An id on a surface that nothing built,
        // with nothing stored under it, is neither.
        let known_as_no_member = matches!(owner, MemberLookupBinding::Unavailable)
            && (built_under_this_id
                || retained
                    .as_ref()
                    .is_some_and(|view| view.session_metadata.is_some()));
        let mint = if matches!(owner, MemberLookupBinding::Unavailable) && may_read_mint {
            service.standalone_tool_caller_actor(session).await
        } else {
            None
        };
        let owner = match mint.as_ref() {
            Some(actor) => MemberLookupBinding::Standalone(actor),
            None if known_as_no_member => MemberLookupBinding::NoMemberNamed,
            None => owner,
        };
        // Where a complete read of the hosted rosters seats the session
        // nowhere and nothing names a member, that fact decides: the session
        // is no member's, or nothing is known of it.
        match self.seated_tool_caller(owner).await? {
            Some(caller) => Ok(caller),
            None if known_as_no_member => Err(ToolCallerLookupError::NoMember),
            None => Err(ToolCallerLookupError::Unverified),
        }
    }

    /// The member seat or the attested standalone actor `owner` names, read
    /// again on the hosted rosters. `None` only where that read is complete,
    /// seats the session nowhere, and `owner` names no member: nothing hosted
    /// here holds the session, which alone says nothing of whose it is. A
    /// member `owner` names whose seat is not found is unverified, never
    /// `None`.
    async fn seated_tool_caller(
        &self,
        owner: crate::MemberLookupBinding<'_>,
    ) -> Result<Option<ToolCaller>, ToolCallerLookupError> {
        let session = &self.owner_bridge_session_id;
        let matches = self
            .state
            .session_member_matches_with_binding(session, owner)
            .await
            .map_err(ToolCallerLookupError::Lookup)?;
        if matches.is_empty()
            && let crate::MemberLookupBinding::Standalone(actor) = owner
            && actor.session_id() == session
            && self
                .state
                .session_service()
                .standalone_tool_caller_actor(session)
                .await
                .as_ref()
                == Some(actor)
            && actor.is_current_standalone_mint()
        {
            return Ok(Some(ToolCaller::Standalone));
        }
        if matches.is_empty() && !matches!(owner, crate::MemberLookupBinding::Member(_)) {
            return Ok(None);
        }
        let [seat] = <[_; 1]>::try_from(matches).map_err(|_| ToolCallerLookupError::Unverified)?;
        if let crate::MemberLookupBinding::Member(binding) = owner
            && (binding.mob_id != seat.mob_id.as_str() || binding.member != seat.identity.as_str())
        {
            return Err(ToolCallerLookupError::Unverified);
        }
        #[cfg(test)]
        self.state.park_at("spawn ceiling: the seat is read").await;
        let handle = self
            .bound_own_handle(&seat.mob_id)
            .await
            .map_err(ToolCallerLookupError::Bind)?;
        if handle.incarnation() != seat.incarnation {
            return Err(ToolCallerLookupError::Unverified);
        }
        let role = handle
            .roster()
            .await
            .find_by_bridge_session_id(session)
            .filter(|entry| {
                entry.agent_identity == seat.identity && entry.generation == seat.generation
            })
            .map(|entry| entry.role.clone())
            .ok_or(ToolCallerLookupError::Unverified)?;
        Ok(Some(ToolCaller::Member(ToolCallerMember {
            handle,
            seat,
            role,
        })))
    }

    /// The member this surface's session is bound to in the mob `handle`
    /// serves, if any. Resolved from that mob's roster and the session
    /// binding, never from arguments or from the mob id again.
    async fn caller_identity_in(&self, handle: &MobHandle) -> Option<AgentIdentity> {
        handle
            .roster()
            .await
            .find_by_bridge_session_id(&self.owner_bridge_session_id)
            .map(|entry| entry.agent_identity.clone())
    }

    /// Admission to observe or retire one member: manage scope over the mob,
    /// or durable spawner provenance naming the calling member. MobMachine
    /// decides; this mirrors its verdict (Denied -> access_denied).
    ///
    /// Target presence is observed first (#1234): a member with no roster
    /// entry is typed `member_retired` (durable retirement record) or
    /// `member_not_found` for every caller, so access_denied only ever means
    /// a present member the caller does not own.
    ///
    /// Answers the handle the call was admitted against: the call acts
    /// through it and never resolves the mob id again, so a mob created
    /// under the id after this admission is never touched.
    async fn ensure_owned_member_authority(
        &self,
        tool_name: &str,
        mob_id: &MobId,
        target: &AgentIdentity,
    ) -> Result<MobHandle, ToolError> {
        // Manage scope is observed for the incarnation of the mob this call
        // resolved: a grant for an earlier mob under the id does not match.
        let handle = self.bound_handle(mob_id).await.map_err(|refusal| {
            Self::map_lookup_refusal(tool_name, Some("member admission"), mob_id, refusal)
        })?;
        // A member the mob's host hides from the caller's member tools is
        // answered as a name the mob does not hold, whatever the caller's
        // scope and before its ownership of the target is looked at:
        // nothing is read from the member or done to it.
        let caller = self.caller_identity_in(&handle).await;
        if !handle
            .members_hidden_from(caller.as_ref(), std::slice::from_ref(target))
            .await
            .is_empty()
        {
            return Err(
                meerkat_mob::MemberTargetAbsence::NotFound.to_tool_error(tool_name, mob_id, target)
            );
        }
        let can_manage_mob = self
            .authority_over(mob_id, &handle)
            .await
            .can_manage_mob(mob_id.as_str(), handle.incarnation());
        let caller = if can_manage_mob { None } else { caller };
        match handle
            .resolve_owned_member_target_admission(can_manage_mob, caller.as_ref(), target)
            .await
            .map_err(|error| Self::map_admission_refusal(tool_name, "member", &handle, error))?
        {
            meerkat_mob::OwnedMemberTargetAdmission::Allowed => Ok(handle),
            meerkat_mob::OwnedMemberTargetAdmission::Denied => {
                Err(ToolError::access_denied(tool_name))
            }
            meerkat_mob::OwnedMemberTargetAdmission::Absent(absence) => {
                Err(absence.to_tool_error(tool_name, mob_id, target))
            }
        }
    }

    /// Resolve the mob once and admit the call against it. Answers the
    /// admitted handle: the call acts through it and never resolves the mob
    /// id again, so a mob created under the id after this admission is
    /// never touched.
    async fn ensure_mob_scope_authority(
        &self,
        tool_name: &str,
        mob_id: &MobId,
    ) -> Result<MobHandle, ToolError> {
        let handle = self.bound_handle(mob_id).await.map_err(|refusal| {
            Self::map_lookup_refusal(tool_name, Some("current-mob admission"), mob_id, refusal)
        })?;
        if self
            .current_mob_admission(tool_name, mob_id, &handle)
            .await?
        {
            Ok(handle)
        } else {
            Err(ToolError::access_denied(tool_name))
        }
    }

    /// Whether the operator may manage the mob `handle` serves.
    async fn current_mob_admission(
        &self,
        tool_name: &str,
        mob_id: &MobId,
        handle: &MobHandle,
    ) -> Result<bool, ToolError> {
        // Pure observation extracted from the machine-owned operator-scope
        // projection, for the incarnation of the mob this call resolved.
        // MobMachine - not this surface - decides the Allow/Deny verdict; we
        // mirror it (Denied -> access_denied). Fails closed.
        let can_manage_mob = self
            .authority_over(mob_id, handle)
            .await
            .can_manage_mob(mob_id.as_str(), handle.incarnation());
        let admission = handle
            .resolve_current_mob_admission(can_manage_mob)
            .await
            .map_err(|error| {
                Self::map_admission_refusal(tool_name, "current-mob", handle, error)
            })?;
        Ok(matches!(
            admission,
            meerkat_mob::CurrentMobAdmission::Allowed
        ))
    }

    /// Whether this surface's caller may view the mob `handle` serves, for
    /// a standing it asked for: the question a composed standing asks of
    /// every mob it would read (the mob that was asked about and the mobs
    /// below it), before the mob is observed.
    ///
    /// The caller may view a mob it could read with its own tools: it
    /// manages the mob as it runs now (the admission `mob_list` and
    /// `mob_list_members` apply: [`Self::authority_over`] and MobMachine's
    /// verdict), and the mob's host hides none of the mob's members from
    /// the caller's member tools. Nothing is granted here and nothing is
    /// kept; a refusal of either read answers `false`.
    ///
    /// The mob's actor is asked nothing for it. MobMachine's verdict is
    /// taken from its stateless classification
    /// ([`meerkat_mob::mob_machine_current_mob_admission`]), which is the
    /// verdict the mob's own machine gives in every phase, and the rest is
    /// read from the caller's authority, the mob's creation record and its
    /// roster. So a mob the caller may not view is never waited on: how
    /// long its actor takes to answer, or whether it answers at all,
    /// cannot show in the caller's answer.
    pub(crate) async fn may_view_for_standing(&self, mob_id: &MobId, handle: &MobHandle) -> bool {
        let handle = handle.clone().with_command_authority(
            meerkat_mob::CommandAuthority::principal_for_agent(self.control_principal.clone()),
        );
        let can_manage_mob = self
            .authority_over(mob_id, &handle)
            .await
            .can_manage_mob(mob_id.as_str(), handle.incarnation());
        if !matches!(
            meerkat_mob::mob_machine_current_mob_admission(can_manage_mob),
            Ok(meerkat_mob::CurrentMobAdmission::Allowed)
        ) {
            return false;
        }
        if !handle.has_member_tool_audience() {
            return true;
        }
        let roster = handle.roster().await;
        let caller = roster
            .find_by_bridge_session_id(&self.owner_bridge_session_id)
            .map(|entry| entry.agent_identity.clone());
        let members: Vec<AgentIdentity> = roster
            .list()
            .map(|entry| entry.agent_identity.clone())
            .collect();
        handle
            .members_hidden_from(caller.as_ref(), &members)
            .await
            .is_empty()
    }

    /// Answers the handle the spawn was admitted against: the spawn acts
    /// through it and never resolves the mob id again.
    async fn ensure_spawn_member_scope(
        &self,
        tool_name: &str,
        mob_id: &MobId,
        args: &SpawnMemberArgs,
    ) -> Result<MobHandle, ToolError> {
        // RAW, atomic observations extracted from the machine-owned
        // operator-scope projection and the typed spawn args, fed WITHOUT
        // pre-composing them. MobMachine — not this surface — owns the
        // privileged-argument SET membership policy (which args are privileged)
        // and the `manage_scope || profile_scope_contains` disjunction, and
        // composes the Allow/Deny admission verdict; we mirror it. We extract
        // each arg's pure `.is_some()` presence and the raw per-profile scope
        // set membership; args this surface's spawn tool does not accept stay
        // `false`.
        let handle = self.bound_handle(mob_id).await.map_err(|refusal| {
            Self::map_lookup_refusal(tool_name, Some("spawn-member admission"), mob_id, refusal)
        })?;
        let incarnation = handle.incarnation();
        let authority = self.authority_over(mob_id, &handle).await;
        let observations = meerkat_mob::SpawnMemberAdmissionObservations {
            manage_scope_present: authority.can_manage_mob(mob_id.as_str(), incarnation),
            profile_scope_contains: authority.spawn_profile_scope_contains(
                mob_id.as_str(),
                incarnation,
                &args.profile,
            ),
            runtime_mode_present: args.runtime_mode.is_some(),
            backend_present: args.backend.is_some(),
            tooling_present: args.tooling.is_some(),
            auth_binding_present: args.auth_binding.is_some(),
            ..meerkat_mob::SpawnMemberAdmissionObservations::default()
        };
        let admission = handle
            .resolve_spawn_member_admission(observations)
            .await
            .map_err(|error| {
                Self::map_admission_refusal(tool_name, "spawn-member", &handle, error)
            })?;
        match admission {
            meerkat_mob::SpawnMemberAdmission::Allowed => Ok(handle),
            meerkat_mob::SpawnMemberAdmission::Denied => Err(ToolError::access_denied(tool_name)),
        }
    }

    /// The names kept from a child this session spawns under a ceiling of
    /// its own visible tools: every tool a row of the identity store could
    /// give the session's member beyond its profile, whatever the row
    /// names at the spawn ([`MobHandle::tool_names_kept_from_a_child_of`]).
    /// A tool choice is the one identity's: the ceiling of a child it
    /// spawns is what its profile gives, also where the row handed a tool
    /// back and the member still runs on its earlier build. None for a
    /// session that is no mob member's (a standalone actor its service
    /// attests, or a session whose build or stored metadata names no member
    /// and that no hosted mob seats, such as a standalone session a host
    /// resumed), and for a member whose identity has no row in the identity
    /// store.
    ///
    /// Refused, typed (`spawn_tool_ceiling_not_known`), when the session's
    /// seat, its mob, its row or its profile cannot be read, and when
    /// nothing says whose a session is that no roster seats (an id on a
    /// surface no factory build made, with nothing stored under it): what a
    /// row could give beyond the profile is then not known, and a child is
    /// not given the session's whole visible set in its place. The cause is
    /// logged whole and the caller is answered a fixed text.
    async fn tool_names_beyond_own_profile(
        &self,
    ) -> Result<std::collections::HashSet<String>, ToolError> {
        let not_known = |cause: &dyn std::fmt::Display| {
            tracing::warn!(
                session = %self.owner_bridge_session_id,
                cause = %cause,
                "a spawn's tool ceiling could not be read: the tools the spawning member has \
                 beyond its profile are not known; the spawn is refused"
            );
            ToolError::execution_failed_with_data(
                "the spawn was refused: the tools this member has beyond its profile could not \
                 be read, so the child's tool ceiling is not known. The call can be retried; \
                 the host's log has the cause.",
                serde_json::json!({ "kind": "spawn_tool_ceiling_not_known" }),
            )
        };
        let caller = match self.tool_caller().await {
            Ok(caller) => caller,
            // The session is no member's: no identity row is its own, as
            // for the standalone actor below. This read asks only what a
            // row could add; who may convene a council is asked elsewhere,
            // and is not answered by this.
            Err(ToolCallerLookupError::NoMember) => {
                return Ok(std::collections::HashSet::new());
            }
            Err(error) => return Err(not_known(&error)),
        };
        let ToolCaller::Member(ToolCallerMember { handle, seat, .. }) = caller else {
            // No identity row belongs to a verified standalone actor. The
            // parent's actual tool scope and the requested overlays still cap the child.
            return Ok(std::collections::HashSet::new());
        };
        let names = handle
            .tool_names_kept_from_a_child_of(&seat.identity)
            .await
            .map_err(|error| not_known(&error))?;
        // The row and profile reads can yield. Do not hand on a ceiling read
        // from the next member that took this identity in the meantime.
        if handle
            .member_of_session(&self.owner_bridge_session_id)
            .await
            != Some((seat.identity, seat.generation))
        {
            return Err(not_known(&ToolCallerLookupError::Unverified));
        }
        Ok(names.into_iter().map(String::from).collect())
    }

    /// The deny set of a child's inherited ceiling: the call's own
    /// `deny_overlay` and `beyond_profile`, the names a row of the identity
    /// store could give the spawning member beyond its profile.
    fn ceiling_deny_set(
        deny_overlay: Option<&Vec<String>>,
        beyond_profile: std::collections::HashSet<String>,
    ) -> Option<std::collections::HashSet<String>> {
        let mut deny = beyond_profile;
        deny.extend(deny_overlay.into_iter().flatten().cloned());
        (deny_overlay.is_some() || !deny.is_empty()).then_some(deny)
    }

    /// Resolve spawn tooling into inherited tool filter and optional override profile.
    ///
    /// - `InheritParent`: snapshot parent's visible tools, apply overlays
    /// - `Minimal`: only comms tools (send, send_message, reply_to_peer,
    ///   send_request, send_response, peers, acknowledge_arrival)
    /// - `Profile`: resolve the profile from inline/realm source; the
    ///   profile decides what the child mounts, and the parent's visible
    ///   tools (with any overlays) cap what it may dispatch, so a
    ///   profile-sourced child never gains a tool its parent cannot see
    ///
    /// The parent's visible tools are a ceiling of what its profile gives:
    /// a tool only a row of the identity store could give the parent is
    /// kept out of the snapshot, whatever the row names at the spawn, for
    /// `InheritParent` and for `Profile`
    /// alike ([`Self::tool_names_beyond_own_profile`]).
    async fn resolve_spawn_tooling(
        &self,
        tooling: &meerkat_mob::SpawnTooling,
    ) -> Result<ResolvedSpawnTooling, ToolError> {
        match tooling {
            meerkat_mob::SpawnTooling::InheritParent {
                allow_overlay,
                deny_overlay,
            } => {
                let provider = match &self.snapshot_context {
                    meerkat_core::service::MobToolSnapshotContext::ParentOwned(p) => p,
                    meerkat_core::service::MobToolSnapshotContext::Standalone => {
                        return Err(ToolError::execution_failed(
                            "InheritParent tooling requires a parent tool scope (ParentOwned context), \
                             but this agent is running in Standalone mode",
                        ));
                    }
                };
                let allow_set = allow_overlay.as_ref().map(|v| {
                    v.iter()
                        .cloned()
                        .collect::<std::collections::HashSet<String>>()
                });
                let deny_set = Self::ceiling_deny_set(
                    deny_overlay.as_ref(),
                    self.tool_names_beyond_own_profile().await?,
                );
                let filter = provider
                    .authorize_inherited_tool_visibility_with_overlays(
                        allow_set.as_ref(),
                        deny_set.as_ref(),
                    )
                    .map_err(|err| {
                        ToolError::execution_failed(format!(
                            "parent tool visibility inheritance requires tool provenance witnesses: {err}"
                        ))
                    })?;
                Ok(ResolvedSpawnTooling {
                    inherited_tool_filter: Some(filter),
                    override_profile: None,
                })
            }
            meerkat_mob::SpawnTooling::Minimal => {
                let provider = match &self.snapshot_context {
                    meerkat_core::service::MobToolSnapshotContext::ParentOwned(p) => p,
                    meerkat_core::service::MobToolSnapshotContext::Standalone => {
                        return Err(ToolError::execution_failed(
                            "Minimal tooling requires a parent tool scope (ParentOwned context), \
                             but this agent is running in Standalone mode",
                        ));
                    }
                };
                let comms_tools: std::collections::HashSet<String> = [
                    "send",
                    "send_message",
                    "reply_to_peer",
                    "send_request",
                    "send_response",
                    "peers",
                    "acknowledge_arrival",
                    "send_status",
                ]
                .into_iter()
                .map(String::from)
                .collect();
                let filter = provider
                    .authorize_inherited_tool_visibility_with_overlays(Some(&comms_tools), None)
                    .map_err(|err| {
                        ToolError::execution_failed(format!(
                            "minimal tool visibility inheritance requires tool provenance witnesses: {err}"
                        ))
                    })?;
                Ok(ResolvedSpawnTooling {
                    inherited_tool_filter: Some(filter),
                    override_profile: None,
                })
            }
            meerkat_mob::SpawnTooling::Profile {
                source,
                allow_overlay,
                deny_overlay,
            } => {
                // Profile mode: resolve the profile from inline or realm source.
                let resolved_profile = match source.as_ref() {
                    meerkat_mob::ProfileSource::Inline(profile) => profile.clone(),
                    meerkat_mob::ProfileSource::RealmProfile { name } => {
                        let store = self
                            .state
                            .realm_profile_store()
                            .ok_or_else(|| {
                                ToolError::execution_failed(
                                    "Profile tooling with RealmProfile source requires a realm profile store",
                                )
                            })?;
                        Box::new(
                            store
                                .get(name)
                                .await
                                .map_err(|e| {
                                    ToolError::execution_failed(format!(
                                        "failed to resolve realm profile '{name}': {e}"
                                    ))
                                })?
                                .ok_or_else(|| {
                                    ToolError::execution_failed(format!(
                                        "realm profile '{name}' not found"
                                    ))
                                })?
                                .profile,
                        )
                    }
                };

                // The profile's ToolConfig decides what the child mounts
                // (builtins, shell, etc.) through build_agent_config(). The
                // parent's visible tools, narrowed by any overlays, become the
                // inherited filter on session metadata: an immutable ceiling
                // on what the child may dispatch, so a profile cannot switch
                // on a tool its parent cannot use.
                let provider = match &self.snapshot_context {
                    meerkat_core::service::MobToolSnapshotContext::ParentOwned(p) => p,
                    meerkat_core::service::MobToolSnapshotContext::Standalone => {
                        return Err(ToolError::execution_failed(
                            "Profile tooling requires a parent tool scope (ParentOwned context), \
                             because the child is narrowed to the parent's visible tools, \
                             but this agent is running in Standalone mode",
                        ));
                    }
                };
                let allow_set = allow_overlay.as_ref().map(|v| {
                    v.iter()
                        .cloned()
                        .collect::<std::collections::HashSet<String>>()
                });
                let deny_set = Self::ceiling_deny_set(
                    deny_overlay.as_ref(),
                    self.tool_names_beyond_own_profile().await?,
                );
                let inherited_tool_filter = provider
                    .authorize_inherited_tool_visibility_with_overlays(
                        allow_set.as_ref(),
                        deny_set.as_ref(),
                    )
                    .map_err(|err| {
                        ToolError::execution_failed(format!(
                            "profile tool visibility inheritance requires tool provenance witnesses: {err}"
                        ))
                    })?;

                Ok(ResolvedSpawnTooling {
                    inherited_tool_filter: Some(inherited_tool_filter),
                    override_profile: Some(*resolved_profile),
                })
            }
        }
    }

    /// Resolve the spawned child's effective tool access policy.
    ///
    /// Factory-built surfaces resolve from their immutable composition
    /// authority. Legacy public constructors retain their metadata-read
    /// behavior, but that branch stays erased so it cannot inflate the
    /// factory spawn future or re-enter a factory-owned live parent.
    #[inline(never)]
    fn resolve_child_tool_access_policy_boxed<'a>(
        &'a self,
        tool_name: &'a str,
        requested: Option<meerkat_core::ops::ToolAccessPolicy>,
    ) -> AgentOperationFuture<'a, Result<Option<meerkat_core::ops::ToolAccessPolicy>, ToolError>>
    {
        // Preserve the historical explicit-policy fast path: an admitted
        // AllowList/DenyList never needs parent metadata.
        if matches!(
            requested.as_ref(),
            Some(
                meerkat_core::ops::ToolAccessPolicy::AllowList(_)
                    | meerkat_core::ops::ToolAccessPolicy::DenyList(_)
            )
        ) {
            return Box::pin(std::future::ready(Ok(requested)));
        }

        match &self.parent_tool_access_policy_source {
            ParentToolAccessPolicySource::Resolved(parent_effective) => {
                let result = if matches!(
                    parent_effective,
                    Some(meerkat_core::ops::ToolAccessPolicy::Inherit)
                ) {
                    Err(ToolError::execution_failed(format!(
                        "tool '{tool_name}' parent tool access policy was not resolved at build"
                    )))
                } else {
                    Ok(effective_child_tool_access_policy(
                        requested,
                        parent_effective.clone(),
                    ))
                };
                Box::pin(std::future::ready(result))
            }
            ParentToolAccessPolicySource::LegacySessionMetadata => {
                self.resolve_child_tool_access_policy_from_metadata_boxed(tool_name, requested)
            }
        }
    }

    #[inline(never)]
    fn resolve_child_tool_access_policy_from_metadata_boxed<'a>(
        &'a self,
        tool_name: &'a str,
        requested: Option<meerkat_core::ops::ToolAccessPolicy>,
    ) -> AgentOperationFuture<'a, Result<Option<meerkat_core::ops::ToolAccessPolicy>, ToolError>>
    {
        Box::pin(async move {
            let parent_view = self
                .state
                .session_service()
                .load_persisted_session_metadata(&self.owner_bridge_session_id)
                .await
                .map_err(|error| {
                    ToolError::execution_failed(format!(
                        "tool '{tool_name}' parent tool access policy read failed; \
                         refusing to resolve the child tool access policy: {error}"
                    ))
                })?;
            let parent_effective = parent_view
                .and_then(|view| view.session_metadata)
                .and_then(|metadata| metadata.tooling.tool_access_policy);
            Ok(effective_child_tool_access_policy(
                requested,
                parent_effective,
            ))
        })
    }

    async fn record_successful_operator_action(
        &self,
        handle: &meerkat_mob::MobHandle,
        tool_name: &str,
    ) {
        let authority_context = self.authority_context_snapshot();
        if let Err(error) = handle
            .record_operator_action_provenance(tool_name, &authority_context)
            .await
        {
            tracing::warn!(
                tool_name,
                mob_id = %handle.definition().id,
                error = %error,
                "agent mob operator provenance projection append failed"
            );
        }
    }

    // grant_exact_mob_scope_after_create removed — generated mob authority
    // returns a replacement context as a typed session effect. The turn owner
    // (agent loop) commits that projection to session build_state.
    // No re-entrant session service call from inside tool dispatch.

    /// Get or create the implicit mob for this agent's session, on the route
    /// the session runs on when the call runs ([`Self::current_route`]).
    ///
    /// Returns (mob_id, first_delegate) where first_delegate is true if the
    /// mob was just created, which includes replacing a mob whose route the
    /// session has left.
    async fn ensure_implicit_mob(&self) -> Result<(MobId, bool), MobError> {
        let route = self.current_route().await?;
        let cached_mob_id = self.cached_implicit_mob_id.read().await.clone();
        let (mob_id, first_delegate) = self
            .state
            .ensure_implicit_mob_on_route(
                &self.owner_bridge_session_id.to_string(),
                &route.model,
                route.provider,
                route.self_hosted_server_id.as_deref(),
                route.auth_binding.as_ref(),
                cached_mob_id.as_ref(),
            )
            .await?;

        let mut cache = self.cached_implicit_mob_id.write().await;
        *cache = Some(mob_id.clone());

        Ok((mob_id, first_delegate))
    }

    /// The route the session runs on now: the model, provider, self-hosted
    /// server and auth binding of the LLM identity its durable metadata
    /// records. A turn that names another identity switches the session in
    /// place and commits it before the turn runs, so a `delegate` after such
    /// a switch, in the same turn or a later one, runs its helper where the
    /// session runs, on the session's credentials.
    ///
    /// The read goes through the service's retained metadata, never through
    /// the session's own task, which is waiting for this tool. A session the
    /// service has recorded no metadata for yet has not switched in place (a
    /// switch commits the session first), so the route it was built with is
    /// still its route. A service that keeps no retained metadata (the
    /// ephemeral session service) answers `Unsupported`: its sessions
    /// delegate on the route they were built with, without a binding, even
    /// after a switch. Any other failed read refuses the delegate rather than
    /// guess the route.
    async fn current_route(&self) -> Result<DelegateRoute, MobError> {
        let service = self.state.session_service();
        let session_id = self.owner_bridge_session_id.clone();
        let recorded = meerkat_runtime::stack_relief::relieve_caller_stack(move || async move {
            service.load_retained_session_metadata(&session_id).await
        })
        .await;
        let metadata = match recorded {
            Ok(view) => view.and_then(|view| view.session_metadata),
            Err(meerkat_core::service::SessionError::Unsupported(_)) => None,
            Err(error) => return Err(MobError::SessionError(error)),
        };
        Ok(match metadata {
            Some(metadata) => {
                let identity = metadata.llm_identity();
                DelegateRoute {
                    model: identity.model,
                    provider: Some(identity.provider),
                    self_hosted_server_id: identity.self_hosted_server_id,
                    auth_binding: identity.auth_binding,
                }
            }
            None => DelegateRoute {
                model: self.model.clone(),
                provider: self.provider,
                self_hosted_server_id: self.self_hosted_server_id.clone(),
                auth_binding: None,
            },
        })
    }

    /// The authority grant a delegate returns for its session's implicit mob
    /// `handle` (already checked to be that session's own): a typed effect
    /// for the turn owner to merge and commit, with no re-entrant session
    /// service call. It names the incarnation the implicit mob runs at now,
    /// and is emitted whenever that incarnation is not in scope already, not
    /// only when the delegate created the mob: a prior failed delegate may
    /// have created it without the grant being applied, a resumed session
    /// holds no grant from before, and a model change replaces the mob with a
    /// new incarnation.
    fn implicit_mob_grant_effects(
        &self,
        tool_name: &str,
        mob_id: &MobId,
        handle: &MobHandle,
    ) -> Result<Vec<meerkat_core::SessionEffect>, ToolError> {
        let incarnation = handle.incarnation();
        let authority_context = self.authority_context_snapshot();
        if authority_context.can_manage_mob(mob_id.as_str(), incarnation) {
            return Ok(Vec::new());
        }
        let authority_context = meerkat_runtime::mob_operator_authority::grant_manage_mob(
            &authority_context,
            mob_id.as_str(),
            handle.live_incarnation(),
        )
        .map_err(|error| {
            ToolError::execution_failed(format!(
                "{tool_name}: generated mob operator authority rejected implicit mob grant: {error}"
            ))
        })?;
        Ok(vec![
            meerkat_core::SessionEffect::ReplaceMobToolAuthorityContext { authority_context },
        ])
    }

    /// Whether `handle` serves the implicit delegation mob of
    /// `owner_bridge_session_id`: its owner-bridge record marks it implicit
    /// and names that session. Only the implicit-mob create writes such a
    /// record (an agent's `mob_create` never does), so a mob another caller
    /// registered under the implicit id is not the session's own.
    pub(crate) fn is_implicit_mob_of(
        handle: &MobHandle,
        owner_bridge_session_id: &SessionId,
    ) -> bool {
        handle
            .owner_bridge_session_lifecycle_authority()
            .is_some_and(|authority| {
                authority.implicit_delegation_mob
                    && authority.bridge_session_id == *owner_bridge_session_id
            })
    }

    async fn dispatch_delegate(
        &self,
        call: ToolCallView<'_>,
        objective_id: Option<meerkat_core::interaction::ObjectiveId>,
        bound: Option<DelegateCallBound>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        // The wait counts from the call's entry into the tool.
        let entered = bound.map_or_else(meerkat_core::time_compat::Instant::now, |bound| {
            bound.entered
        });
        self.ensure_create_authority(call.name).await?;
        let args: DelegateArgs = call
            .parse_args()
            .map_err(|e| ToolError::invalid_arguments(call.name, e.to_string()))?;
        let result_spec = BoundedResultSpec::new(&args.result_label, args.max_text_bytes)
            .map_err(|error| ToolError::invalid_arguments(call.name, error.to_string()))?;

        // Build spawn identity before any implicit-mob mutation. The tool
        // surface must not create durable mob state for a request that has not
        // supplied its substrate-owned member identity.
        let Some(member_id) = args.member_id else {
            return Err(ToolError::invalid_arguments(
                call.name,
                "delegate requires member_id; the tool surface does not allocate member identity",
            ));
        };
        let requested_max_run = match args.max_run_secs {
            Some(0) => {
                return Err(ToolError::invalid_arguments(
                    call.name,
                    "max_run_secs must be at least 1 when set; omit it to wait as long as the \
                     call may",
                ));
            }
            Some(secs) => Some(std::time::Duration::from_secs(secs)),
            None => None,
        };
        let outside = bound.and_then(|bound| bound.outside);
        let spent = bound.map_or(std::time::Duration::ZERO, |bound| {
            bound.spent_before_entry()
        });
        // A nested call: this session is itself a delegate's helper, and
        // what that delegate has left is the narrowest bound of this call.
        // When it leaves this call less than the floor, the call is refused
        // here, before a mob is made or a helper is seated: its own helper
        // would have no room to do work and report.
        if let Some(left) = DelegateWait::allowed(outside, spent)
            && left < DELEGATE_NESTED_WAIT_FLOOR
            && bound.is_some_and(|bound| bound.narrowed_by_caller())
        {
            return Err(Self::delegate_refused_under_caller(
                call.name,
                &AgentIdentity::from(member_id),
                left,
            ));
        }
        let Some(wait) = DelegateWait::derive(requested_max_run, outside, spent) else {
            // The call reached the tool with nothing of its outside bound
            // left to wait in. Like a call admitted after its deadline, it
            // times out here, before any helper or mob is made.
            return Err(ToolError::timeout(
                call.name,
                outside.map_or(0, |outside| {
                    u64::try_from(outside.as_millis()).unwrap_or(u64::MAX)
                }),
            ));
        };
        let identity = AgentIdentity::from(member_id);
        // Decode the tooling through the public profile contract before any
        // implicit-mob mutation; default to InheritParent for delegates.
        let tooling = args
            .tooling
            .map(SpawnToolingInput::decode)
            .transpose()
            .map_err(|e| ToolError::invalid_arguments(call.name, e))?
            .unwrap_or(meerkat_mob::SpawnTooling::InheritParent {
                allow_overlay: None,
                deny_overlay: None,
            });
        // A delegate helper runs in a child mob under the host's child policy;
        // refuse before the implicit mob is created, as mob_create does.
        self.state
            .admit_child_tool_policy()
            .map_err(Self::child_policy_denial)?;

        // The tool owns the call's deadline, so nothing outside it bounds
        // the steps before the helper's run: they count against the call's
        // wait, and a step that stalls (the implicit mob's creation, here)
        // answers `timeout` when the wait is used up.
        let Ok(created) =
            tokio::time::timeout(wait.remaining(entered), self.ensure_implicit_mob()).await
        else {
            return Err(wait.timed_out(call.name));
        };
        let (mob_id, first_delegate) = created.map_err(|error| match error {
            // The session's implicit mob did not restore: the agent is
            // answered its class, as for any quarantined mob it names,
            // and not the cause of the failed restore.
            MobError::MobQuarantined {
                mob_id,
                class,
                cause: _,
            } => Self::map_lookup_refusal(
                call.name,
                None,
                &mob_id,
                crate::AgentMobLookupRefusal::Quarantined { class },
            ),
            // The implicit mob could not be created because of a
            // mob the call did not name.
            error @ MobError::ProvenanceUnavailable { mob_id: Some(_) } => {
                Self::map_unnamed_mob_refusal(call.name, &error)
            }
            error => Self::map_mob_error(call, error),
        })?;
        // The helper's mob exists from here on: every answer of the call
        // names it, and the member id the call gave.
        let run = DelegateRun {
            task: args.task,
            placement: args.placement,
            additional_instructions: args.additional_instructions,
            tooling,
            result_spec,
            wait,
            entered,
            first_delegate,
        };
        self.delegate_in_mob(call, objective_id, &mob_id, &identity, run)
            .await
            .map_err(|error| Self::with_delegate_ids(error, &mob_id, &identity))
    }

    /// The part of a `delegate` call that acts on the session's implicit
    /// mob `mob_id`: seat the helper `identity`, run its one turn within the
    /// call's wait, and answer.
    async fn delegate_in_mob(
        &self,
        call: ToolCallView<'_>,
        objective_id: Option<meerkat_core::interaction::ObjectiveId>,
        mob_id: &MobId,
        identity: &AgentIdentity,
        run: DelegateRun,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        let wait = run.wait;
        let entered = run.entered;
        let first_delegate = run.first_delegate;
        // Everything before the helper's run counts against the call's
        // wait, like the implicit mob's creation before it. No helper is
        // seated yet, so a step that stalls ends the call when the wait is
        // used up; the mob exists by now, so the answer is the typed one
        // that names it.
        let prepared = tokio::time::timeout(wait.remaining(entered), async move {
            self.state.pause_agent_call().await;

            // The mob under the implicit id must still be this session's own
            // implicit mob when the delegate acts on it: a mob registered
            // under the id since (after a destroy) is refused before
            // anything touches it or any grant names it.
            let handle = self
                .bound_own_handle(mob_id)
                .await
                .map_err(|refusal| Self::map_lookup_refusal(call.name, None, mob_id, refusal))?;
            if !Self::is_implicit_mob_of(&handle, &self.owner_bridge_session_id) {
                return Err(ToolError::access_denied(call.name));
            }

            if let Some(objective_id) = objective_id {
                self.bind_objective_owner_boxed(&handle, objective_id)
                    .await
                    .map_err(|error| match error {
                        // A permission refusal names no id, as at the seat.
                        MobError::ScopeDenied(_) => ToolError::access_denied(call.name),
                        error => Self::map_mob_refusal(call, &handle, &[], error),
                    })?;
            }

            let session_effects = self.implicit_mob_grant_effects(call.name, mob_id, &handle)?;

            let resolved = self.resolve_spawn_tooling(&run.tooling).await?;

            // Transitive containment: the delegate surface carries no
            // explicit policy, so the helper inherits the parent's resolved
            // policy from the factory authority or the legacy metadata seam.
            let tool_access_policy = self
                .resolve_child_tool_access_policy_boxed(call.name, None)
                .await?;

            let parent =
                match (
                    self.comms_name.as_ref(),
                    self.comms_peer_id,
                    self.comms_runtime.as_ref(),
                ) {
                    (Some(name), Some(peer_id), Some(runtime)) => Some(
                        DelegationParentContext::new(name.clone(), peer_id, Arc::clone(runtime)),
                    ),
                    _ => None,
                };
            let mut request =
                DelegationExecutionRequest::new(identity.clone(), run.task, run.result_spec);
            let mut member = DelegationMemberOptions::default();
            let source_state = Arc::clone(&self.state);
            let source_session = self.owner_bridge_session_id.clone();
            // The calling member's seat, sealed by the set for the helper's
            // seat record, beside the creation source: both from the session
            // this surface is bound to, neither from the call's arguments.
            let (captured, seat_creator) =
                meerkat_runtime::stack_relief::relieve_caller_stack(move || async move {
                    let seat_creator = source_state.seat_creator_of(&source_session).await;
                    (
                        Self::capture_creation_source(source_state, source_session).await,
                        seat_creator,
                    )
                })
                .await;
            member.creation_source = Some(captured.into_admitted_witness(call.name));
            member.seat_creator = Some(seat_creator);
            member.placement = lower_wire_placement(run.placement);
            member.additional_instructions = run.additional_instructions.map(|value| vec![value]);
            member.inherited_tool_filter = resolved.inherited_tool_filter;
            member.override_profile = resolved.override_profile;
            member.tool_access_policy = tool_access_policy;
            member.objective_id = objective_id;
            request.member = member;
            request.parent = parent;

            // The member this call was made for is named now, so that the
            // mob's member tool audience is asked about the helper while
            // the helper's roster row is there.
            let caller = self.caller_identity_in(&handle).await;
            Ok((handle, session_effects, request, caller))
        })
        .await;
        let Ok(prepared) = prepared else {
            return Err(Self::delegate_not_seated(
                call.name, mob_id, identity, &wait,
            ));
        };
        let (handle, session_effects, request, caller) = prepared?;

        // The run is the delegation service's own task from here: when the
        // wait elapses, or when this call is dropped, it cancels and retires
        // the helper this call seated.
        let bounds =
            meerkat_mob::DelegationRunBounds::new(wait.remaining(entered), wait.end_within)
                .for_caller(caller);
        let execution = match DelegationExecutionService::new(handle.clone())
            .execute_within(request, bounds)
            .await
        {
            Ok(execution) => execution,
            Err(failure) => {
                return Err(self
                    .delegate_run_failure(call, &handle, mob_id, identity, &wait, failure)
                    .await);
            }
        };
        let turn = execution.turn();

        let mut result = Self::spawn_result_payload(mob_id, execution.spawn());
        result["mob_id"] = json!(mob_id);
        result["agent_identity"] = json!(identity);
        result["wired"] = json!(execution.wired());
        result["output"] = json!(turn.result().result().text());
        result["tokens_used"] = json!(turn.result().usage().total_tokens());
        result["bounded_result"] = json!(turn.result().result());
        result["session_id"] = json!(turn.result().session_id());
        result["usage"] = json!(turn.result().usage());
        result["turns"] = json!(turn.result().turns());
        result["tool_calls"] = json!(turn.result().tool_calls());
        result["retirement_error"] = json!(execution.retirement_error());
        wait.describe(&mut result);

        let mut notices = Vec::new();
        if first_delegate {
            notices.push(
                "Implicit delegation mob created. The exact helper result was captured before \
                 retirement; the implicit mob persists across turns."
                    .to_string(),
            );
        }
        // The helper's turn completed, and its retirement had not ended when
        // the call had to answer. The result is the helper's all the same;
        // it says that the helper's end is still under way, and what the
        // caller can do about the helper. No other result says anything of
        // the helper's end.
        let pending =
            execution.helper_retirement() == meerkat_mob::DelegationHelperRetirement::Pending;
        if pending {
            result["helper"] = json!(meerkat_mob::DelegationHelperEnd::EndPending.as_str());
            // What the mob's member tool audience said of the helper when
            // it was seated, with the labels of its roster row. The helper
            // may have left the roster by now, and the call's wait is over:
            // nothing is asked again.
            let shown = execution.helper_hidden_from_caller() != Some(true);
            notices.push(Self::delegate_result_end_pending_notice(
                mob_id, identity, shown,
            ));
        }
        if !notices.is_empty() {
            result["system_notice"] = json!(notices.join(" "));
        }

        if pending {
            // The call's wait is over, and the record of the call goes
            // through the mob's actor, which a mob that is slow to retire a
            // helper may be slow to answer: the call does not wait for it.
            self.record_successful_operator_action_after_the_answer(&handle, call.name, identity);
        } else {
            self.record_successful_operator_action(&handle, call.name)
                .await;
        }

        Self::encode_result_with_effects(call, result, session_effects)
    }

    /// [`Self::record_successful_operator_action`] for a call that answers
    /// without waiting for its record: the append runs to its end on a task
    /// the state owns (a stand-down joins it), and one that fails is one
    /// warning that names the member the call was about and the operation.
    fn record_successful_operator_action_after_the_answer(
        &self,
        handle: &meerkat_mob::MobHandle,
        tool_name: &str,
        member: &AgentIdentity,
    ) {
        let authority_context = self.authority_context_snapshot();
        let handle = handle.clone();
        let mob_id = handle.definition().id.clone();
        let operation = tool_name.to_string();
        let member = member.clone();
        let record = {
            let (mob_id, operation, member) = (mob_id.clone(), operation.clone(), member.clone());
            async move {
                if let Err(error) = handle
                    .record_operator_action_provenance(&operation, &authority_context)
                    .await
                {
                    tracing::warn!(
                        tool_name = %operation,
                        mob_id = %mob_id,
                        member = %member,
                        error = %error,
                        "agent mob operator provenance projection append failed after its \
                         call was answered"
                    );
                }
            }
        };
        let admitted = self.state.state_tasks.spawn(
            crate::state_tasks::StateTaskKind::Owned,
            "delegate operator provenance",
            record,
        );
        if admitted.is_none() {
            tracing::warn!(
                tool_name = %operation,
                mob_id = %mob_id,
                member = %member,
                "agent mob operator provenance projection was not appended: the state admits \
                 no more work"
            );
        }
    }

    /// What a `delegate` result says about a helper whose retirement had not
    /// ended when the call had to answer (`helper` is `end_pending`): the
    /// retirement goes on without the call, and how the caller looks at the
    /// helper. A result brings the calling session the manage scope over its
    /// implicit mob, so the member tools reach the helper unless the host's
    /// member tool audience hides it from the caller (`shown` is false).
    fn delegate_result_end_pending_notice(
        mob_id: &MobId,
        identity: &AgentIdentity,
        shown: bool,
    ) -> String {
        if shown {
            format!(
                "The helper's retirement had not finished when this result was returned and goes \
                 on without this call: mob_check_member with mob_id `{mob_id}` and member_id \
                 `{identity}` answers member_retired once the helper is gone, and \
                 mob_retire_member with the same ids retires it if it stays."
            )
        } else {
            format!(
                "The helper's retirement had not finished when this result was returned and goes \
                 on without this call: mob_check_member and mob_retire_member do not reach the \
                 helper for this session (the host's member tool audience does not show it the \
                 helper), and mob_id `{mob_id}` and member_id `{identity}` are for the host, \
                 which can retire the helper if it stays."
            )
        }
    }

    /// The answer of a `delegate` whose run in the mob `handle` serves has
    /// no result.
    async fn delegate_run_failure(
        &self,
        call: ToolCallView<'_>,
        handle: &MobHandle,
        mob_id: &MobId,
        identity: &AgentIdentity,
        wait: &DelegateWait,
        failure: meerkat_mob::DelegationRunFailure,
    ) -> ToolError {
        let meerkat_mob::DelegationRunFailure {
            error,
            helper_session_id,
            helper_hidden_from_caller,
            ..
        } = failure;
        // Whether the caller is shown the helper: what the mob's member
        // tool audience said when the helper was seated, with the labels of
        // its roster row. A call that seated no helper asks now, for a name
        // the mob holds no row for.
        let shown = match helper_hidden_from_caller {
            Some(hidden) => !hidden,
            None => {
                let caller = self.caller_identity_in(handle).await;
                handle
                    .members_hidden_from(caller.as_ref(), std::slice::from_ref(identity))
                    .await
                    .is_empty()
            }
        };
        let session_id = helper_session_id.as_ref();
        // Whether this session may check and retire a member of the mob:
        // the read the member tools admit on. An error returns no grant, so
        // a session none of whose delegates returned a result holds none.
        let session_manages_mob = self
            .authority_over(mob_id, handle)
            .await
            .can_manage_mob(mob_id.as_str(), handle.incarnation());
        match error {
            // A permission refusal carries no ids: the mob refused the
            // helper's seat because the caller's principal lacks the control
            // scope. Answered as the tool's own access denial, which names
            // no mob and no member, like a mob that is not the session's own.
            DelegationExecutionError::Spawn(MobError::ScopeDenied(_)) => {
                ToolError::access_denied(call.name)
            }
            DelegationExecutionError::Spawn(error) => {
                Self::map_mob_refusal(call, handle, &[identity], error)
            }
            DelegationExecutionError::WorkAdmission {
                error,
                retirement_error,
            } => {
                let message = Self::mob_failure_text(
                    call.name,
                    handle,
                    format!(
                        "tool '{}' failed to admit delegated helper turn: {error}; retirement_error={retirement_error:?}",
                        call.name
                    ),
                );
                Self::delegate_helper_ended(
                    call.name,
                    handle,
                    mob_id,
                    identity,
                    DelegateHelperEnded {
                        reason: "not_started",
                        helper: if retirement_error.is_some() {
                            meerkat_mob::DelegationHelperEnd::RetirementFailed
                        } else {
                            meerkat_mob::DelegationHelperEnd::Retired
                        },
                        message,
                        wait: None,
                        shown,
                        session_manages_mob,
                        session_id,
                        error: Some(error.to_string()),
                        cancel_error: None,
                        retirement_error: retirement_error.map(|error| error.to_string()),
                    },
                )
            }
            DelegationExecutionError::Turn {
                error,
                retirement_error,
            } => {
                let message = Self::mob_failure_text(
                    call.name,
                    handle,
                    format!(
                        "tool '{}' delegated turn failed: {error}; retirement_error={retirement_error:?}",
                        call.name
                    ),
                );
                Self::delegate_helper_ended(
                    call.name,
                    handle,
                    mob_id,
                    identity,
                    DelegateHelperEnded {
                        reason: "turn_failed",
                        helper: if retirement_error.is_some() {
                            meerkat_mob::DelegationHelperEnd::RetirementFailed
                        } else {
                            meerkat_mob::DelegationHelperEnd::Retired
                        },
                        message,
                        wait: None,
                        shown,
                        session_manages_mob,
                        session_id,
                        error: Some(error.to_string()),
                        cancel_error: None,
                        retirement_error: retirement_error.map(|error| error.to_string()),
                    },
                )
            }
            DelegationExecutionError::MaxRunElapsed { max_run: _, ended } => {
                // The helper's session is named only to a caller the
                // audience shows the helper to, in the text as in the data.
                let session = session_id
                    .filter(|_| shown)
                    .map(|session_id| format!(" (session `{session_id}`)"))
                    .unwrap_or_default();
                // The texts here are the tool's own: they name the member id
                // the call gave and the session's own implicit mob. What the
                // caller can do about the helper is said once for every
                // answer, by what became of it ([`Self::delegate_recovery`]).
                let became = match ended.end {
                    meerkat_mob::DelegationHelperEnd::CancelledAndRetired => {
                        "was cancelled and retired".to_string()
                    }
                    meerkat_mob::DelegationHelperEnd::AlreadyGone => {
                        "was already gone (retired or replaced by another hand); nothing else \
                         was cancelled or retired"
                            .to_string()
                    }
                    meerkat_mob::DelegationHelperEnd::MobNotRunning => {
                        format!("could not be ended: mob `{mob_id}` no longer takes commands")
                    }
                    meerkat_mob::DelegationHelperEnd::RetirementFailed => {
                        format!("could not be retired: it is still a member of mob `{mob_id}`")
                    }
                    meerkat_mob::DelegationHelperEnd::EndPending => {
                        "was not ended yet when this answer had to be given: its cancel and \
                         retirement go on without this call"
                            .to_string()
                    }
                    // A way a helper ends that this tool does not know yet.
                    _ => format!("ended ({})", ended.end.as_str()),
                };
                let message = format!(
                    "tool '{}' ended after {} s without the helper's result; helper \
                     `{identity}` in mob `{mob_id}`{session} {became}",
                    call.name,
                    wait.secs(),
                );
                Self::delegate_helper_ended(
                    call.name,
                    handle,
                    mob_id,
                    identity,
                    DelegateHelperEnded {
                        reason: "max_run_elapsed",
                        helper: ended.end,
                        message,
                        wait: Some(wait),
                        shown,
                        session_manages_mob,
                        session_id,
                        error: None,
                        cancel_error: ended.cancel_error,
                        retirement_error: ended.retirement_error,
                    },
                )
            }
            // The run's own task was lost before it answered. Its guard
            // ends a helper it had seated, and nobody tells this call how
            // that went.
            DelegationExecutionError::RunLost => Self::delegate_helper_ended(
                call.name,
                handle,
                mob_id,
                identity,
                DelegateHelperEnded {
                    reason: "run_lost",
                    helper: meerkat_mob::DelegationHelperEnd::Unknown,
                    message: format!(
                        "tool '{}' lost the run of helper `{identity}` in mob `{mob_id}` \
                         before it answered. If the helper was seated, its cancel and \
                         retirement go on without this call",
                        call.name
                    ),
                    wait: None,
                    shown,
                    session_manages_mob,
                    session_id,
                    error: None,
                    cancel_error: None,
                    retirement_error: None,
                },
            ),
            DelegationExecutionError::SourceBusy {
                source_identity,
                waited_ms,
            } => Self::map_mob_failure_text(
                call.name,
                handle,
                format!(
                    "tool '{}' source member {source_identity} was still mid-turn after {waited_ms} ms; nothing was delegated",
                    call.name
                ),
            ),
            error => Self::map_mob_failure_text(
                call.name,
                handle,
                format!("tool '{}' delegated helper failed: {error}", call.name),
            ),
        }
    }

    /// The typed error of a `delegate` whose call ended without its helper's
    /// result. It names the member id the call gave and the session's own
    /// implicit mob. The helper's addressable ref and its session are
    /// written only when the host's member tool audience shows the helper
    /// to the caller (`ended.shown`), as `mob_check_member` would; the mob's
    /// own failure texts only for a mob with no such audience.
    ///
    /// Every answer ends with what the caller can do about the helper
    /// ([`Self::delegate_recovery`]) and carries, as `session_manages_mob`,
    /// whether the calling session may use the member tools on the mob. The
    /// ids of the answer give no right: the manage scope leaves only with a
    /// delegate's result.
    fn delegate_helper_ended(
        tool_name: &str,
        handle: &MobHandle,
        mob_id: &MobId,
        identity: &AgentIdentity,
        ended: DelegateHelperEnded<'_>,
    ) -> ToolError {
        let mut data = json!({
            "kind": "delegate_helper_ended",
            "reason": ended.reason,
            "helper": ended.helper.as_str(),
            "mob_id": mob_id.as_str(),
            "member_id": identity.as_str(),
            "retryable": false,
            "session_manages_mob": ended.session_manages_mob,
        });
        if ended.shown {
            data["member_ref"] = json!(meerkat_contracts::WireMemberRef::encode(
                mob_id.as_str(),
                identity.as_str()
            ));
            if let Some(session_id) = ended.session_id {
                data["session_id"] = json!(session_id);
            }
        }
        if let Some(wait) = ended.wait {
            wait.describe(&mut data);
        }
        if !handle.has_member_tool_audience() {
            for (key, text) in [
                ("error", ended.error),
                ("cancel_error", ended.cancel_error),
                ("retirement_error", ended.retirement_error),
            ] {
                if let Some(text) = text {
                    data[key] = json!(text);
                }
            }
        } else if ended.cancel_error.is_some() || ended.retirement_error.is_some() {
            tracing::warn!(
                tool = tool_name,
                mob_id = %mob_id,
                member = %identity,
                cancel_error = ?ended.cancel_error,
                retirement_error = ?ended.retirement_error,
                "a delegate ended its helper with a failure; the caller of a mob with a \
                 member tool audience is answered the outcome without these texts"
            );
        }
        let reach = match (ended.session_manages_mob, ended.shown) {
            (false, _) => MemberToolsReach::NoScope,
            (true, false) => MemberToolsReach::Hidden,
            (true, true) => MemberToolsReach::Reach,
        };
        let recovery = Self::delegate_recovery(ended.helper, mob_id, identity, reach);
        ToolError::execution_failed_with_data(
            format!("{}. {recovery}", ended.message.trim_end_matches('.')),
            data,
        )
    }

    /// What the caller of a `delegate` that ended without its helper's
    /// result can do about the helper, by what became of it:
    ///
    /// - gone (cancelled and retired, retired, already gone, never seated):
    ///   nothing, and the ids are for the record;
    /// - still a member (its retirement failed, its mob takes no commands):
    ///   the check and retire tools with the ids when they reach the helper
    ///   for this session; when the session holds no manage scope, that
    ///   those tools are refused for it and that the ids are for the host;
    ///   when the host's member tool audience hides the helper from it,
    ///   that the tools do not reach the helper;
    /// - not known to the call (its end was still under way, the run was
    ///   lost, an end this tool does not know): that, and the same three.
    ///
    /// A check of a member that is gone is answered for every caller
    /// (`member_retired`, `member_not_found`), so the text of an unknown
    /// outcome names it for a caller with no manage scope too.
    fn delegate_recovery(
        helper: meerkat_mob::DelegationHelperEnd,
        mob_id: &MobId,
        identity: &AgentIdentity,
        reach: MemberToolsReach,
    ) -> String {
        use meerkat_mob::DelegationHelperEnd as End;
        match helper {
            End::CancelledAndRetired | End::Retired | End::AlreadyGone => {
                "Nothing is left to do: the helper is gone, and `mob_id` and `member_id` are for \
                 the record"
                    .to_string()
            }
            End::NotSeated => "Nothing is left to do: no helper was seated, and `mob_id` and \
                               `member_id` are for the record"
                .to_string(),
            End::RetirementFailed | End::MobNotRunning => {
                let lead = if matches!(helper, End::MobNotRunning) {
                    "The helper stays a member of a mob that takes no commands: nothing can be \
                     done about it until that mob runs again. Then: "
                } else {
                    "The helper is still a member. "
                };
                match reach {
                    MemberToolsReach::Reach => format!(
                        "{lead}This session manages mob `{mob_id}`: mob_check_member with mob_id \
                         `{mob_id}` and member_id `{identity}` reads the helper, and \
                         mob_retire_member with the same ids retires it"
                    ),
                    MemberToolsReach::NoScope => format!(
                        "{lead}mob_check_member and mob_retire_member are refused for this \
                         session while the helper is a member: the session holds no manage scope \
                         over mob `{mob_id}` (a delegate of its own that returns a result brings \
                         one). `mob_id` and `member_id` are for the host, which can retire the \
                         helper"
                    ),
                    MemberToolsReach::Hidden => format!(
                        "{lead}mob_check_member and mob_retire_member do not reach the helper \
                         for this session: the host's member tool audience does not show it the \
                         helper. `mob_id` and `member_id` are for the host, which can retire the \
                         helper"
                    ),
                }
            }
            // Its end was still under way, its run was lost, or it ended in
            // a way this tool does not know yet.
            _ => match reach {
                MemberToolsReach::Reach => format!(
                    "What became of the helper is not known to this call. This session manages \
                     mob `{mob_id}`: mob_check_member with mob_id `{mob_id}` and member_id \
                     `{identity}` answers member_retired once the helper is gone \
                     (member_not_found if it never was seated); if it stays, mob_retire_member \
                     with the same ids retires it"
                ),
                MemberToolsReach::NoScope => format!(
                    "What became of the helper is not known to this call. mob_check_member with \
                     mob_id `{mob_id}` and member_id `{identity}` answers member_retired once \
                     the helper is gone (member_not_found if it never was seated). While the \
                     helper is a member, that tool and mob_retire_member are refused for this \
                     session: it holds no manage scope over mob `{mob_id}` (a delegate of its \
                     own that returns a result brings one), and `mob_id` and `member_id` are \
                     for the host, which can retire the helper"
                ),
                MemberToolsReach::Hidden => "What became of the helper is not known to this \
                                             call. mob_check_member and mob_retire_member do \
                                             not reach the helper for this session: the host's \
                                             member tool audience does not show it the helper. \
                                             `mob_id` and `member_id` are for the host, which \
                                             can retire the helper"
                    .to_string(),
            },
        }
    }

    /// The answer of a `delegate` whose steps before the helper's run used
    /// up the call's wait once the session's implicit mob existed. No
    /// helper was seated, so nothing is left to cancel or retire, and the
    /// error names the mob and the member id the call gave, like every
    /// answer from the point the mob exists.
    fn delegate_not_seated(
        tool_name: &str,
        mob_id: &MobId,
        identity: &AgentIdentity,
        wait: &DelegateWait,
    ) -> ToolError {
        let mut data = json!({
            "kind": "delegate_helper_ended",
            "reason": "max_run_elapsed",
            "helper": meerkat_mob::DelegationHelperEnd::NotSeated.as_str(),
            "mob_id": mob_id.as_str(),
            "member_id": identity.as_str(),
            "retryable": false,
        });
        wait.describe(&mut data);
        ToolError::execution_failed_with_data(
            format!(
                "tool '{tool_name}' ended after {} s before helper `{identity}` was seated in \
                 mob `{mob_id}`: no helper was started, and nothing is left to cancel or retire. \
                 Nothing is left to do: `mob_id` and `member_id` are for the record",
                wait.secs(),
            ),
            data,
        )
    }

    /// The refusal of a nested `delegate` whose caller's own delegate has
    /// too little left ([`DELEGATE_NESTED_WAIT_FLOOR`]): the calling session
    /// is a helper, `left` is the wait its caller's bound would leave this
    /// call, and that is not enough to start a helper and hear its report.
    /// Nothing was started (no mob, no helper), so the answer names the
    /// member id the call gave and no mob. The existing typed form of a call
    /// that started no helper, with the wait that was left.
    fn delegate_refused_under_caller(
        tool_name: &str,
        identity: &AgentIdentity,
        left: std::time::Duration,
    ) -> ToolError {
        let left_secs = left.as_secs().max(1);
        let data = json!({
            "kind": "delegate_helper_ended",
            "reason": "not_started",
            "helper": meerkat_mob::DelegationHelperEnd::NotSeated.as_str(),
            "member_id": identity.as_str(),
            "retryable": false,
            "max_run_secs": left_secs,
            "max_run_limited_by": "call_deadline",
        });
        ToolError::execution_failed_with_data(
            format!(
                "tool '{tool_name}' did not start helper `{identity}`: this session runs for a \
                 delegate of its own caller, and what that caller still waits leaves this call \
                 about {left_secs} s, under the {} s a nested delegate needs to start a helper \
                 and hear its report. Nothing was started: no mob, no helper. Do the work in \
                 this turn, or report what is left to do",
                DELEGATE_NESTED_WAIT_FLOOR.as_secs(),
            ),
            data,
        )
    }

    /// Name the helper's mob and the member id the call gave on an error of
    /// a `delegate` whose mob exists. A key the error's data already holds
    /// stays as it is, and an error whose form carries no data (an access
    /// denial, a policy denial, an argument error) is passed on unchanged.
    fn with_delegate_ids(error: ToolError, mob_id: &MobId, identity: &AgentIdentity) -> ToolError {
        let (message, data) = match error {
            ToolError::ExecutionFailed { message } => (message, serde_json::Map::new()),
            ToolError::ExecutionFailedWithData {
                message,
                data: Value::Object(data),
            } => (message, data),
            other => return other,
        };
        let mut data = data;
        data.entry("mob_id")
            .or_insert_with(|| json!(mob_id.as_str()));
        data.entry("member_id")
            .or_insert_with(|| json!(identity.as_str()));
        ToolError::ExecutionFailedWithData {
            message,
            data: Value::Object(data),
        }
    }

    /// The model-facing form of a child-policy refusal: a typed policy denial
    /// the turn continues past.
    fn child_policy_denial(refusal: crate::ChildToolPolicyRefused) -> ToolError {
        ToolError::policy_denied(meerkat_core::ToolConsequenceDenial::new(
            refusal.code(),
            refusal.to_string(),
        ))
    }

    async fn dispatch_mob_create(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        self.ensure_create_authority(call.name).await?;
        let args: MobCreateArgs = call
            .parse_args()
            .map_err(|e| ToolError::invalid_arguments(call.name, e.to_string()))?;
        // The public contract owns what a caller may define: host-only
        // fields (profile MCP server configs) have no input, and a model may
        // not name a host path as a skill source.
        let definition = crate::agent_input::decode_agent_mob_definition(args.definition)
            .map_err(|e| ToolError::invalid_arguments(call.name, e))?;
        // A child mob's members run under the host's child policy; the refusal
        // returns to the model as a typed tool error before anything is
        // created. Host tool bundles reach them only through the host.
        self.state
            .admit_child_tool_policy()
            .map_err(Self::child_policy_denial)?;

        // The operator grant names the incarnation this create started, so it
        // is minted from the create's own answer, never from a lookup under
        // the id: a mob another caller registers under the id is another
        // incarnation. The sealed generated authority it extends is the one
        // `ensure_create_authority` admitted before anything was created, so
        // minting it cannot newly fail; the create outcome and the grant leave
        // as one durable creation effect bundle for the turn owner to commit.
        let authority_context = self.authority_context_snapshot();
        let named = definition.id.clone();
        let created = match mob_create_with_owner_bridge_boxed(
            Arc::clone(&self.state),
            definition,
            self.owner_bridge_session_id.clone(),
        )
        .await
        {
            Ok(created) => created,
            Err(error) => return Err(self.map_create_refusal(call, &named, error).await),
        };
        let authority_context = meerkat_runtime::mob_operator_authority::grant_manage_mob(
            &authority_context,
            created.mob_id.as_str(),
            created.incarnation,
        )
        .map_err(|error| {
            ToolError::execution_failed(format!(
                "{}: generated mob operator authority rejected created mob grant: {error}",
                call.name
            ))
        })?;
        let session_effects =
            vec![meerkat_core::SessionEffect::ReplaceMobToolAuthorityContext { authority_context }];
        let mob_id = created.mob_id;
        self.state.pause_agent_call().await;
        // The provenance record goes to the mob this create started: a mob
        // registered under the id since then is another incarnation and
        // gets none.
        if let Ok(handle) = self.bound_own_handle(&mob_id).await
            && handle.incarnation() == created.incarnation.incarnation()
        {
            self.record_successful_operator_action_boxed(&handle, call.name)
                .await;
        }
        Self::encode_result_with_effects(call, json!({"mob_id": mob_id}), session_effects)
    }

    /// The refusal of a create. A create under an id that a quarantined
    /// or held mob already holds is refused by the lookup of that mob,
    /// and is answered as every agent tool that names it: the
    /// quarantine's class or the hold's reason, and no cause and no owner
    /// session. A create the host cannot admit because of a mob the call
    /// did not name is answered why, and not which mob that is. Any other
    /// refusal is the create's own, of a mob that does not exist yet.
    async fn map_create_refusal(
        &self,
        call: ToolCallView<'_>,
        named: &MobId,
        error: MobError,
    ) -> ToolError {
        match error {
            MobError::ToolBundleNotOffered { .. } => {
                ToolError::invalid_arguments(call.name, error.to_string())
            }
            MobError::ProvenanceUnavailable { mob_id: Some(_) } => {
                Self::map_unnamed_mob_refusal(call.name, &error)
            }
            MobError::MobQuarantined {
                mob_id,
                class,
                cause: _,
            } => Self::map_lookup_refusal(
                call.name,
                None,
                &mob_id,
                crate::AgentMobLookupRefusal::Quarantined { class },
            ),
            error if error.is_held_before_activation() => {
                // The hold's reason is read from the state's own typed
                // lookup, which starts nothing; a mob that is no longer
                // held by then is answered the lookup's fixed text.
                let refusal = self
                    .state
                    .held_refusal_for_agent(named)
                    .await
                    .unwrap_or(crate::AgentMobLookupRefusal::Unshown(error));
                Self::map_lookup_refusal(call.name, None, named, refusal)
            }
            error => Self::map_mob_error(call, error),
        }
    }

    #[inline(never)]
    fn record_successful_operator_action_boxed<'a>(
        &'a self,
        handle: &'a MobHandle,
        tool_name: &'a str,
    ) -> AgentOperationFuture<'a, ()> {
        Box::pin(self.record_successful_operator_action(handle, tool_name))
    }

    async fn dispatch_mob_destroy(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        let args: MobIdArgs = call
            .parse_args()
            .map_err(|e| ToolError::invalid_arguments(call.name, e.to_string()))?;
        let mob_id = MobId::from(args.mob_id.clone());
        let caller = self.destroy_caller();

        // The host's default mob is the launch's: refused before the mob is
        // resolved, so the refusal never waits for the launch's serve.
        self.state
            .refuse_default_mob_destroy(&mob_id)
            .await
            .map_err(|error| Self::map_mob_error(call, error))?;

        // A destroy this state already admitted for this exact caller and
        // natively completed is continued, or its report collected again,
        // without the actor-routed gate below, which cannot admit once the
        // actor has exited. The caller-side half of that gate still applies;
        // any other caller is refused while the destroy's cleanup is owed.
        match self.state.retired_destroy_lookup(&mob_id, &caller).await {
            crate::RetiredDestroyLookup::Ordinary => {}
            crate::RetiredDestroyLookup::OtherCaller => {
                return Err(ToolError::access_denied(call.name));
            }
            crate::RetiredDestroyLookup::Caller(retired) => {
                if !self
                    .authority_context_snapshot()
                    .can_manage_mob(mob_id.as_str(), retired.incarnation)
                {
                    return Err(ToolError::access_denied(call.name));
                }
                let report = self
                    .state
                    .continue_retired_destroy(&mob_id, &retired)
                    .await
                    .map_err(|e| Self::map_destroy_error(call, e))?;
                return Self::encode_destroy_report(call, &report);
            }
        }

        // The admitted destroy owns the mob's handles: this surface holds
        // none across it (only the admitted incarnation) and appends no
        // operator provenance after it, since that append would go to the
        // destroyed mob's store. The destroy is refused unless the mob it
        // reaches is the incarnation admitted here.
        let incarnation = self
            .ensure_mob_scope_authority(call.name, &mob_id)
            .await?
            .incarnation();
        self.state.pause_agent_call().await;
        let report = self
            .state
            .mob_destroy_for(&mob_id, caller, Some(incarnation))
            .await
            .map_err(|error| match error {
                crate::MobMcpDestroyError::Mob(MobError::ScopeDenied(_)) => {
                    ToolError::access_denied(call.name)
                }
                error => Self::map_destroy_error(call, error),
            })?;
        Self::encode_destroy_report(call, &report)
    }

    /// The caller this surface's destroys are admitted for: its control
    /// principal, the bridge session it serves, and the principal token of
    /// its mob operator authority.
    fn destroy_caller(&self) -> crate::MobDestroyCaller {
        crate::MobDestroyCaller::Agent {
            control_principal: self.control_principal.clone(),
            owner_bridge_session_id: self.owner_bridge_session_id.clone(),
            principal_token: self.authority_context_snapshot().principal_token().clone(),
        }
    }

    /// Surface the structured destroy report so agents can observe
    /// force-destroyed members, orphaned remotes, deadline overruns,
    /// and partial cleanup errors rather than getting a bare `ok: true`.
    fn encode_destroy_report(
        call: ToolCallView<'_>,
        report: &meerkat_mob::MobDestroyReport,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        let report_value = serde_json::to_value(report).map_err(|e| {
            ToolError::execution_failed(format!(
                "{}: failed to serialize destroy report: {e}",
                call.name,
            ))
        })?;
        let mut body = json!({"ok": true});
        if let Some(obj) = body.as_object_mut() {
            obj.insert("destroy_report".to_string(), report_value);
        }
        Self::encode_result(call, body)
    }

    async fn dispatch_mob_spawn_member(
        &self,
        call: ToolCallView<'_>,
        objective_id: Option<meerkat_core::interaction::ObjectiveId>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        let args: SpawnMemberArgs = call
            .parse_args()
            .map_err(|e| ToolError::invalid_arguments(call.name, e.to_string()))?;
        let mob_id = MobId::from(args.mob_id.clone());
        let initial_message = args
            .initial_message
            .clone()
            .map(crate::agent_input::decode_agent_content_input)
            .transpose()
            .map_err(|e| ToolError::invalid_arguments(call.name, e))?;
        let tooling = args
            .tooling
            .clone()
            .map(SpawnToolingInput::decode)
            .transpose()
            .map_err(|e| ToolError::invalid_arguments(call.name, e))?;

        // The spawn acts through the handle it was admitted against.
        let audit_handle = self
            .ensure_spawn_member_scope_boxed(call.name, &mob_id, &args)
            .await?;
        self.state.pause_agent_call().await;
        if let Some(objective_id) = objective_id {
            self.bind_objective_owner_boxed(&audit_handle, objective_id)
                .await
                .map_err(|error| Self::map_mob_refusal(call, &audit_handle, &[], error))?;
        }

        // The member the call seats: a refusal that names it and nothing
        // else names only what the caller said.
        let seated = AgentIdentity::from(args.member_id);
        let mut spec = SpawnMemberSpec::new(ProfileName::from(args.profile), seated.clone());
        spec.initial_message = initial_message;
        spec.objective_id = objective_id;
        spec.runtime_mode = args.runtime_mode;
        spec.backend = args.backend;
        spec.placement = lower_wire_placement(args.placement);
        let auto_wire_requested = args.auto_wire_parent.unwrap_or(false);
        spec.auto_wire_parent = auto_wire_requested;
        if let Some(tooling) = tooling {
            let resolved = self.resolve_spawn_tooling_boxed(&tooling).await?;
            spec.inherited_tool_filter = resolved.inherited_tool_filter;
            spec.override_profile = resolved.override_profile;
        }
        // Transitive containment: this spawn surface accepts no explicit
        // policy argument, so `Inherit`/absent resolves to the parent's
        // effective policy through the selected compatibility source.
        spec.tool_access_policy = self
            .resolve_child_tool_access_policy_boxed(call.name, spec.tool_access_policy.take())
            .await?;
        if let Some(cref) = args.auth_binding {
            // Reconstruct origin: Configured server-side (client cannot forge it).
            spec.auth_binding = Some(cref.into());
        }

        let spawn_result = self
            .spawn_spec_with_generated_owner_context_boxed(&audit_handle, spec)
            .await
            .map_err(|e| Self::map_mob_refusal(call, &audit_handle, &[&seated], e))?;
        let parent_wiring = self
            .spawn_parent_wiring(
                &audit_handle,
                &spawn_result.agent_identity,
                auto_wire_requested,
            )
            .await;
        self.record_successful_operator_action_boxed(&audit_handle, call.name)
            .await;
        let mut result = Self::spawn_result_payload(&mob_id, &spawn_result);
        result["wired"] = json!(parent_wiring.is_wired());
        result["parent_wiring"] = json!(parent_wiring);
        Self::encode_result(call, result)
    }

    /// What `auto_wire_parent` did for a spawn into the mob `handle` serves,
    /// read from that mob's committed wiring after the spawn returned: the
    /// caller is the member its own session is bound to there, if any, and
    /// it is wired only when the new member's committed edges name it.
    async fn spawn_parent_wiring(
        &self,
        handle: &MobHandle,
        member: &AgentIdentity,
        requested: bool,
    ) -> SpawnParentWiring {
        let roster = handle.roster().await;
        let caller = roster
            .find_by_bridge_session_id(&self.owner_bridge_session_id)
            .map(|entry| entry.agent_identity.clone());
        let edge_committed = caller.as_ref().is_some_and(|caller| {
            roster
                .get_by_identity(member)
                .is_some_and(|entry| entry.wired_to.contains(caller))
        });
        SpawnParentWiring::classify(requested, caller.is_some(), edge_committed)
    }

    async fn dispatch_fork_off(
        &self,
        call: ToolCallView<'_>,
        objective_id: Option<meerkat_core::interaction::ObjectiveId>,
        retained_work: Option<meerkat_core::retained_work::RetainedWorkIdentity>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        let args: ForkOffArgs = call
            .parse_args()
            .map_err(|error| ToolError::invalid_arguments(call.name, error.to_string()))?;
        let (mob_id, source_identity) = self
            .state
            .member_for_bridge_session(&self.owner_bridge_session_id)
            .await
            .map_err(|error| Self::map_seat_lookup_error(call, error))?
            .ok_or_else(|| {
                ToolError::execution_failed(
                    "fork_off requires the current session to be a durable mob member",
                )
            })?;
        let audit_handle = self
            .bound_own_handle(&mob_id)
            .await
            .map_err(|refusal| Self::map_lookup_refusal(call.name, None, &mob_id, refusal))?;
        let source_entry = audit_handle
            .roster()
            .await
            .get_by_identity(&source_identity)
            .cloned()
            .ok_or_else(|| {
                ToolError::execution_failed(
                    "fork_off resolved the current session binding but its durable roster member is absent",
                )
            })?;
        let authority = self.authority_over(&mob_id, &audit_handle).await;
        let incarnation = audit_handle.incarnation();
        let observations = meerkat_mob::SpawnMemberAdmissionObservations {
            manage_scope_present: authority.can_manage_mob(mob_id.as_str(), incarnation),
            profile_scope_contains: authority.spawn_profile_scope_contains(
                mob_id.as_str(),
                incarnation,
                source_entry.role.as_str(),
            ),
            ..meerkat_mob::SpawnMemberAdmissionObservations::default()
        };
        let admission = audit_handle
            .resolve_spawn_member_admission(observations)
            .await
            .map_err(|error| Self::map_mob_refusal(call, &audit_handle, &[], error))?;
        if matches!(admission, meerkat_mob::SpawnMemberAdmission::Denied) {
            return Err(ToolError::access_denied(call.name));
        }

        let child_input = fork_off_child_input(&args.task, args.expected_output.as_deref());
        // The child the call seats, named by the caller.
        let seated = AgentIdentity::from(args.member_id.as_str());
        let mut member = SpawnMemberSpec::new(source_entry.role, args.member_id);
        member.initial_message = Some(ContentInput::Text(child_input));
        member.override_profile = source_entry.effective_profile_override;
        // The child runs exactly one tracked turn for its forker, which only a
        // turn-driven member supports. Like delegate helpers, it is turn-driven
        // regardless of the role profile's default runtime mode.
        member.runtime_mode = Some(meerkat_mob::MobRuntimeMode::TurnDriven);
        member.model_override = source_entry.effective_model_override;
        member.objective_id = objective_id;
        member.tool_access_policy = self
            .resolve_child_tool_access_policy_boxed(call.name, member.tool_access_policy.take())
            .await?;
        let max_run = match args.max_run_secs {
            Some(0) => {
                return Err(ToolError::invalid_arguments(
                    call.name,
                    "max_run_secs must be at least 1 when set; omit it for no limit",
                ));
            }
            Some(secs) => Some(std::time::Duration::from_secs(secs)),
            None => None,
        };

        // Detached delivery needs a host that outlives this call and a
        // runtime to admit the completion. Otherwise block for the outcome:
        // the tool owns its deadline (max_run_secs), so the core default
        // does not cut the wait.
        let route = self
            .state
            .detached_delivery_route_for_owner(&self.owner_bridge_session_id)
            .await;
        let blocked_because = route.as_ref().err().copied();
        if blocked_because
            == Some(crate::detached_delivery::DetachedDeliveryUnavailable::NoRuntimeAdapter)
        {
            tracing::warn!(
                "fork_off blocks: the host declares detached delivery but has no runtime to admit the completion"
            );
        }
        // A fork_off caller is the source member itself, revived through the
        // mob with the bound handle below.
        let runtime = route.ok().map(|(runtime, _)| runtime);
        let job_id = uuid::Uuid::new_v4().to_string();
        // A detached child's job is recorded durably with the child so a
        // restarted host can still deliver its outcome.
        let job = runtime.as_ref().map(|_| meerkat_mob::ForkJobBinding {
            job_id: job_id.clone(),
            owner_session_id: self.owner_bridge_session_id.clone(),
            retained_work: retained_work.clone(),
        });
        let handle = audit_handle.clone();
        let operation_source = source_identity.clone();
        let result_label = args.result_label;
        let max_text_bytes = args.max_text_bytes;
        let message_count = args.message_count;
        let detached = runtime.clone().map(|runtime| {
            (
                runtime,
                self.owner_bridge_session_id.clone(),
                audit_handle.clone(),
                source_identity.clone(),
                job_id.clone(),
                mob_id.clone(),
                Arc::clone(&self.state),
            )
        });
        // The fork runs on a relieved task, whose synchronous tail can finish
        // after this tool call's future was dropped. So the handoff happens
        // there, with no await after the fork returns: a detached child's
        // completion custodian is spawned (its job is registered for
        // delivery), and a blocking child's run comes back armed to retire the
        // child if nobody takes it. A cancelled call never strands a child.
        let (fork, run) = meerkat_runtime::stack_relief::relieve_caller_stack(move || async move {
            let (fork, run) = handle
                .fork_member_then_run_detached(
                    &operation_source,
                    member,
                    message_count,
                    result_label,
                    max_text_bytes,
                    // fork_off runs inside the source member's own turn, so its
                    // active admission is the caller, not a competing writer.
                    meerkat_core::DurableForkSourceAdmission::CallerTurn,
                    max_run,
                    job,
                )
                .await?;
            let Some((runtime, owner_session_id, owner, source, job_id, mob_id, state)) = detached
            else {
                return Ok((fork, Some(run.retire_child_if_abandoned())));
            };
            // Whether the forker's mob has a member tool audience: the
            // child's outcome is then delivered with no free text.
            let guarded = owner.has_member_tool_audience();
            // The child's supervisor owns the run; this custodian only turns
            // its outcome into the owner's one durable completion record.
            let identity = fork.agent_identity.to_string();
            let member_ref = meerkat_contracts::WireMemberRef::encode(mob_id.as_str(), &identity);
            let job_mob = owner.clone();
            let child = fork.agent_identity.clone();
            spawn_detached_completion_custodian(
                &state,
                runtime,
                owner_session_id,
                DetachedCompletionOwner::Member(owner, source),
                job_id,
                TOOL_FORK_OFF,
                async move {
                    let completion =
                        ForkOffCompletion::from_outcome(identity, member_ref, run.outcome().await)
                            .for_agent(&mob_id, guarded);
                    DetachedJobCompletion::Fork {
                        mob: job_mob,
                        child,
                        retained_work,
                        completion: Box::new(completion),
                    }
                },
            );
            Ok((fork, None))
        })
        .await
        .map_err(|error| {
            Self::map_bounded_member_run_error(
                call,
                &audit_handle,
                &[&source_identity, &seated],
                error,
            )
        })?;
        let identity = fork.agent_identity.to_string();
        let member_ref = meerkat_contracts::WireMemberRef::encode(mob_id.as_str(), &identity);

        if let Some(run) = run {
            // Blocking: wait for the child's outcome in this call.
            let outcome = run.outcome().await;
            self.record_successful_operator_action_boxed(&audit_handle, call.name)
                .await;
            return match outcome {
                Some(meerkat_mob::ForkChildRunOutcome::Completed(turn)) => {
                    let result = ForkOffResult {
                        mob_id: mob_id.to_string(),
                        source_member_id: source_identity.to_string(),
                        agent_identity: identity,
                        member_ref,
                        fork_session_id: fork.session_id.to_string(),
                        turn_session_id: turn.result().session_id().to_string(),
                        bounded_result: turn.result().result().to_wire(),
                        usage: turn.result().usage().clone(),
                        turns: turn.result().turns(),
                        tool_calls: turn.result().tool_calls(),
                        blocked_because,
                    };
                    let value = serde_json::to_value(result).map_err(|error| {
                        ToolError::execution_failed(format!(
                            "tool '{}' failed to encode durable fork result: {error}",
                            call.name
                        ))
                    })?;
                    Self::encode_result(call, value)
                }
                other => {
                    let completion = ForkOffCompletion::from_outcome(identity, member_ref, other)
                        .for_agent(&mob_id, audit_handle.has_member_tool_audience());
                    Err(ToolError::execution_failed(format!(
                        "tool '{}' child did not complete: {}",
                        call.name,
                        serde_json::to_string(&completion).unwrap_or_default()
                    )))
                }
            };
        }

        // Detached: the custodian was spawned with the handoff above.
        self.record_successful_operator_action_boxed(&audit_handle, call.name)
            .await;

        let started = ForkOffStarted {
            status: ForkOffStartedStatus::Running,
            mob_id: mob_id.to_string(),
            source_member_id: source_identity.to_string(),
            agent_identity: identity,
            member_ref,
            fork_session_id: fork.session_id.to_string(),
            note: detached_started_note(
                TOOL_FORK_OFF,
                &job_id,
                "Check or end it with mob_check_member / mob_retire_member.",
            ),
            job_id,
            max_run_secs: args.max_run_secs,
        };
        let value = serde_json::to_value(started).map_err(|error| {
            ToolError::execution_failed(format!(
                "tool '{}' failed to encode durable fork start: {error}",
                call.name
            ))
        })?;
        Self::encode_result(call, value)
    }

    async fn dispatch_council(
        &self,
        call: ToolCallView<'_>,
        retained_work: Option<meerkat_core::retained_work::RetainedWorkIdentity>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        self.ensure_create_authority(call.name).await?;
        let args: CouncilArgs = call
            .parse_args()
            .map_err(|error| ToolError::invalid_arguments(call.name, error.to_string()))?;
        if args.participants.is_empty() {
            return Err(ToolError::invalid_arguments(
                call.name,
                "a council needs at least one participant",
            ));
        }

        let council_id = match args.council_id {
            Some(council_id) => meerkat_mob::temporary_council::TemporaryCouncilId::new(council_id)
                .map_err(|error| ToolError::invalid_arguments(call.name, error.to_string()))?,
            None => agent_council_id(&self.owner_bridge_session_id, call.id, call.name)?,
        };
        let mut definition = MobDefinition::explicit(MobId::from("agent-council-template"));
        let mut participants = Vec::with_capacity(args.participants.len());
        let mut target_identities = Vec::with_capacity(args.participants.len());
        // The incarnation each source mob was admitted at: seating refuses a
        // source mob id that names another mob by then.
        let mut admitted_sources =
            crate::temporary_council::TemporaryCouncilAdmittedSources::default();

        // Whether a source mob of a participant has a member tool audience:
        // the council's own failure is then answered as a fixed text.
        let mut guarded = false;
        // The source mob of every participant, for the convener's council
        // source restriction.
        let mut council_sources = Vec::with_capacity(args.participants.len());
        for (index, participant) in args.participants.into_iter().enumerate() {
            let source_mob_id = MobId::from(participant.mob_id);
            let source = self
                .ensure_mob_scope_authority(call.name, &source_mob_id)
                .await?;
            let source_identity = AgentIdentity::from(participant.member_id);
            // A member the source mob's host hides from the convener's
            // member tools answers as a name that mob does not hold, before
            // anything is read from it: nothing is forked.
            let convener = self.caller_identity_in(&source).await;
            if !source
                .members_hidden_from(convener.as_ref(), std::slice::from_ref(&source_identity))
                .await
                .is_empty()
            {
                return Err(Self::map_mob_error(
                    call,
                    MobError::MemberNotFound(source_identity),
                ));
            }
            guarded |= source.has_member_tool_audience();
            let source_profile = source
                .effective_member_profile(&source_identity)
                .await
                .map_err(|error| {
                    Self::map_mob_refusal(call, &source, &[&source_identity], error)
                })?;
            let source_definition = source.definition();
            merge_council_definition_dependencies(call, &mut definition, source_definition)?;

            let order = u32::try_from(index).map_err(|_| {
                ToolError::invalid_arguments(call.name, "too many council participants")
            })?;
            admitted_sources.admit(order, source.incarnation());
            council_sources.push(source_mob_id.clone());
            let target_profile = ProfileName::from(format!("council_p{order}"));
            definition.profiles.insert(
                target_profile.clone(),
                ProfileBinding::Inline(Box::new(source_profile)),
            );
            let target_identity = AgentIdentity::from(format!("council-p{order}"));
            let mut spec = TemporaryCouncilParticipantSpec::new(
                order,
                participant.role,
                source_mob_id,
                source_identity,
                target_identity.clone(),
                target_profile,
            );
            if let Some(prefix_message_count) = participant.prefix_message_count {
                spec = spec.with_prefix_message_count(prefix_message_count);
            }
            target_identities.push(target_identity);
            participants.push(spec);
        }

        // Every participant is admitted by the checks above, which alone
        // say what this caller may use: a participant they refuse has left
        // this function already, with their answer. A council source
        // restriction of the convener's own profile can only take away
        // from that. It is read here, after them and before anything is
        // created.
        self.ensure_council_source_restriction_admits(call, &council_sources)
            .await?;

        let merge_back =
            lower_agent_council_merge(call, args.merge, &target_identities, args.max_result_bytes)?;
        let max_exchanges = args.max_exchanges.unwrap_or_else(|| {
            u32::try_from(participants.len())
                .unwrap_or(u32::MAX)
                .saturating_mul(args.max_rounds)
        });
        let bounds = TemporaryCouncilBounds {
            deadline: TemporaryCouncilDeadline::Relative {
                after: std::time::Duration::from_secs(args.timeout_seconds),
            },
            max_rounds: args.max_rounds,
            max_exchanges,
            max_result_bytes: args.max_result_bytes,
        };
        let durability = match self.state.temporary_council_store().durability() {
            meerkat_mob::temporary_council::TemporaryCouncilStoreDurability::Durable => {
                meerkat_mob::temporary_council::TemporaryCouncilDurability::Durable
            }
            meerkat_mob::temporary_council::TemporaryCouncilStoreDurability::ProcessBound => {
                meerkat_mob::temporary_council::TemporaryCouncilDurability::ProcessBound
            }
            _ => {
                return Err(ToolError::execution_failed(
                    "council custody reported an unsupported durability class",
                ));
            }
        };
        let mut request = TemporaryCouncilRequest::new(
            council_id,
            definition,
            participants,
            args.topic,
            bounds,
            merge_back,
        );
        request.durability = durability;
        // Who convenes the council is the session this surface is bound to,
        // never an argument of the call: the council records it with its
        // first durable write, and its create of the temporary mob tells
        // the host's create hook.
        let recorded_convener = meerkat_mob::temporary_council::TemporaryCouncilConvener::new(
            self.owner_bridge_session_id.clone(),
        );

        // A council's own deadline may exceed the agent loop's default tool
        // deadline, which would cut the convener's call while the council
        // keeps running and seals a result nobody receives. With a bound
        // operation registry a new council runs detached. An existing
        // request returns its in-flight status or sealed outcome directly.
        // Without a registry the call keeps the blocking contract.
        let route = self
            .state
            .detached_delivery_route_for_owner(&self.owner_bridge_session_id)
            .await;
        let (runtime, convener) = match route {
            Ok(route) => route,
            Err(reason) => {
                if reason == crate::detached_delivery::DetachedDeliveryUnavailable::NoRuntimeAdapter
                {
                    tracing::warn!(
                        ?reason,
                        "council falls back to blocking: the host declares detached delivery but has no runtime to admit the completion"
                    );
                }
                let outcome = self
                    .state
                    .temporary_council()
                    .run_admitted(request, admitted_sources, recorded_convener)
                    .await
                    .map_err(|error| Self::map_council_error(call, guarded, error))?;
                let mut value = council_outcome_json(&outcome);
                value["blocked_because"] = json!(reason);
                return Self::encode_result(call, value);
            }
        };
        let council_label = request.council_id.as_str().to_string();
        let job_id = uuid::Uuid::new_v4().to_string();
        let council = self.state.temporary_council();
        // The council's custody records the convener's job, so a restarted
        // host can still deliver the outcome (see `crate::council_relink`).
        let job = meerkat_mob::temporary_council::TemporaryCouncilJobBinding::new(
            job_id.clone(),
            self.owner_bridge_session_id.clone(),
        )
        .with_retained_work(retained_work);
        // The council runs on its own task and hands its outcome over a
        // channel, so the custodian's future is Send even where the council's
        // is not (the single-threaded browser runtime).
        use crate::temporary_council::{DetachedCouncilAdmission, DetachedCouncilDelivery};
        let (admission_tx, admission_rx) = oneshot::channel();
        let (outcome_tx, outcome_rx) = oneshot::channel();
        let council_id = request.council_id.clone();
        let expected_job = job.clone();
        let admitted = self.state.state_tasks.spawn(
            crate::state_tasks::StateTaskKind::Owned,
            "detached council run",
            async move {
                let outcome = council
                    .run_detached_admitted(
                        request,
                        job,
                        admitted_sources,
                        recorded_convener,
                        admission_tx,
                    )
                    .await;
                let _ = outcome_tx.send(outcome);
            },
        );
        if admitted.is_none() {
            return Err(ToolError::execution_failed(
                "council not run: this mob state has stood down".to_string(),
            ));
        }
        // The route's one membership read decided the owner: a convener that
        // is a mob member is revived through its mob when the runtime no
        // longer has it live (its idle executor retired while the council
        // ran), exactly like a fork_off owner, acting as this surface's
        // principal; a plain-session convener is revived through the host's
        // owner hook.
        let convener = match convener {
            DetachedCompletionOwner::Member(handle, identity) => DetachedCompletionOwner::Member(
                handle.with_command_authority(meerkat_mob::CommandAuthority::principal(
                    self.control_principal.clone(),
                )),
                identity,
            ),
            DetachedCompletionOwner::Session => DetachedCompletionOwner::Session,
        };
        let state = Arc::clone(&self.state);
        spawn_detached_completion_custodian(
            &self.state,
            runtime,
            self.owner_bridge_session_id.clone(),
            convener,
            job_id.clone(),
            TOOL_COUNCIL,
            async move {
                match outcome_rx.await {
                    Ok(DetachedCouncilDelivery::AnsweredInline) => {
                        DetachedJobCompletion::AnsweredInline
                    }
                    // A lost task reply gives no evidence about insertion.
                    Ok(DetachedCouncilDelivery::FromStore) | Err(_) => {
                        DetachedJobCompletion::Council {
                            state,
                            council_id,
                            expected_job,
                        }
                    }
                }
            },
        );
        // Both owned tasks survive a cancelled tool call. Only a confirmed
        // binding with a registered execution promises a detached completion.
        match admission_rx.await {
            Ok(DetachedCouncilAdmission::Recorded) => {}
            Ok(DetachedCouncilAdmission::InFlight) => {
                return Self::encode_result(
                    call,
                    json!({
                        "status": "in_flight",
                        "council_id": council_label,
                        "note": "A matching request is in progress. This call created no job. Repeat the same request with this council_id to check its outcome.",
                    }),
                );
            }
            Ok(DetachedCouncilAdmission::Inline(result)) => {
                return match *result {
                    Ok(outcome) => Self::encode_result(call, council_outcome_json(&outcome)),
                    Err(error) => Err(ToolError::execution_failed(format!(
                        "tool '{}' failed: {}",
                        call.name,
                        Self::council_failure_text(TOOL_COUNCIL, guarded, &error)
                    ))),
                };
            }
            Ok(DetachedCouncilAdmission::Unconfirmed) | Err(_) => {
                return Err(ToolError::execution_failed_with_data(
                    format!(
                        "council admission could not be confirmed. Retry the same request with council_id {council_label}"
                    ),
                    json!({ "council_id": council_label }),
                ));
            }
        }
        Self::encode_result(
            call,
            json!({
                "status": "running",
                "council_id": council_label,
                "job_id": job_id,
                "note": detached_started_note(
                    TOOL_COUNCIL,
                    &job_id,
                    "The council ends by itself within its timeout_seconds.",
                ),
            }),
        )
    }

    #[inline(never)]
    fn ensure_spawn_member_scope_boxed<'a>(
        &'a self,
        tool_name: &'a str,
        mob_id: &'a MobId,
        args: &'a SpawnMemberArgs,
    ) -> AgentOperationFuture<'a, Result<MobHandle, ToolError>> {
        Box::pin(self.ensure_spawn_member_scope(tool_name, mob_id, args))
    }

    /// Bind `objective_id` to this session's objective principal in the mob
    /// `handle` serves (the one the call was admitted against).
    #[inline(never)]
    fn bind_objective_owner_boxed<'a>(
        &'a self,
        handle: &'a MobHandle,
        objective_id: meerkat_core::interaction::ObjectiveId,
    ) -> AgentOperationFuture<'a, Result<(), MobError>> {
        Box::pin(async move {
            let owner_identity =
                crate::MobMcpState::objective_principal_on(handle, &self.owner_bridge_session_id)
                    .await?;
            handle
                .bind_objective_owner(owner_identity, objective_id)
                .await
        })
    }

    #[inline(never)]
    fn resolve_spawn_tooling_boxed<'a>(
        &'a self,
        tooling: &'a meerkat_mob::SpawnTooling,
    ) -> AgentOperationFuture<'a, Result<ResolvedSpawnTooling, ToolError>> {
        Box::pin(self.resolve_spawn_tooling(tooling))
    }

    #[inline(never)]
    fn spawn_spec_with_generated_owner_context_boxed<'a>(
        &'a self,
        handle: &'a MobHandle,
        spec: SpawnMemberSpec,
    ) -> AgentOperationFuture<'a, Result<meerkat_mob::SpawnResult, MobError>> {
        // Member spawn (owner-binding preparation + the machine spawn
        // command) is reached from inside the calling agent's tool-dispatch
        // poll; run it on its own task so its opt-level=0 poll frames do not
        // stack onto the caller's run-loop chain (2 MiB production
        // worker-stack budget).
        let handle = handle.clone();
        let owner_bridge_session_id = self.owner_bridge_session_id.clone();
        let source_state = Arc::clone(&self.state);
        Box::pin(meerkat_runtime::stack_relief::relieve_caller_stack(
            move || async move {
                // The calling member's seat, sealed by the set for the
                // seat record of the member this call seats.
                let seat_creator = source_state.seat_creator_of(&owner_bridge_session_id).await;
                let source =
                    Self::capture_creation_source(source_state, owner_bridge_session_id.clone())
                        .await
                        .into_admitted_witness("mob_spawn_member");
                handle
                    .spawn_spec_with_generated_owner_context(
                        spec.with_creation_source(source)
                            .with_seat_creator(seat_creator),
                        owner_bridge_session_id,
                    )
                    .await
            },
        ))
    }

    async fn dispatch_conclude_objective(
        &self,
        call: ToolCallView<'_>,
        objective_id: Option<meerkat_core::interaction::ObjectiveId>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        let args: ConcludeObjectiveArgs = call
            .parse_args()
            .map_err(|error| ToolError::invalid_arguments(call.name, error.to_string()))?;
        if args.outcome.trim().is_empty() {
            return Err(ToolError::invalid_arguments(
                call.name,
                "outcome must not be empty",
            ));
        }
        let objective_id = objective_id.ok_or_else(|| {
            ToolError::execution_failed(
                "conclude_objective is only available inside an objective-correlated turn",
            )
        })?;
        let (mob_id, identity) = self
            .state
            .objective_principal_for_bridge_session(&self.owner_bridge_session_id)
            .await
            .map_err(|error| Self::map_seat_lookup_error(call, error))?
            .ok_or_else(|| {
                ToolError::execution_failed(
                    "conclude_objective could not resolve this session to its objective lead principal",
                )
            })?;
        if let Err(error) = self
            .state
            .mob_conclude_objective(&mob_id, &identity, objective_id, args.outcome)
            .await
        {
            // The mob is the one this session is seated in or owns. Its
            // handle says whether it has a member tool audience; a mob
            // that cannot be looked up is answered as one that has.
            return Err(match self.bound_own_handle(&mob_id).await {
                Ok(handle) => Self::map_mob_refusal(call, &handle, &[&identity], error),
                Err(_) => Self::answer_mob_refusal(
                    call,
                    crate::mob_refusal_for_agent(call.name, &mob_id, true, &[&identity], error),
                ),
            });
        }
        Self::encode_result(
            call,
            json!({"ok": true, "objective_id": objective_id.to_string()}),
        )
    }

    async fn dispatch_mob_retire_member(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        let args: MemberArgs = call
            .parse_args()
            .map_err(|e| ToolError::invalid_arguments(call.name, e.to_string()))?;

        let mob_id = MobId::from(args.mob_id);
        let identity = AgentIdentity::from(args.member_id);
        let audit_handle = self
            .ensure_owned_member_authority(call.name, &mob_id, &identity)
            .await?;
        self.state.pause_agent_call().await;

        crate::MobMcpState::mob_retire_on(&audit_handle, identity.clone())
            .await
            .map_err(|e| Self::map_mob_refusal(call, &audit_handle, &[&identity], e))?;

        self.record_successful_operator_action(&audit_handle, call.name)
            .await;

        Self::encode_result(call, json!({"ok": true}))
    }

    async fn dispatch_mob_check_member(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        let args: MemberArgs = call
            .parse_args()
            .map_err(|e| ToolError::invalid_arguments(call.name, e.to_string()))?;

        let mob_id = MobId::from(args.mob_id);
        let identity = AgentIdentity::from(args.member_id);
        let handle = self
            .ensure_owned_member_authority(call.name, &mob_id, &identity)
            .await?;
        self.state.pause_agent_call().await;

        let snapshot = crate::MobMcpState::mob_member_status_on(&handle, &identity)
            .await
            .map_err(|e| Self::map_mob_refusal(call, &handle, &[&identity], e))?;

        let member_ref =
            meerkat_contracts::WireMemberRef::encode(mob_id.as_str(), identity.as_str());
        let status = snapshot.to_member_status_result(member_ref).map_err(|e| {
            ToolError::invalid_arguments(
                call.name,
                format!("failed to project mob member status: {e}"),
            )
        })?;
        let standing = MemberStanding::of(&status);
        let note = check_member_note(&status, standing);
        let result = CheckMemberResult {
            status,
            standing,
            note,
        };
        Self::encode_result(call, json!(result))
    }

    async fn dispatch_mob_member_inbox(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        let args: MemberArgs = call
            .parse_args()
            .map_err(|e| ToolError::invalid_arguments(call.name, e.to_string()))?;

        let mob_id = MobId::from(args.mob_id);
        let identity = AgentIdentity::from(args.member_id);
        // The same admission as a status check: a member the caller owns, or
        // manage scope over the mob; a member the host hides from the caller
        // answers as a name the mob does not hold before anything is read.
        let handle = self
            .ensure_owned_member_authority(call.name, &mob_id, &identity)
            .await?;
        self.state.pause_agent_call().await;

        // The read is made for the member the host bound to this session,
        // never for a name the call carries: that member's sight decides
        // which senders' rows the answer shows.
        let caller = self.caller_identity_in(&handle).await;
        let read = handle
            .member_inbox(caller.as_ref(), &identity, MEMBER_INBOX_ENDED_TAIL)
            .await
            .map_err(|e| Self::map_mob_refusal(call, &handle, &[&identity], e))?;
        // A read with a part in a state this build does not name is refused
        // whole: nothing of it is written in another state's place.
        let result = MemberInboxResult::of(&read)
            .map_err(|text| ToolError::execution_failed(format!("{}: {text}", call.name)))?;
        Self::encode_result(call, json!(result))
    }

    async fn dispatch_mob_member_input_cause(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        // `input_id` is taken as it was sent and judged below, once the
        // member is settled: this parse judges the two member arguments only.
        let args: MemberInputArgs = call
            .parse_args()
            .map_err(|e| ToolError::invalid_arguments(call.name, e.to_string()))?;

        let mob_id = MobId::from(args.mob_id);
        let identity = AgentIdentity::from(args.member_id);
        // The same admission as the inbox read: a member the caller owns, or
        // manage scope over the mob; a member the host hides from the caller
        // answers as a name the mob does not hold before anything is read,
        // whatever stands in the place of `input_id`.
        let handle = self
            .ensure_owned_member_authority(call.name, &mob_id, &identity)
            .await?;

        // The id as a row of `mob_member_inbox` prints it. An argument that
        // is missing or is no id is refused before anything is read.
        let input_id = match &args.input_id {
            None => Err("input_id is missing"),
            Some(sent) => sent
                .as_str()
                .and_then(|text| text.parse::<uuid::Uuid>().ok())
                .map(meerkat_core::lifecycle::InputId)
                .ok_or("input_id is not an input id"),
        }
        .map_err(|what| {
            ToolError::invalid_arguments(
                call.name,
                format!("{what}: pass the `input_id` of a row that mob_member_inbox returned"),
            )
        })?;
        self.state.pause_agent_call().await;

        // The read is made for the member the host bound to this session,
        // never for a name the call carries: that member's sight decides
        // whether the input is one it is shown and what it is told of it.
        let caller = self.caller_identity_in(&handle).await;
        let read = handle
            .member_input_cause(caller.as_ref(), &identity, &input_id)
            .await
            .map_err(|e| Self::map_mob_refusal(call, &handle, &[&identity], e))?;
        // A read in a state this build does not name is refused whole:
        // nothing of it is written in another state's place.
        let result = MemberInputCauseResult::of(&read)
            .map_err(|text| ToolError::execution_failed(format!("{}: {text}", call.name)))?;
        Self::encode_result(call, json!(result))
    }

    async fn dispatch_mob_member_load(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        let args: MemberArgs = call
            .parse_args()
            .map_err(|e| ToolError::invalid_arguments(call.name, e.to_string()))?;

        let mob_id = MobId::from(args.mob_id);
        let identity = AgentIdentity::from(args.member_id);
        // The admission of `mob_member_inbox`: a member the caller owns, or
        // manage scope over the mob; a member the host hides from the caller
        // answers as a name the mob does not hold before anything is read.
        let handle = self
            .ensure_owned_member_authority(call.name, &mob_id, &identity)
            .await?;
        self.state.pause_agent_call().await;

        // Three reads of what the mob already holds: none enters the actor's
        // queue, reads a session or wakes the member.
        let progress = handle.member_recorded_progress(&identity).await;
        // A member with no parked delivery has no entry in the reading,
        // which is an observed zero.
        let parked = handle
            .member_admission_backlog()
            .parked
            .get(&identity)
            .copied()
            .unwrap_or(0);
        let result = MemberLoadResult::of(
            &identity,
            progress.as_ref(),
            parked,
            handle.member_admission_limits(),
        );
        Self::encode_result(call, json!(result))
    }

    async fn dispatch_mob_list_members(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        let args: ListMembersArgs = call
            .parse_args()
            .map_err(|e| ToolError::invalid_arguments(call.name, e.to_string()))?;
        let include_standing = args.include_standing;

        let mob_id = MobId::from(args.mob_id);
        // One resolution: the admission, the owner view and the list all
        // read the mob this handle serves.
        let handle = self.bound_handle(&mob_id).await.map_err(|refusal| {
            Self::map_lookup_refusal(call.name, Some("current-mob admission"), &mob_id, refusal)
        })?;
        let manage = self
            .current_mob_admission(call.name, &mob_id, &handle)
            .await?;
        self.state.pause_agent_call().await;
        // The calling member, when it is a member of the listed mob: the
        // owner view and the host's member tool audience both read it.
        let caller = self.caller_identity_in(&handle).await;
        let owner_view = if manage {
            None
        } else {
            // Without manage scope a member of this mob still sees the
            // members it spawned (e.g. its fork_off children), and only those.
            match caller.clone() {
                Some(caller) => Some(caller),
                None => return Err(ToolError::access_denied(call.name)),
            }
        };

        let mut members = self
            .state
            .mob_list_members_on(&handle)
            .await
            .map_err(|e| Self::map_mob_refusal(call, &handle, &[], e))?;
        if let Some(caller) = owner_view {
            let mut owned = Vec::with_capacity(members.len());
            for member in members {
                let admission = handle
                    .resolve_owned_member_admission(false, Some(&caller), &member.agent_identity)
                    .await
                    .map_err(|e| Self::map_mob_refusal(call, &handle, &[], e))?;
                if matches!(admission, meerkat_mob::CurrentMobAdmission::Allowed) {
                    owned.push(member);
                }
            }
            members = owned;
        }
        // A member the mob's host hides from the caller's member tools is
        // not in the list at all, with manage scope too, and no listed
        // member's wiring names it.
        let members = handle.member_rows_shown_to(caller.as_ref(), members).await;

        // The list does not observe the mob: it reads the roster. Only a
        // caller with manage scope that ASKS for it (`include_standing`)
        // also gets the mob's standing: the typed observation of the mob
        // the list was read from, in the words every surface renders, and
        // the answer `mob/standing` gives, composed over the mobs the
        // mob's members own by the same rule through the same path, over
        // the mobs below that the caller may view itself; a mob below it
        // may not view is left out as if it were absent. That costs one
        // command
        // on the mob's actor loop (and, for a composed answer, on the loop
        // of each mob below), so it is not done on every list. A caller
        // without manage scope sees its own members only and is not told
        // the standing of the whole mob, asked or not. An actor that
        // refuses the read or does not answer within the bound reads
        // `unknown` with that cause; nothing of an error's text is given.
        if manage && include_standing {
            let standing = self
                .state
                .mob_standing_for_agent(&mob_id, &handle, self)
                .await;
            let standing = ListedMobStanding {
                standing,
                covers: MOB_STANDING_COVERS,
            };
            return Self::encode_result(call, json!({"members": members, "standing": standing}));
        }
        Self::encode_result(call, json!({"members": members}))
    }

    async fn dispatch_mob_list(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        // One read of the set: the managed mobs as `mob_list` reports them,
        // and the mobs the set knows and has not loaded.
        let inventory = self
            .state
            .mob_inventory()
            .await
            .map_err(|e| Self::map_mob_error(call, e))?;
        // Lower each per-mob visibility decision through MobMachine, exactly
        // as the mutating-dispatch siblings do (see `ensure_mob_scope_authority`).
        // MobMachine — not this surface — owns the Allow/Deny verdict; we extract
        // only the raw `can_manage_mob` observation and mirror the machine's
        // ruling. Fails closed: a mob whose handle cannot resolve, or whose
        // admission errors or is Denied, is omitted.
        let mut mob_list: Vec<serde_json::Value> = Vec::new();
        for (id, observation) in inventory.managed {
            let Ok(handle) = self.bound_handle(&id).await else {
                continue;
            };
            let can_manage_mob = self
                .authority_over(&id, &handle)
                .await
                .can_manage_mob(id.as_str(), handle.incarnation());
            match handle.resolve_current_mob_admission(can_manage_mob).await {
                Ok(meerkat_mob::CurrentMobAdmission::Allowed) => {
                    let mut row = json!({
                        "mob_id": id,
                        "status": observation.phase.as_str(),
                    });
                    // Present means the mob's actor has stopped; `status` is
                    // the last machine phase.
                    if let (Some(failure), Some(fields)) =
                        (observation.failure.as_deref(), row.as_object_mut())
                    {
                        fields.insert(
                            "failure".to_string(),
                            json!(crate::wire_mob_lifecycle_failure_for_agent(
                                &id,
                                handle.has_member_tool_audience(),
                                failure,
                            )),
                        );
                    }
                    mob_list.push(row);
                }
                Ok(meerkat_mob::CurrentMobAdmission::Denied) | Err(_) => {}
            }
        }
        // A mob that is not loaded has no handle to ask, and the list loads
        // none and opens no store. The caller is told of the ones it may
        // manage, judged from what the set's record keeps, by the two
        // observations a loaded mob is judged by (`authority_over`): its
        // own grant over the mob, bound to the incarnation the record
        // keeps, and, for a session that may still create mobs, the rule
        // that re-derives a creator's grant, put to the creation the record
        // keeps. MobMachine's verdict over the raw observation is its
        // stateless classification. So the list never names a mob that is
        // not loaded which it would leave out once that mob is loaded.
        // Left out until something loads them: a mob whose record the set
        // has not read yet (nothing is guessed for it), and a mob another
        // session or the host created that the caller holds no grant over.
        // A stopped one says so; any other is dormant.
        let authority = self.authority_context_snapshot();
        let may_rederive =
            authority.is_generated_authority_context() && authority.can_create_mobs();
        for id in &inventory.dormant {
            let granted = inventory
                .dormant_incarnation
                .get(id)
                .is_some_and(|incarnation| authority.can_manage_mob(id.as_str(), *incarnation));
            let can_manage_mob = granted
                || match inventory.dormant_creation.get(id) {
                    Some(creation) if may_rederive => {
                        self.state
                            .provenance_proves_creator(
                                creation.clone(),
                                &self.owner_bridge_session_id,
                            )
                            .await
                    }
                    _ => false,
                };
            match meerkat_mob::mob_machine_current_mob_admission(can_manage_mob) {
                Ok(meerkat_mob::CurrentMobAdmission::Allowed) => {
                    let status = if inventory.dormant_stopped.contains(id) {
                        meerkat_mob::MobState::Stopped.as_str()
                    } else {
                        "Dormant"
                    };
                    mob_list.push(json!({
                        "mob_id": id,
                        "status": status,
                    }));
                }
                Ok(meerkat_mob::CurrentMobAdmission::Denied) | Err(_) => {}
            }
        }

        Self::encode_result(call, json!({"mobs": mob_list}))
    }
    // ─── Profile CRUD dispatch ────────────────────────────────────────
    // ─── Wire / Unwire ────────────────────────────────────────────────

    /// A wire or unwire that names a member the mob's host hides from the
    /// caller's member tools is answered as one that names a member the mob
    /// does not hold, before the mob is asked: nothing is wired or unwired.
    async fn ensure_wire_ends_shown(
        &self,
        call: ToolCallView<'_>,
        handle: &MobHandle,
        local: &AgentIdentity,
        target: &meerkat_mob::PeerTarget,
    ) -> Result<(), ToolError> {
        let peer = match target {
            meerkat_mob::PeerTarget::Local(peer) => Some(peer),
            _ => None,
        };
        let caller = self.caller_identity_in(handle).await;
        match handle
            .wire_end_answered_absent(caller.as_ref(), local, peer)
            .await
        {
            Some(absent) => Err(Self::map_mob_error(call, MobError::MemberNotFound(absent))),
            None => Ok(()),
        }
    }

    /// The members a wire or unwire names by argument: its local member
    /// and, when the peer is a member of the same mob, that peer.
    fn wire_ends_named(
        local: &AgentIdentity,
        target: &meerkat_mob::PeerTarget,
    ) -> Vec<AgentIdentity> {
        let mut ends = vec![local.clone()];
        if let meerkat_mob::PeerTarget::Local(peer) = target {
            ends.push(peer.clone());
        }
        ends
    }

    async fn dispatch_mob_wire(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        let args: WireArgs = call
            .parse_args()
            .map_err(|e| ToolError::invalid_arguments(call.name, e.to_string()))?;
        let mob_id = meerkat_mob::MobId::from(args.mob_id.as_str());
        let audit_handle = self.ensure_mob_scope_authority(call.name, &mob_id).await?;
        self.state.pause_agent_call().await;

        let local = AgentIdentity::from(args.member_id.as_str());
        let target = wire_peer_target_from_args(args.peer);
        self.ensure_wire_ends_shown(call, &audit_handle, &local, &target)
            .await?;
        let ends = Self::wire_ends_named(&local, &target);
        audit_handle
            .wire(local.clone(), target.clone())
            .await
            .map_err(|e| {
                Self::map_mob_refusal(call, &audit_handle, &ends.iter().collect::<Vec<_>>(), e)
            })?;
        self.record_successful_operator_action(&audit_handle, call.name)
            .await;
        Self::encode_result(call, json!({ "wired": true }))
    }

    async fn dispatch_mob_unwire(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        let args: UnwireArgs = call
            .parse_args()
            .map_err(|e| ToolError::invalid_arguments(call.name, e.to_string()))?;
        let mob_id = meerkat_mob::MobId::from(args.mob_id.as_str());
        let audit_handle = self.ensure_mob_scope_authority(call.name, &mob_id).await?;
        self.state.pause_agent_call().await;

        let local = AgentIdentity::from(args.member_id.as_str());
        let target = unwire_peer_target_from_args(args.peer)?;
        self.ensure_wire_ends_shown(call, &audit_handle, &local, &target)
            .await?;
        let ends = Self::wire_ends_named(&local, &target);
        audit_handle
            .unwire(local.clone(), target.clone())
            .await
            .map_err(|e| {
                Self::map_mob_refusal(call, &audit_handle, &ends.iter().collect::<Vec<_>>(), e)
            })?;
        self.record_successful_operator_action(&audit_handle, call.name)
            .await;
        Self::encode_result(call, json!({ "unwired": true }))
    }

    async fn dispatch_mob_profile_create(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        self.ensure_profile_mutation_authority(call.name).await?;
        let args: ProfileCreateArgs = call
            .parse_args()
            .map_err(|e| ToolError::invalid_arguments(call.name, e.to_string()))?;
        let profile = crate::decode_public_profile(args.profile)
            .map_err(|e| ToolError::invalid_arguments(call.name, e))?;
        let stored = self
            .state
            .realm_profile_create(&args.name, &profile)
            .await
            .map_err(|e| Self::map_mob_error(call, e))?;
        Self::encode_result(
            call,
            json!(meerkat_mob::stored_realm_profile_to_wire(&stored)),
        )
    }

    async fn dispatch_mob_profile_get(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        let args: ProfileNameArgs = call
            .parse_args()
            .map_err(|e| ToolError::invalid_arguments(call.name, e.to_string()))?;
        let stored = self
            .state
            .realm_profile_get(&args.name)
            .await
            .map_err(|e| Self::map_mob_error(call, e))?;
        match stored {
            Some(profile) => Self::encode_result(
                call,
                json!(meerkat_mob::stored_realm_profile_to_wire(&profile)),
            ),
            None => Self::encode_result(
                call,
                json!(meerkat_contracts::MobProfileLookupResult {
                    not_found: true,
                    name: args.name,
                    profile: None,
                    revision: None,
                    created_at: None,
                    updated_at: None,
                }),
            ),
        }
    }

    async fn dispatch_mob_profile_list(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        let profiles = self
            .state
            .realm_profile_list()
            .await
            .map_err(|e| Self::map_mob_error(call, e))?;
        let profiles = profiles
            .iter()
            .map(meerkat_mob::stored_realm_profile_to_wire)
            .collect();
        Self::encode_result(
            call,
            json!(meerkat_contracts::MobProfileListResult { profiles }),
        )
    }

    async fn dispatch_mob_profile_update(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        self.ensure_profile_mutation_authority(call.name).await?;
        let args: ProfileUpdateArgs = call
            .parse_args()
            .map_err(|e| ToolError::invalid_arguments(call.name, e.to_string()))?;
        let profile = crate::decode_public_profile(args.profile)
            .map_err(|e| ToolError::invalid_arguments(call.name, e))?;
        let stored = self
            .state
            .realm_profile_update(&args.name, &profile, args.expected_revision)
            .await
            .map_err(|e| Self::map_mob_error(call, e))?;
        Self::encode_result(
            call,
            json!(meerkat_mob::stored_realm_profile_to_wire(&stored)),
        )
    }

    async fn dispatch_mob_profile_delete(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        self.ensure_profile_mutation_authority(call.name).await?;
        let args: ProfileDeleteArgs = call
            .parse_args()
            .map_err(|e| ToolError::invalid_arguments(call.name, e.to_string()))?;
        let deleted = self
            .state
            .realm_profile_delete(&args.name, args.expected_revision)
            .await
            .map_err(|e| Self::map_mob_error(call, e))?;
        Self::encode_result(
            call,
            json!({"name": deleted.name, "deleted_revision": deleted.revision}),
        )
    }

    async fn dispatch_mob_profile_list_sources(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        let provider = match &self.snapshot_context {
            meerkat_core::service::MobToolSnapshotContext::ParentOwned(p) => p,
            meerkat_core::service::MobToolSnapshotContext::Standalone => {
                return Err(ToolError::not_found(call.name));
            }
        };
        let tools = provider.snapshot_visible_tools();
        let mut groups: std::collections::BTreeMap<(String, String), Vec<String>> =
            std::collections::BTreeMap::new();
        for tool in &tools {
            let (kind, source_id) = match &tool.provenance {
                Some(p) => {
                    let kind_str = serde_json::to_value(&p.kind)
                        .ok()
                        .and_then(|v| v.as_str().map(String::from))
                        .unwrap_or_else(|| format!("{:?}", p.kind));
                    (kind_str, p.source_id.to_string())
                }
                None => ("unknown".to_string(), "unknown".to_string()),
            };
            groups
                .entry((kind, source_id))
                .or_default()
                .push(tool.name.to_string());
        }
        let sources: Vec<serde_json::Value> = groups
            .into_iter()
            .map(|((kind, source_id), tool_names)| {
                json!({
                    "kind": kind,
                    "source_id": source_id,
                    "tool_names": tool_names,
                })
            })
            .collect();
        Self::encode_result(call, json!({"sources": sources}))
    }

    boxed_agent_dispatch!(
        dispatch_delegate_boxed,
        dispatch_delegate,
        objective_id: Option<meerkat_core::interaction::ObjectiveId>,
        bound: Option<DelegateCallBound>
    );
    boxed_agent_dispatch!(
        dispatch_conclude_objective_boxed,
        dispatch_conclude_objective,
        objective_id: Option<meerkat_core::interaction::ObjectiveId>
    );
    boxed_agent_dispatch!(dispatch_mob_create_boxed, dispatch_mob_create);
    boxed_agent_dispatch!(dispatch_mob_destroy_boxed, dispatch_mob_destroy);
    boxed_agent_dispatch!(
        dispatch_mob_spawn_member_boxed,
        dispatch_mob_spawn_member,
        objective_id: Option<meerkat_core::interaction::ObjectiveId>
    );
    boxed_agent_dispatch!(
        dispatch_fork_off_boxed,
        dispatch_fork_off,
        objective_id: Option<meerkat_core::interaction::ObjectiveId>,
        retained_work: Option<meerkat_core::retained_work::RetainedWorkIdentity>
    );
    boxed_agent_dispatch!(
        dispatch_council_boxed,
        dispatch_council,
        retained_work: Option<meerkat_core::retained_work::RetainedWorkIdentity>
    );
    boxed_agent_dispatch!(dispatch_mob_retire_member_boxed, dispatch_mob_retire_member);
    boxed_agent_dispatch!(dispatch_mob_check_member_boxed, dispatch_mob_check_member);
    boxed_agent_dispatch!(dispatch_mob_member_inbox_boxed, dispatch_mob_member_inbox);
    boxed_agent_dispatch!(
        dispatch_mob_member_input_cause_boxed,
        dispatch_mob_member_input_cause
    );
    boxed_agent_dispatch!(dispatch_mob_member_load_boxed, dispatch_mob_member_load);
    boxed_agent_dispatch!(dispatch_mob_list_members_boxed, dispatch_mob_list_members);
    boxed_agent_dispatch!(dispatch_mob_list_boxed, dispatch_mob_list);
    boxed_agent_dispatch!(dispatch_mob_wire_boxed, dispatch_mob_wire);
    boxed_agent_dispatch!(dispatch_mob_unwire_boxed, dispatch_mob_unwire);
    boxed_agent_dispatch!(
        dispatch_mob_profile_create_boxed,
        dispatch_mob_profile_create
    );
    boxed_agent_dispatch!(dispatch_mob_profile_get_boxed, dispatch_mob_profile_get);
    boxed_agent_dispatch!(dispatch_mob_profile_list_boxed, dispatch_mob_profile_list);
    boxed_agent_dispatch!(
        dispatch_mob_profile_update_boxed,
        dispatch_mob_profile_update
    );
    boxed_agent_dispatch!(
        dispatch_mob_profile_delete_boxed,
        dispatch_mob_profile_delete
    );
    boxed_agent_dispatch!(
        dispatch_mob_profile_list_sources_boxed,
        dispatch_mob_profile_list_sources
    );

    async fn dispatch_with_context_stack_bounded(
        &self,
        call: ToolCallView<'_>,
        context: &meerkat_core::ToolDispatchContext,
        delegate_bound: Option<DelegateCallBound>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        let objective_id = context
            .turn_metadata(meerkat_core::agent::TOOL_DISPATCH_OBJECTIVE_ID_KEY)
            .and_then(serde_json::Value::as_str)
            .map(uuid::Uuid::parse_str)
            .transpose()
            .map_err(|error| {
                ToolError::execution_failed(format!(
                    "{}: invalid objective correlation in dispatch context: {error}",
                    call.name
                ))
            })?
            .map(meerkat_core::interaction::ObjectiveId);
        match call.name {
            TOOL_DELEGATE => {
                self.dispatch_delegate_boxed(call, objective_id, delegate_bound)
                    .await
            }
            TOOL_CONCLUDE_OBJECTIVE => {
                self.dispatch_conclude_objective_boxed(call, objective_id)
                    .await
            }
            TOOL_MOB_CREATE => self.dispatch_mob_create_boxed(call).await,
            TOOL_MOB_DESTROY => self.dispatch_mob_destroy_boxed(call).await,
            TOOL_MOB_SPAWN_MEMBER => {
                self.dispatch_mob_spawn_member_boxed(call, objective_id)
                    .await
            }
            TOOL_FORK_OFF => {
                self.dispatch_fork_off_boxed(call, objective_id, context.retained_work().cloned())
                    .await
            }
            TOOL_COUNCIL => {
                self.dispatch_council_boxed(call, context.retained_work().cloned())
                    .await
            }
            TOOL_MOB_RETIRE_MEMBER => self.dispatch_mob_retire_member_boxed(call).await,
            TOOL_MOB_CHECK_MEMBER => self.dispatch_mob_check_member_boxed(call).await,
            TOOL_MOB_MEMBER_INBOX => self.dispatch_mob_member_inbox_boxed(call).await,
            TOOL_MOB_MEMBER_INPUT_CAUSE => self.dispatch_mob_member_input_cause_boxed(call).await,
            TOOL_MOB_MEMBER_LOAD => self.dispatch_mob_member_load_boxed(call).await,
            TOOL_MOB_LIST_MEMBERS => self.dispatch_mob_list_members_boxed(call).await,
            TOOL_MOB_LIST => self.dispatch_mob_list_boxed(call).await,
            TOOL_MOB_WIRE => self.dispatch_mob_wire_boxed(call).await,
            TOOL_MOB_UNWIRE => self.dispatch_mob_unwire_boxed(call).await,
            TOOL_MOB_PROFILE_CREATE => self.dispatch_mob_profile_create_boxed(call).await,
            TOOL_MOB_PROFILE_GET => self.dispatch_mob_profile_get_boxed(call).await,
            TOOL_MOB_PROFILE_LIST => self.dispatch_mob_profile_list_boxed(call).await,
            TOOL_MOB_PROFILE_UPDATE => self.dispatch_mob_profile_update_boxed(call).await,
            TOOL_MOB_PROFILE_DELETE => self.dispatch_mob_profile_delete_boxed(call).await,
            TOOL_MOB_PROFILE_LIST_SOURCES => {
                self.dispatch_mob_profile_list_sources_boxed(call).await
            }
            _ => Err(ToolError::not_found(call.name)),
        }
    }
}

// ─── MobToolsFactory implementation ─────────────────────────────────────

/// Factory that captures `MobMcpState` and produces `AgentMobToolSurface`
/// instances with session-scoped bindings.
///
/// Passed to `SessionBuildOptions.mob_tools` by surfaces that enable mob
/// tools. The factory is invoked inside `build_agent()` with session-specific
/// arguments (session ID, ops lifecycle, comms runtime).
pub struct AgentMobToolSurfaceFactory {
    state: Arc<MobMcpState>,
}

impl AgentMobToolSurfaceFactory {
    /// Create a new factory wrapping the given mob state.
    pub fn new(state: Arc<MobMcpState>) -> Self {
        Self { state }
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl meerkat_core::service::MobToolsFactory for AgentMobToolSurfaceFactory {
    async fn build_mob_tools(
        &self,
        args: meerkat_core::service::MobToolsBuildArgs,
    ) -> Result<Arc<dyn AgentToolDispatcher>, Box<dyn std::error::Error + Send + Sync>> {
        let Some(authority_context) = args.authority_context else {
            return Ok(Arc::new(EmptyAgentToolSurface));
        };
        if !authority_context.is_generated_authority_context() {
            return Ok(Arc::new(EmptyAgentToolSurface));
        }
        let session_id_str = args.session_id.to_string();
        // Only a hint, read without restoring: this build may run inside the
        // persistent restore that is rebuilding this member.
        let implicit_mob_id = self
            .state
            .restored_implicit_mob_for_bridge_session(&session_id_str)
            .await;

        // Extract parent canonical comms identity for wiring helpers.
        let comms_peer_id = args.comms_runtime.as_ref().and_then(|r| r.peer_id());
        // Use the shared effective-authority handle if provided (runtime-backed
        // sessions). The agent/turn owner updates this handle via
        // apply_session_effects; mob tools read from it for authorization.
        // Falls back to a local handle for non-runtime paths.
        let effective_authority_handle = args
            .effective_authority
            .unwrap_or_else(|| Arc::new(std::sync::RwLock::new(authority_context)));
        let parent_tool_access_policy_source = match &args.snapshot_context {
            meerkat_core::service::MobToolSnapshotContext::ParentOwned(authority) => {
                ParentToolAccessPolicySource::Resolved(authority.resolved_tool_access_policy())
            }
            meerkat_core::service::MobToolSnapshotContext::Standalone => {
                ParentToolAccessPolicySource::LegacySessionMetadata
            }
        };
        if matches!(
            &parent_tool_access_policy_source,
            ParentToolAccessPolicySource::Resolved(Some(
                meerkat_core::ops::ToolAccessPolicy::Inherit
            ))
        ) {
            return Err(std::io::Error::other(
                "mob tool creator policy must be resolved before surface construction",
            )
            .into());
        }
        let surface = AgentMobToolSurface::new_with_effective_authority_and_policy_source(
            Arc::clone(&self.state),
            implicit_mob_id,
            effective_authority_handle,
            parent_tool_access_policy_source,
            args.model,
            Some(args.provider),
            args.self_hosted_server_id,
            args.session_id,
            args.comms_name,
            comms_peer_id,
            args.comms_runtime,
            args.snapshot_context,
        )
        .with_tool_discovery(args.tool_discovery);
        Ok(Arc::new(surface))
    }
}

struct EmptyAgentToolSurface;

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl AgentToolDispatcher for EmptyAgentToolSurface {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        Vec::<Arc<ToolDef>>::new().into()
    }

    async fn dispatch(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        Err(ToolError::not_found(call.name))
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl AgentToolDispatcher for AgentMobToolSurface {
    fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
        meerkat_core::ToolCatalogCapabilities {
            exact_catalog: self.tool_discovery.asks_for_deferral(),
            may_require_catalog_control_plane: false,
        }
    }

    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        Arc::clone(&self.tools)
    }

    async fn dispatch(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        self.dispatch_with_context(call, &meerkat_core::ToolDispatchContext::default())
            .await
    }

    async fn dispatch_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &meerkat_core::ToolDispatchContext,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        self.dispatch_with_context_stack_bounded(call, context, None)
            .await
    }

    /// A call the agent loop resolved a plan for. `delegate` reads the
    /// call's outside bound from the plan (the narrowest deadline the plan
    /// carries) and, from the context, when the dispatcher started the
    /// timer that bound counts from, and ends by itself before it. Like the
    /// trait's default, only a Fast plan is lowered to an ordinary dispatch.
    async fn dispatch_resolved_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &meerkat_core::ToolDispatchContext,
        plan: &meerkat_core::ResolvedToolExecutionPlan,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        match plan.mode() {
            meerkat_core::ToolExecutionMode::Fast => {
                let bound = DelegateCallBound {
                    entered: meerkat_core::time_compat::Instant::now(),
                    outside: plan.deadlines().effective_timeout(),
                    dispatch_started: context.dispatch_started(),
                    caller_bound: context.outer_call_bound(),
                };
                self.dispatch_with_context_stack_bounded(call, context, Some(bound))
                    .await
            }
            meerkat_core::ToolExecutionMode::Streaming
            | meerkat_core::ToolExecutionMode::Detached => Err(ToolError::unavailable(
                call.name,
                ToolUnavailableReason::ExecutionModeOwnerUnavailable,
            )),
        }
    }

    fn capabilities(&self) -> meerkat_core::agent::DispatcherCapabilities {
        meerkat_core::agent::DispatcherCapabilities {
            ops_lifecycle: true,
        }
    }

    /// delegate, fork_off and council own their lifetime bound (delegate's
    /// wait, max_run_secs, the council deadline), so the agent loop's default
    /// tool deadline must not cut them when they block for their result.
    /// delegate still ends by that deadline: it reads it from its call's
    /// plan and ends by itself a little before it.
    fn tool_catalog(&self) -> Arc<[meerkat_core::ToolCatalogEntry]> {
        self.tools()
            .iter()
            .map(|tool| {
                let entry = meerkat_core::ToolCatalogEntry::session_inline(Arc::clone(tool), true);
                if matches!(
                    tool.name.as_str(),
                    TOOL_DELEGATE | TOOL_FORK_OFF | TOOL_COUNCIL
                ) {
                    entry.with_execution_contract(
                        meerkat_core::ToolExecutionContract::default().with_tool_owned_deadline(),
                    )
                } else {
                    entry
                }
            })
            .collect::<Vec<_>>()
            .into()
    }

    fn bind_ops_lifecycle(
        self: Arc<Self>,
        _registry: Arc<dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry>,
        owner_bridge_session_id: SessionId,
    ) -> Result<meerkat_core::agent::BindOutcome, meerkat_core::agent::OpsLifecycleBindError> {
        if Arc::strong_count(&self) != 1 {
            return Err(meerkat_core::agent::OpsLifecycleBindError::SharedOwnership);
        }
        let this = Arc::try_unwrap(self)
            .map_err(|_| meerkat_core::agent::OpsLifecycleBindError::SharedOwnership)?;
        Ok(meerkat_core::agent::BindOutcome::Bound(Arc::new(Self {
            state: this.state,
            cached_implicit_mob_id: this.cached_implicit_mob_id,
            effective_authority: this.effective_authority,
            parent_tool_access_policy_source: this.parent_tool_access_policy_source,
            control_principal: this.control_principal,
            tools: this.tools,
            tool_discovery: this.tool_discovery,
            owner_bridge_session_id,
            model: this.model,
            provider: this.provider,
            self_hosted_server_id: this.self_hosted_server_id,
            comms_name: this.comms_name,
            comms_peer_id: this.comms_peer_id,
            comms_runtime: this.comms_runtime,
            snapshot_context: this.snapshot_context,
        })))
    }
}

// ─── Tool definitions ────────────────────────────────────────────────────

fn tool_def(name: &str, description: &str, input_schema: serde_json::Value) -> Arc<ToolDef> {
    Arc::new(ToolDef {
        audience: Default::default(),
        name: name.into(),
        description: description.to_string(),
        input_schema,
        provenance: Some(ToolProvenance {
            kind: ToolSourceKind::Mob,
            source_id: "mob".into(),
            artifact: None,
        }),
    })
}

/// Single schema source for every agent-facing mob tool: derive the
/// `input_schema` from the same typed argument struct that
/// [`AgentMobToolSurface`] deserializes from (`schema_for!`). This mirrors the
/// public MCP surface (`public_mcp::typed_schema`) and removes the
/// hand-authored `json!` schema literals that could drift from the deserialize
/// path (remediation rows #32/#157).
fn typed_schema<T: JsonSchema>() -> Value {
    // K1: ONE infallible schema generator (the core schema module owns the
    // tool-input schema contract) — no fail-open `{"type": "object"}` null
    // schema fallback.
    meerkat_core::schema::tool_input_schema_for::<T>()
}

#[cfg(test)]
fn build_tool_defs() -> Arc<[Arc<ToolDef>]> {
    build_tool_defs_with_profile_support(false, false, false)
}

fn build_tool_defs_with_profile_support(
    has_profile_store: bool,
    has_snapshot_provider: bool,
    _can_run_adaptive_packs: bool,
) -> Arc<[Arc<ToolDef>]> {
    let mut defs = vec![
        tool_def(
            TOOL_DELEGATE,
            "Delegate a task to a helper agent.\n\n\
             WHAT IT DOES:\n\
             Creates a disposable helper agent that runs your task autonomously. On first call, \
             an implicit mob is created behind the scenes to manage helpers. Each subsequent call \
             spawns a new helper into that same mob. Helpers are wired back to you for comms \
             (messaging) when your session has a comms identity; the response's wired field \
             tells you whether that wiring succeeded. Helpers run independently -- they do not \
             share your session or memory.\n\n\
             HELPERS ARE DISPOSABLE:\n\
             Each helper gets its own session that exists only for the delegated task. Helpers \
             do not persist between your turns. Once a helper completes or is retired, its session \
             is archived. Use delegate for work you want done and reported back, not for \
             an agent that should stay. A long-term agent (a durable, named member with its \
             own conversation and memory) is made with identity_create, when your tool list \
             has it; mob_create + mob_spawn_member make workers that you manage and retire \
             yourself.\n\n\
             WHEN TO USE DELEGATE vs MOB_*:\n\
             - delegate: Quick one-off tasks with an exact bounded result returned by the call.\n\
             - mob_create + mob_spawn_member: Multi-member teams of workers, custom \
               wiring/flows, reusable profiles, or when you need fine-grained control over \
               backend, runtime_mode, and topology.\n\
             - identity_create (when your tool list has it): a long-term agent that stays \
               after your work: durable, named, with its own conversation and memory. The \
               worker tools do not make one.\n\n\
             TOOLING OPTIONS:\n\
             By default, the helper inherits your current tool set (inherit_parent mode). \
             Override via the tooling parameter:\n\
             - {\"mode\":\"inherit_parent\"} -- default. Helper gets your tools. Add \
               allow_overlay/deny_overlay arrays to narrow the set.\n\
             - {\"mode\":\"minimal\"} -- comms tools only (send, send_message, \
               reply_to_peer, send_request, send_response, peers, acknowledge_arrival). \
               Lightweight helper.\n\
             - {\"mode\":\"profile\",\"source\":{\"type\":\"realm_profile\",\"name\":\"my-profile\"}} \
               -- use a saved realm profile for model + tool config.\n\
             - {\"mode\":\"profile\",\"source\":{\"type\":\"inline\",\"model\":\"claude-sonnet-4-6\",\
               \"tools\":{\"builtins\":true,\"shell\":true,\"comms\":true}}} -- inline profile.\n\n\
             RESULT CONTRACT:\n\
             The call returns once the exact admitted helper turn reaches its committed \
             terminal boundary. result_label names the returned bounded result and \
             max_text_bytes sets its UTF-8 byte ceiling. The response includes explicit \
             truncation state, exact session attribution, usage, and any retirement cleanup debt. \
             A helper whose turn completed is answered as a result whatever its retirement \
             then does. When that retirement had not finished by the time the call had to \
             answer, the result also carries helper end_pending and a system_notice (no \
             other result has a helper field): the retirement goes on without the call, \
             mob_check_member with the result's mob_id and the helper's member_id answers \
             member_retired once the helper is gone, mob_retire_member with the same ids \
             retires it if it stays, and you get no later notice of its end.\n\n\
             HOW LONG IT WAITS, AND WHAT HAPPENS THEN:\n\
             The call waits as long as the call itself may run (its tool deadline, less a \
             short margin). max_run_secs sets a shorter wait; a longer one is clamped to what \
             the call may run, and the answer says so (max_run_limited_by). When the wait is \
             over and the helper has not answered, the call starts the helper's cleanup (a \
             cancel of its run, then its retirement) and answers an error whose data says \
             what became of the helper (its cleanup can still be under way or can have \
             failed): kind \
             delegate_helper_ended, reason (max_run_elapsed, turn_failed, not_started, \
             run_lost), helper (cancelled_and_retired, retired, already_gone, not_seated, \
             end_pending, mob_not_running, retirement_failed, unknown), mob_id, member_id, \
             member_ref, session_id, max_run_secs and session_manages_mob. After \
             cancelled_and_retired, retired, already_gone or not_seated (no helper was \
             started) there is no helper left to look for, and nothing is left to do: the ids \
             are for the record. end_pending and unknown mean \
             the cancel and retirement go on without this call: mob_check_member with the \
             mob_id and member_id the error names answers member_retired once the helper is \
             gone, and member_not_found if it never was seated. A helper that stays (after \
             end_pending or unknown, or with retirement_failed or mob_not_running) is yours to \
             check and retire with mob_check_member and mob_retire_member only when \
             session_manages_mob is true (your session manages its implicit mob once one of \
             its delegates has returned a result). When it is false those two tools are \
             refused for a helper that is still a member, the ids give you no right, and the \
             host retires the helper: the error's text says which of the two applies. \
             A helper that should outlive the call is not a \
             delegate helper: use mob_spawn_member.\n\n\
             THE HELPER'S OWN TOOL CALLS, AND NESTING:\n\
             A tool call your helper makes is bounded by what this call still waits, less \
             room for the helper to report (30 seconds, or a quarter of what is left when that \
             is shorter): a slow tool ends inside the helper and the helper tells you, and the \
             timeout it reports can be shorter than the tool's configured deadline. A tool \
             with a shorter deadline of its own keeps it. A delegate your helper makes itself \
             waits what this call has left; if you are such a helper and your caller's wait \
             leaves your delegate under 30 seconds, the delegate is refused before anything is \
             started (reason not_started, helper not_seated, no mob_id): do the work yourself \
             or report. A helper's long model call is not bounded this way: it ends with this \
             call's wait, cancelled. A helper placed on another host runs under that host's \
             tool deadlines.\n\n\
             WHERE THE HELPER LIVES:\n\
             A helper is a member of your session's implicit mob, not of the mob you are a \
             member of. The result names that mob (mob_id), and so does every error from the \
             point that mob exists (data.mob_id, with data.member_id). An error before that \
             point (wrong arguments, a refused call) names no mob: nothing was created. Use \
             that mob_id with mob_check_member, mob_list_members and mob_retire_member; a \
             member id looked up in another mob answers member_not_found for that mob.\n\n\
             EXAMPLES:\n\
             1. Quick one-off: {\"task\": \"Summarize the README.md file and send me the result\"}\n\
             2. Longer task with polling: {\"task\": \"Run the full test suite and report failures\", \
                \"member_id\": \"test-runner\", \"tooling\": {\"mode\": \"inherit_parent\", \
                \"deny_overlay\": [\"delegate\"]}} -- then later call mob_check_member to see \
                the result.",
            typed_schema::<DelegateArgs>(),
        ),
        tool_def(
            TOOL_CONCLUDE_OBJECTIVE,
            "Conclude the current kickoff objective with its final answer. The objective and member are pre-addressed from this turn; supply only the final outcome.",
            typed_schema::<ConcludeObjectiveArgs>(),
        ),
        tool_def(
            TOOL_MOB_CREATE,
            "Create a new explicit mob with full control over profiles, wiring, and flows.\n\n\
             WHAT IS A MOB:\n\
             A mob is a managed group of agent members that can communicate, share tasks, and \
             coordinate via wiring rules. Unlike delegate (which creates a temporary implicit mob), \
             mob_create gives you full control over the mob's lifecycle, member profiles, \
             communication topology, and execution flows.\n\n\
             WHEN TO USE mob_create vs delegate:\n\
             - Use delegate for quick one-off helpers that run a single task and are discarded.\n\
             - Use mob_create when you need: multiple coordinated members, custom communication \
               wiring, flow-based execution (repeat_until loops), named profiles for role-based \
               spawning, or a team of workers that persists across your interactions.\n\
             - Use identity_create (when your tool list has it) for a long-term agent: a \
               durable, named member with its own conversation and memory that stays after \
               your work. A mob you create holds workers you manage and retire.\n\n\
             KEY DEFINITION FIELDS:\n\
             - id: Unique mob identifier (string). An id that starts with \"council--\" is \
               reserved for temporary councils and is refused; choose another id.\n\
             - profiles: Named role templates (inline or realm profile references) that members \
               are spawned from. Each profile specifies model, tools, skills, and runtime_mode.\n\
             - wiring: Rules for automatic peer connections between members (e.g., hub-spoke, \
               mesh, or custom patterns).\n\
             - flows: Named flow definitions for structured execution (e.g., repeat_until loops).\n\
             - backend: Default backend for members. \"session\" (default) runs within the session \
               runtime. \"external\" delegates to an external process.\n\
             - topology: Optional role dispatch policy.\n\n\
             TYPICAL WORKFLOW:\n\
             1. mob_create with profiles and wiring rules.\n\
             2. mob_spawn_member for each role (e.g., \"researcher\", \"writer\").\n\
             3. mob_check_member or mob_list_members to monitor progress.\n\
             4. mob_retire_member when a member's work is done.\n\
             5. mob_destroy to clean up the mob and all remaining members.",
            typed_schema::<MobCreateArgs>(),
        ),
        tool_def(
            TOOL_MOB_DESTROY,
            "Destroy an explicit mob and archive all its members' sessions.\n\n\
             Only works on mobs created via mob_create. Cannot destroy implicit mobs created \
             by delegate (those are cleaned up automatically when your session ends). \
             Retire individual members first if you need their final output before destroying.",
            typed_schema::<MobIdArgs>(),
        ),
        tool_def(
            TOOL_MOB_SPAWN_MEMBER,
            "Spawn a new member into an explicit mob from a named profile.\n\n\
             The profile parameter references a role name defined in the mob's definition.profiles \
             map (set during mob_create). The member inherits the profile's model, tools, skills, \
             and runtime_mode unless overridden here.\n\n\
             RUNTIME_MODE:\n\
             - \"autonomous_host\" (default): The member runs autonomously in a long-lived host \
               loop. It processes its initial_message and any subsequent comms messages without \
               further prompting from you. Best for workers that run to completion on their own.\n\
             - \"turn_driven\": The member only runs when explicitly given a turn. Use for \
               members you want to control step-by-step.\n\n\
             BACKEND:\n\
             - \"session\" (default): Member runs within the session runtime. Supports full \
               session persistence, compaction, and event streaming.\n\
             - \"external\": Member delegates execution to an external process.\n\n\
             AUTO_WIRE_PARENT:\n\
             When true and you are a member of the target mob (you spawn into your own mob), \
             the new member is wired to you: you trust each other and can message each \
             other. When you are not a member of the target mob (for example a mob you \
             created with mob_create), nothing is wired to you. Default false: nothing is \
             wired to you unless the mob's wiring rules do it.\n\
             The result says what happened: wired is true only when you and the new member \
             are wired peers now, and parent_wiring is member_peer, not_requested, \
             caller_outside_mob or not_wired.\n\n\
             TOOLING OVERRIDE:\n\
             If provided, overrides the profile's model/tool config for this specific member. \
             Same options as delegate's tooling parameter: inherit_parent, minimal, or profile \
             (realm_profile or inline). Useful for spawning the same role with different models \
             or restricted tool sets.\n\n\
             You can spawn multiple members from the same profile with different member_ids \
             to create parallel workers (e.g., spawn 3 \"researcher\" members with different tasks).",
            typed_schema::<SpawnMemberArgs>(),
        ),
        tool_def(
            TOOL_FORK_OFF,
            "Fork yourself into a durable child that runs one task from your committed transcript.\n\n\
             Usually the call returns at once with status \"running\", the child's agent_identity and a job_id, and the child works in the background. When it finishes, its outcome (bounded final text, or the error) is written into your transcript as a System entry \"Background fork_off job <job_id> finished\", which you can refer back to on later turns. If you are mid-turn at that point, your next model call in the same turn sees it (or, if your turn ends before another model call, you get one follow-up turn with it); if you are idle you get a new turn with it. On hosts that cannot deliver later (one-shot runs) the call instead waits and returns the result directly.\n\n\
             There is no default deadline; set max_run_secs to have the child's run cancelled and the child retired after that long. The child and anything it forks belong to you: check them with mob_check_member, list them with mob_list_members, and end them with mob_retire_member (retiring a member retires its descendants). A child whose turn fails is retired automatically; a finished child stays seated until you retire it, so retire children you no longer need.",
            typed_schema::<ForkOffArgs>(),
        ),
        tool_def(
            TOOL_COUNCIL,
            "Convene a bounded council of existing mob members for decision support.\n\n\
             Each participant is forked at its source execution owner, preserving that member's \
             transcript prefix, tools, auth, realm, and filesystem boundaries. The forks are seated \
             in a real short-lived mob, wired together, run for bounded sequential rounds, and \
             cleaned up automatically. Use this when a decision benefits from several existing \
             specialists debating from their native contexts; use delegate for independent one-off \
             work and fork_off for one durable continuation of the current member.\n\n\
             Supply source participants as mob_id/member_id plus the role they should play in the \
             discussion. The tool resolves and copies their existing profiles; you do not construct \
             a temporary mob definition. The default merge asks the last participant for a bounded \
             summary. council_id is optional and should be supplied only when you need an explicit \
             idempotency key across retries. Usually the call returns at once with status \
             \"running\", the council_id and a job_id, and the sealed result is written into \
             your transcript as a System entry \"Background council job <job_id> finished\" when \
             the council ends: at your next model call if you are mid-turn then (or in one \
             follow-up turn if your turn ends first), or in a new turn if you are idle. On \
             one-shot hosts the call waits and returns the result directly. \
             timeout_seconds is the council's own deadline.",
            typed_schema::<CouncilArgs>(),
        ),
        tool_def(
            TOOL_MOB_RETIRE_MEMBER,
            "Retire a mob member and archive its session.\n\n\
             Retirement is graceful: the member's session is archived (preserving its history) \
             and it is removed from the mob roster. The member can no longer receive messages \
             or run turns after retirement. Retiring a member also retires every member it \
             forked (its fork_off children and their descendants), deepest first. The mobs the \
             retired member created itself and its delegates end with its session: each at \
             its next load, at the latest the next start of the host. Use \
             mob_check_member first if you need the member's final output before retiring it.\n\n\
             Retired members cannot be re-spawned. To replace a retired member, spawn a new \
             one with a different member_id using the same profile.",
            typed_schema::<MemberArgs>(),
        ),
        tool_def(
            TOOL_MOB_CHECK_MEMBER,
            "Check a member's execution status, output preview, and token usage.\n\n\
             Returns the member's status (active, retiring, broken, completed or unknown), \
             `output_preview`, the most recent assistant text in its session, and cumulative \
             token usage, and `standing`: one \
             word that says where the member stands (finished, running, retiring, broken, \
             no_run_open, run_state_unread or unknown). `note` opens with that word's \
             sentence. finished means its retirement is recorded and it takes no more work; \
             unknown means the mob has no record of it; no_run_open means it is seated with \
             no turn open (its queued inputs and pending operations are not read, so this is \
             not a promise that it is idle); run_state_unread means the run state could not \
             be read.\n\n\
             POLLING GUIDANCE:\n\
             Members in autonomous_host mode run asynchronously. Rather than polling in a \
             tight loop, check at reasonable intervals (e.g., after completing your own work \
             steps). For multi-member mobs, use mob_list_members to get all statuses at once \
             instead of checking each member individually.\n\n\
             PUSH vs PULL:\n\
             Members can proactively send you results via comms (send_message/send_request). \
             If you gave the member instructions to report back when done, wait for its comms \
             message rather than polling. Use mob_check_member as a fallback or when you need \
             token usage information that comms messages do not include.\n\n\
             COST/PERFORMANCE:\n\
             This call is lightweight (reads from local state, no LLM calls). Safe to call \
             frequently, but unnecessary polling wastes your own turns. It never waits for \
             the member's running turn: while the member is mid-turn, progress.run_state is \
             \"run_open\" and output_preview and tokens_used are as of its last completed turn.\n\n\
             WHAT THE PREVIEW IS:\n\
             output_preview is the most recent assistant text in the member's session, not a \
             report of how its last turn ended. A turn that declared no action without text \
             writes none, so an earlier answer stays there. How a run ended is not part of \
             this status: the session's read (session/no_action_record) answers the record \
             of a run that ended by declaring no action, with that run's id and its reason.",
            typed_schema::<MemberArgs>(),
        ),
        tool_def(
            TOOL_MOB_MEMBER_INBOX,
            "See what a member was sent that has not been dealt with yet, and from whom.\n\n\
             Returns, for one member you own or manage: `queued` (items its comms queue holds \
             that its runtime has not taken yet), `waiting` (admitted inputs that wait for a \
             run) and `running` (inputs a run has taken), each row with who sent it (`from`) \
             and its clocks, and `senders`, the counts of those per sender. No row holds the \
             content of a message.\n\n\
             WHAT YOU ARE SHOWN:\n\
             Only the rows of senders you are shown. `completeness` says whether the answer \
             may leave something out because of who asked: `may_be_incomplete` never says \
             what or how much. `delivered` (the hand-offs the queue still keeps a row of) and \
             `ended` (the most recently ended inputs) are read only for a caller entitled to \
             see every member; otherwise each reads {\"state\": \"hidden\"}. A part that could \
             not be read says {\"state\": \"not_observed\", \"cause\": ...}; that is not an \
             empty list.\n\n\
             WHEN TO USE:\n\
             To see whether a member has work queued or running before you send it more, or \
             why it has not answered yet. It reads local state, sends nothing to the member \
             and does not wake it.",
            typed_schema::<MemberArgs>(),
        ),
        tool_def(
            TOOL_MOB_MEMBER_INPUT_CAUSE,
            "See what one input of a member answers and what it replaced.\n\n\
             Takes the `input_id` of a row that mob_member_inbox returned for a member you \
             own or manage. Returns `cause`:\n\
             - {\"state\": \"observed\", \"value\": {...}} with `answers` (the id of the \
             delivery the input's message says it answers; left out when it names none), \
             `replaced_by` (the input that took this one's place, when this one ended \
             superseded; left out otherwise) and `replaces`.\n\
             - {\"state\": \"not_shown\"} when no input you are shown has that id. An input \
             of a sender you are not shown, an input your inbox answer would leave out and \
             an id the member does not hold all read so; nothing tells them apart.\n\
             - {\"state\": \"not_observed\", \"cause\": ...} when the member's inputs could \
             not be read.\n\n\
             WHAT IT REPLACED:\n\
             A sender can mark a message as its latest word on a topic (`brief` of \
             send_message). While the member has not read that sender's earlier message on \
             the topic, the later one takes its place and the earlier one ends superseded. \
             `replaces` is {\"state\": \"observed\", \"value\": {\"inputs\": [...], \
             \"complete\": true|false}}: the inputs that ended superseded by this one, oldest \
             end first. `complete` false means older ended inputs lie beyond what was read, \
             so an empty list then means not known, not none. For a caller who is not \
             entitled to see every member `replaces` reads {\"state\": \"hidden\"} on every \
             answer, and an input that has ended reads `not_shown`.\n\n\
             No content of a message is read or returned: ids only. The call reads local \
             state, sends nothing to the member and does not wake it.",
            typed_schema::<MemberInputArgs>(),
        ),
        tool_def(
            TOOL_MOB_MEMBER_LOAD,
            "See how loaded a member is: its work in flight, the deliveries parked behind \
             its admission, its health, and the limit that bounds the parked deliveries.\n\n\
             Returns, for one member you own or manage: `queue` (`in_flight`: the member's \
             open run, pending tool calls and pending operations; `parked`: deliveries \
             waiting behind its admission), `health` (healthy, degraded, wedged or unknown) \
             and `limits.admission_lane_capacity`, the most deliveries one member's lane \
             parks; one more is refused. The limit is the same for every mob.\n\n\
             HOW TO READ A FACT:\n\
             Each fact is {\"state\": \"observed\", \"value\": ...} or {\"state\": \
             \"not_observed\", \"cause\": \"never_observed\"}. An observed 0 is a zero; a \
             fact that was not read is never a zero. `in_flight` and `health` are as of the \
             last status read that observed the member; mob_check_member is a status read: \
             call it on the member to read them again. A status read that meets the member \
             in a turn may answer without observing it. These two facts then stay as they \
             were, or never_observed if no status read has observed the member, and a \
             mob_check_member call's own `progress.run_state` says whether a run is open. \
             `parked` is read as this call is answered.\n\n\
             WHEN TO USE:\n\
             Before you send a member more work, or to see whether a member is backed up or \
             wedged. It reads local state, sends nothing to the member and does not wake it.",
            typed_schema::<MemberArgs>(),
        ),
        tool_def(
            TOOL_MOB_LIST_MEMBERS,
            &format!(
                "List all members of a mob with their status and session info.\n\n\
             Returns each member's id, profile, status (active, retiring, broken, completed \
             or unknown), runtime_mode, \
             and session metadata. More efficient than calling mob_check_member on each member \
             individually when you need a status overview of the whole mob.\n\n\
             The list reads the roster only. To learn where the mob as a whole stands, pass \
             include_standing: true (it needs manage scope over the mob): the result then also \
             carries `standing`, one word with a sentence: busy, idle, finished (completed or \
             destroyed), closed (with the reason), stopped, or unknown with `causes`, each \
             piece of evidence the read could not read or validate (observation_timed_out \
             when the mob did not answer in time). It says idle only when nothing is in \
             flight and every piece of evidence was read and held still; a quiet mob it \
             could not read completely reads unknown, which is not idle. Idle is the mob's \
             own work only, at that moment: it may be busy again when you next act. While a \
             member of the mob owns a mob of its own with members, the mob by itself reads \
             unknown with the cause owned_mob_members_unread. The host reads the mob \
             together with the mobs below it that you manage too, and answers for all of \
             those: idle when they are all quiet and nothing moved while they were read, \
             busy when one of them is working. Such an answer \
             carries `composed`, with what the mob said by itself (own_standing, \
             own_causes), and its counts are still the mob's own. A mob below that you do \
             not manage, that keeps a member from your member tools, or that is not loaded, \
             is left out as if it were not there: the \
             answer says nothing of it, not that it exists and not what it is doing. If a \
             mob below that was read can be called neither idle nor busy, the answer is \
             unknown with that cause. Every `standing` carries `covers`, always in the same \
             words, whatever was read: \"{MOB_STANDING_COVERS}\". You may view a mob that \
             you manage and whose host keeps none of its members from your member tools. \
             So idle here is never a statement about a mob below that you may not view or \
             that is not loaded. If a member of this mob itself is kept from your member \
             tools, or this host cannot look below the mob for you, nothing below is read \
             and the answer is never idle: where the mob itself is quiet it is unknown \
             with that cause. \
             Asking costs the mob one step of its own work loop, in which it reads its \
             members, so ask when you need the answer, not on every list. Without manage \
             scope the result has no `standing`, asked or not: you are told about your own \
             members, not about the mob as a whole.\n\n\
             Without manage scope over the mob, you see only the members you own: the members \
             you forked and, transitively, the members they forked. A member the mob's host \
             keeps from your member tools is not listed, with manage scope too."
            ),
            typed_schema::<ListMembersArgs>(),
        ),
        tool_def(
            TOOL_MOB_LIST,
            "List all mobs managed by this agent.\n\n\
             Returns both explicit mobs (created via mob_create) and implicit mobs (created \
             automatically by delegate). Each entry includes the mob_id, member count, and \
             creation metadata. Use this to discover mob_ids for mob_list_members or mob_destroy.\n\n\
             On a host that loads mobs on demand, a mob that is not loaded is listed with the \
             status Dormant, or Stopped when it was stopped before it was unloaded, when your \
             own session created it with these tools or you hold a manage grant over it (the \
             mob your delegate calls use, for one). A mob the host has not read since it \
             started is listed once it is loaded: name it by its mob_id to use it.",
            typed_schema::<NoParamsArgs>(),
        ),
        tool_def(
            TOOL_MOB_WIRE,
            "Wire a mob member to another local member or an external binding.\n\n\
             Creates a comms trust relationship so the wired members can exchange messages. \
             For local members (both in the same mob roster), wiring is bidirectional. \
             For external peers (outside the roster), trust is added on the local member's side.\n\n\
             PEER TARGET TYPES:\n\
             - {\"local\": \"member-id\"} — another member in the same mob roster.\n\
             - {\"external_binding\": {\"name\": \"peer-name\", \"address\": \"tcp://host:port\", \
               \"identity\": {\"kind\": \"ed25519_public_key\", \"public_key\": \"ed25519:...\"}}} \
               — a typed external binding request resolved by the mob authority.",
            typed_schema::<WireArgs>(),
        ),
        tool_def(
            TOOL_MOB_UNWIRE,
            "Remove a wiring relationship between a mob member and a peer.\n\n\
             Removes the comms trust relationship established by mob_wire. \
             Use {\"local\": \"member-id\"} for roster peers or \
             {\"external\": {\"name\": \"peer-name\"}} for an external binding handle.",
            typed_schema::<UnwireArgs>(),
        ),
    ];

    if has_profile_store {
        defs.push(tool_def(
            TOOL_MOB_PROFILE_CREATE,
            "Create a new realm profile -- a reusable template for spawning mob members.\n\n\
             WHAT IS A PROFILE:\n\
             A realm profile defines the model, tool surface, skills, peer description, backend, \
             and runtime mode for a mob member. Once created, it can be referenced by name when \
             spawning members via mob_spawn_member or delegate (tooling.source.type = \
             \"realm_profile\"). This avoids repeating the same configuration across multiple spawns.\n\n\
             WHEN TO USE PROFILES vs DELEGATE:\n\
             - delegate with no tooling: Quick one-off, inherits your tools. No profile needed.\n\
             - delegate with inline tooling: One-off with custom model/tools. No profile needed.\n\
             - Profiles: When you spawn multiple members with the same config (e.g., 5 workers \
               all using the same model + tools), or when you want to version and update the \
               config independently of spawn calls.\n\n\
             PROFILE FIELDS:\n\
             - model (required): LLM model name, e.g. \"claude-sonnet-5-5\".\n\
             - tools: {builtins: bool, shell: bool, comms: bool, memory: bool, mob: bool, \
               schedule: bool, image_generation: bool, read_only: bool}. Each defaults to false. \
               tools.web_search is an optional bool: omit it to leave web search to the \
               member's build, true enables web search, false disables it. \
               read_only enforces at the execution gate that the member may only call tools \
               declared read-only (shell and MCP tools are refused; a spawn cannot widen it). \
               tools.placed_work_orders is an optional bool: true gives the members of this \
               profile that are placed on another host the four work order tools of a placed \
               member (workgraph_order_pending, workgraph_order_get, workgraph_order_accept, \
               workgraph_order_decline). It is read from the profile a role names, never from \
               a spawn's own override profile, changes nothing for a member on this host, and \
               needs a member host that serves work orders and a mob with a WorkGraph \
               service.\n\
             - skills: Array of skill names to load.\n\
             - peer_description: Human-readable role description visible to other members.\n\
             - runtime_mode: \"autonomous_host\" (default) or \"turn_driven\".\n\
             - backend: \"session\" (default) or \"external\".\n\
             - external_addressable: Whether the member can receive turns from external callers.\n\n\
             EXAMPLE PROFILE:\n\
             {\"model\": \"claude-sonnet-5-5\", \"tools\": {\"builtins\": true, \"shell\": true, \
             \"comms\": true}, \"skills\": [\"code-review\"], \"peer_description\": \"Code reviewer \
             that analyzes PRs\", \"runtime_mode\": \"autonomous_host\"}\n\n\
             LIFECYCLE:\n\
             1. mob_profile_create -- creates the profile (returns revision 0).\n\
             2. mob_profile_get -- read back the profile and its current revision.\n\
             3. mob_profile_update -- modify the profile (requires expected_revision for safety).\n\
             4. mob_profile_delete -- remove the profile when no longer needed.\n\n\
             REUSE ACROSS SPAWNS:\n\
             After creating a profile named \"researcher\", spawn multiple members from it:\n\
             - delegate with tooling: {\"mode\":\"profile\",\"source\":{\"type\":\"realm_profile\",\
               \"name\":\"researcher\"}}\n\
             - mob_spawn_member referencing the profile in the mob definition, or with tooling \
               override pointing to the realm profile.",
            typed_schema::<ProfileCreateArgs>(),
        ));
        defs.push(tool_def(
            TOOL_MOB_PROFILE_GET,
            "Get a realm profile by name.\n\n\
             Returns the full profile definition and its current revision number. The revision \
             is needed for mob_profile_update and mob_profile_delete (they require \
             expected_revision to prevent concurrent modification).\n\n\
             INHERITANCE AND OVERRIDES:\n\
             The returned profile shows the stored configuration. When spawning a member, you \
             can further narrow the tool set using allow_overlay/deny_overlay in the tooling \
             parameter without modifying the stored profile. For example, a profile with \
             {\"tools\": {\"builtins\": true, \"shell\": true, \"comms\": true}} can be spawned \
             with deny_overlay: [\"shell_exec\"] to create a member that has builtins and comms \
             but not shell access.",
            typed_schema::<ProfileNameArgs>(),
        ));
        defs.push(tool_def(
            TOOL_MOB_PROFILE_LIST,
            "List all realm profiles.\n\n\
             Returns the name and revision of each stored profile. Use mob_profile_get to \
             retrieve the full definition of a specific profile. Useful for discovering \
             available profiles before spawning members or before creating a new profile \
             to check for name conflicts.",
            typed_schema::<NoParamsArgs>(),
        ));
        defs.push(tool_def(
            TOOL_MOB_PROFILE_UPDATE,
            "Update a realm profile. Requires expected_revision for safe concurrent updates.\n\n\
             WHAT IS expected_revision:\n\
             Every profile has a revision number that increments on each update. You must pass \
             the current revision (from mob_profile_get or the last create/update response) as \
             expected_revision. If the stored revision does not match, the update is rejected \
             with a conflict error -- this prevents you from accidentally overwriting changes \
             made by another agent or process. On conflict, re-read the profile with \
             mob_profile_get, merge your changes with the current state, and retry with the \
             new revision.\n\n\
             The profile field is a full replacement, not a merge. Include all fields you want \
             to keep, not just the ones you are changing.\n\n\
             ALREADY-SPAWNED MEMBERS:\n\
             Updating a profile does not affect members already spawned from it. Only future \
             spawns will use the updated configuration.",
            typed_schema::<ProfileUpdateArgs>(),
        ));
        defs.push(tool_def(
            TOOL_MOB_PROFILE_DELETE,
            "Delete a realm profile.\n\n\
             Requires expected_revision (same as mob_profile_update) to prevent deleting a \
             profile that was modified since you last read it. Get the current revision via \
             mob_profile_get before deleting.\n\n\
             Deleting a profile does not affect members already spawned from it -- they continue \
             running with the configuration they were spawned with. However, future spawn \
             attempts referencing this profile name will fail until a new profile with the \
             same name is created.",
            typed_schema::<ProfileDeleteArgs>(),
        ));
    }

    if has_profile_store && has_snapshot_provider {
        defs.push(tool_def(
            TOOL_MOB_PROFILE_LIST_SOURCES,
            "List visible tool sources grouped by provenance (kind and source).\n\n\
             Returns all tool sources available to you, organized by where they come from: \
             built-in tools, MCP servers, mob tools, comms tools, etc. Each group shows the \
             source kind, source identifier, and the tool names it provides.\n\n\
             Use this to discover what tools are available before creating profiles. When \
             building a profile's tools config or setting up allow_overlay/deny_overlay \
             filters, this tells you the exact tool names you can reference.",
            typed_schema::<NoParamsArgs>(),
        ));
    }

    defs.into()
}

// ─── Argument types ──────────────────────────────────────────────────────

#[derive(Deserialize, JsonSchema)]
struct DelegateArgs {
    /// The task description/prompt for the helper.
    task: String,
    /// Label attached to the exact bounded result.
    result_label: String,
    /// Maximum UTF-8 bytes returned in the exact result, including any
    /// explicit truncation marker.
    max_text_bytes: usize,
    /// Unique identifier for this helper (required; the tool surface does
    /// not allocate member identity).
    #[serde(default)]
    member_id: Option<String>,
    /// The most the helper may run, in seconds. When it has elapsed the
    /// call starts the helper's cleanup (a cancel of its run, then its
    /// retirement) and answers a typed error whose data says what became
    /// of the helper. Omit it to wait as long as the call itself
    /// may; a value above that is clamped to it.
    #[serde(default)]
    #[schemars(range(min = 1))]
    max_run_secs: Option<u64>,
    /// Bound host peer ID for placed execution; omit for the controlling host.
    #[serde(default)]
    placement: Option<WireHostRef>,
    /// Extra instructions appended to the helper's system prompt.
    #[serde(default)]
    additional_instructions: Option<String>,
    /// Controls the helper tool surface. Use {"mode":"inherit_parent"} to
    /// inherit current tools, optionally with allow_overlay/deny_overlay. Use
    /// mode=profile with an inline source to request explicit model/tools.
    #[serde(default)]
    #[schemars(with = "serde_json::Value")]
    tooling: Option<SpawnToolingInput>,
}

/// The model-facing form of [`meerkat_mob::SpawnTooling`]. An inline profile
/// is the public [`MobProfileInput`], so host-only profile fields (MCP server
/// configs, Rust bundles) cannot come from model arguments; naming one is an
/// argument error.
#[derive(Clone, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
enum SpawnToolingInput {
    InheritParent {
        #[serde(default)]
        allow_overlay: Option<Vec<String>>,
        #[serde(default)]
        deny_overlay: Option<Vec<String>>,
    },
    Minimal,
    Profile {
        source: Box<ProfileSourceInput>,
        #[serde(default)]
        allow_overlay: Option<Vec<String>>,
        #[serde(default)]
        deny_overlay: Option<Vec<String>>,
    },
}

#[derive(Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ProfileSourceInput {
    RealmProfile { name: String },
    Inline(Box<MobProfileInput>),
}

impl SpawnToolingInput {
    fn decode(self) -> Result<meerkat_mob::SpawnTooling, String> {
        Ok(match self {
            Self::InheritParent {
                allow_overlay,
                deny_overlay,
            } => meerkat_mob::SpawnTooling::InheritParent {
                allow_overlay,
                deny_overlay,
            },
            Self::Minimal => meerkat_mob::SpawnTooling::Minimal,
            Self::Profile {
                source,
                allow_overlay,
                deny_overlay,
            } => meerkat_mob::SpawnTooling::Profile {
                source: Box::new(match *source {
                    ProfileSourceInput::RealmProfile { name } => {
                        meerkat_mob::ProfileSource::RealmProfile { name }
                    }
                    ProfileSourceInput::Inline(profile) => meerkat_mob::ProfileSource::Inline(
                        Box::new(crate::decode_public_profile(*profile)?),
                    ),
                }),
                allow_overlay,
                deny_overlay,
            },
        })
    }
}

// Unknown fields fail closed. A misspelled or invented argument (a model
// passing a field this tool does not define) must be an argument error the
// model can correct, not a silently ignored intent. Host wrappers that add
// their own fields (Meta's `idle_retire_secs`) strip them before dispatch.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ForkOffArgs {
    /// Stable identity for the child fork. The surface never allocates one.
    member_id: String,
    /// Caller-authored work to perform on the durable fork.
    task: String,
    /// Optional visible guidance for how the child should present its final
    /// answer. This is prompt text, not a validated output schema.
    #[serde(default)]
    expected_output: Option<String>,
    /// Optional committed transcript prefix length. Omit to fork the source's
    /// exact current committed end.
    #[serde(default)]
    message_count: Option<usize>,
    /// Label attached to the exact bounded final assistant text.
    #[serde(default = "fork_off_default_result_label")]
    result_label: String,
    /// Maximum UTF-8 bytes returned, including any truncation marker.
    #[serde(default = "fork_off_default_max_text_bytes")]
    #[schemars(range(min = meerkat_mob::HELPER_RESULT_TRUNCATION_MARKER.len()))]
    max_text_bytes: usize,
    /// Optional limit: cancel the child's run and retire it (and its
    /// descendants) after this many seconds, at least 1. Omit for no limit.
    #[serde(default)]
    #[schemars(range(min = 1))]
    max_run_secs: Option<u64>,
}

#[derive(Deserialize, JsonSchema)]
struct CouncilArgs {
    /// Optional explicit idempotency key. Omit to derive one from this tool call.
    #[serde(default)]
    council_id: Option<String>,
    /// Decision, question, or proposal the council should examine.
    topic: String,
    /// Existing mob members whose native contexts should participate.
    participants: Vec<CouncilParticipantArgs>,
    /// Sequential discussion rounds.
    #[serde(default = "council_default_rounds")]
    #[schemars(range(min = 1, max = meerkat_mob::temporary_council::MAX_TEMPORARY_COUNCIL_ROUNDS))]
    max_rounds: u32,
    /// Total participant turns. Defaults to participants × rounds.
    #[serde(default)]
    #[schemars(range(
        min = 1,
        max = meerkat_mob::temporary_council::MAX_TEMPORARY_COUNCIL_EXCHANGES
    ))]
    max_exchanges: Option<u32>,
    /// Per-exchange UTF-8 result ceiling.
    #[serde(default = "council_default_result_bytes")]
    #[schemars(range(
        min = meerkat_mob::temporary_council::MIN_TEMPORARY_COUNCIL_RESULT_BYTES,
        max = meerkat_mob::temporary_council::MAX_TEMPORARY_COUNCIL_RESULT_BYTES
    ))]
    max_result_bytes: usize,
    /// Absolute execution budget for discussion, merge, and cleanup, in
    /// seconds.
    #[serde(default = "council_default_timeout_seconds")]
    #[schemars(range(
        min = 1,
        max = meerkat_mob::temporary_council::MAX_TEMPORARY_COUNCIL_DURATION.as_secs()
    ))]
    timeout_seconds: u64,
    /// Explicit result merge policy. Defaults to a bounded summary by the last participant.
    #[serde(default)]
    merge: CouncilMergeArgs,
}

#[derive(Deserialize, JsonSchema)]
struct CouncilParticipantArgs {
    /// Mob containing the source member.
    mob_id: String,
    /// Existing source member identity.
    member_id: String,
    /// Role this participant should play in the discussion.
    role: String,
    /// Optional exact committed transcript prefix length; omit for the current head.
    #[serde(default)]
    prefix_message_count: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "policy", rename_all = "snake_case")]
enum CouncilMergeArgs {
    Summary {
        /// Participant index asked to synthesize the decision. Defaults to the last participant.
        #[serde(default)]
        finalizer: Option<u32>,
        /// UTF-8 byte ceiling for the summary.
        #[serde(default)]
        max_bytes: Option<usize>,
    },
    Structured {
        /// Participant index asked to produce the structured decision.
        finalizer: u32,
        schema_id: String,
        schema_version: u32,
        #[schemars(with = "serde_json::Value")]
        json_schema: Value,
        /// UTF-8 byte ceiling for the structured output.
        #[serde(default)]
        max_bytes: Option<usize>,
    },
    SelectedExchanges {
        /// Participant index whose council exchanges are selected.
        participant: u32,
        exchange_sequences: Vec<u32>,
        /// Aggregate UTF-8 byte ceiling.
        #[serde(default)]
        max_bytes: Option<usize>,
    },
    ArtifactReference {
        /// Participant index asked to return a durable artifact claim.
        participant: u32,
        /// UTF-8 byte ceiling for the claim.
        #[serde(default)]
        max_bytes: Option<usize>,
    },
    NoMerge,
}

impl Default for CouncilMergeArgs {
    fn default() -> Self {
        Self::Summary {
            finalizer: None,
            max_bytes: None,
        }
    }
}

const fn council_default_rounds() -> u32 {
    2
}

const fn council_default_result_bytes() -> usize {
    8 * 1024
}

const fn council_default_timeout_seconds() -> u64 {
    5 * 60
}

const AGENT_COUNCIL_NAMESPACE: uuid::Uuid =
    uuid::Uuid::from_u128(0x312d_5af0_861a_4ba8_a35d_d6b4_734a_25b9);

fn agent_council_id(
    owner_bridge_session_id: &SessionId,
    tool_call_id: &str,
    tool_name: &str,
) -> Result<meerkat_mob::temporary_council::TemporaryCouncilId, ToolError> {
    let seed = format!("{owner_bridge_session_id}:{tool_call_id}");
    let id = uuid::Uuid::new_v5(&AGENT_COUNCIL_NAMESPACE, seed.as_bytes());
    // Comms-safe by construction: the id becomes part of every participant's
    // comms name. ("agent:" ids could never seat a comms-enabled member.)
    meerkat_mob::temporary_council::TemporaryCouncilId::new(format!("agent-{}", id.simple()))
        .map_err(|error| {
            ToolError::execution_failed(format!(
                "tool '{tool_name}' could not derive its canonical council id: {error}"
            ))
        })
}

fn council_target_identity(
    call: ToolCallView<'_>,
    targets: &[AgentIdentity],
    index: u32,
) -> Result<AgentIdentity, ToolError> {
    targets
        .get(usize::try_from(index).unwrap_or(usize::MAX))
        .cloned()
        .ok_or_else(|| {
            ToolError::invalid_arguments(
                call.name,
                format!(
                    "participant index {index} is out of range for {} participants",
                    targets.len()
                ),
            )
        })
}

fn lower_agent_council_merge(
    call: ToolCallView<'_>,
    merge: CouncilMergeArgs,
    targets: &[AgentIdentity],
    default_max_bytes: usize,
) -> Result<MergeBackPolicy, ToolError> {
    match merge {
        CouncilMergeArgs::Summary {
            finalizer,
            max_bytes,
        } => {
            let index = finalizer.unwrap_or_else(|| {
                u32::try_from(targets.len().saturating_sub(1)).unwrap_or(u32::MAX)
            });
            Ok(MergeBackPolicy::BoundedTextSummary {
                finalizer: council_target_identity(call, targets, index)?,
                max_bytes: max_bytes.unwrap_or(default_max_bytes),
            })
        }
        CouncilMergeArgs::Structured {
            finalizer,
            schema_id,
            schema_version,
            json_schema,
            max_bytes,
        } => Ok(MergeBackPolicy::StructuredResult {
            finalizer: council_target_identity(call, targets, finalizer)?,
            contract: TemporaryCouncilStructuredContract::new(
                schema_id,
                schema_version,
                json_schema,
            ),
            max_bytes: max_bytes.unwrap_or(default_max_bytes),
        }),
        CouncilMergeArgs::SelectedExchanges {
            participant,
            exchange_sequences,
            max_bytes,
        } => Ok(MergeBackPolicy::SelectedTranscript {
            participant: council_target_identity(call, targets, participant)?,
            exchange_sequences,
            max_bytes: max_bytes.unwrap_or(default_max_bytes),
        }),
        CouncilMergeArgs::ArtifactReference {
            participant,
            max_bytes,
        } => Ok(MergeBackPolicy::DurableArtifactReference {
            participant: council_target_identity(call, targets, participant)?,
            max_bytes: max_bytes.unwrap_or(default_max_bytes),
        }),
        CouncilMergeArgs::NoMerge => Ok(MergeBackPolicy::NoMerge),
    }
}

fn merge_council_definition_dependencies(
    call: ToolCallView<'_>,
    target: &mut MobDefinition,
    source: &MobDefinition,
) -> Result<(), ToolError> {
    for (name, model) in &source.models {
        match target.models.get(name) {
            Some(existing) if existing != model => {
                return Err(ToolError::execution_failed(format!(
                    "tool '{}' found conflicting custom model definitions named '{name}'",
                    call.name
                )));
            }
            Some(_) => {}
            None => {
                target.models.insert(name.clone(), model.clone());
            }
        }
    }
    for (name, skill) in &source.skills {
        match target.skills.get(name) {
            Some(existing) if existing != skill => {
                return Err(ToolError::execution_failed(format!(
                    "tool '{}' found conflicting skill sources named '{name}'",
                    call.name
                )));
            }
            Some(_) => {}
            None => {
                target.skills.insert(name.clone(), skill.clone());
            }
        }
    }
    Ok(())
}

/// Blocking `fork_off` result.
///
/// Neither fork_off payload carries the fork's `cache_inheritance`. That field
/// is prompt-cache accounting for hosts (it stays on
/// [`meerkat_mob::ForkMemberResult`]); request building never reads it, and a
/// mob fork always reports it `unavailable` because the child's cache identity
/// is resolved after the fork. Models read that as the child's prefix being
/// re-billed, which it does not say. The child's real cache cost is in its
/// completion's `usage`.
#[derive(Serialize)]
struct ForkOffResult {
    /// Authoritative mob resolved from the current durable session binding.
    mob_id: String,
    /// Authoritative source member resolved from the current session binding.
    source_member_id: String,
    agent_identity: String,
    member_ref: meerkat_contracts::WireMemberRef,
    fork_session_id: String,
    turn_session_id: String,
    bounded_result: meerkat_contracts::MobBoundedHelperResult,
    usage: meerkat_core::Usage,
    turns: u32,
    tool_calls: u32,
    /// Set when the call blocked because this host cannot deliver a detached
    /// completion; says why in typed form.
    #[serde(skip_serializing_if = "Option::is_none")]
    blocked_because: Option<crate::detached_delivery::DetachedDeliveryUnavailable>,
}

/// `mob_member_load` result: how loaded one member is. It holds this
/// member's facts and the build's limit, and nothing of any other member.
#[derive(Serialize)]
struct MemberLoadResult {
    member_id: String,
    queue: MemberLoadQueue,
    health: meerkat_core::Observed<meerkat_mob::MemberHealthClass, &'static str>,
    limits: MemberLoadLimits,
}

#[derive(Serialize)]
struct MemberLoadQueue {
    /// The member's open run, its pending tool calls and its pending
    /// operations, as the mob last recorded them.
    in_flight: meerkat_core::Observed<u64, &'static str>,
    /// Deliveries waiting behind the member's admission, read as the call
    /// is answered.
    parked: meerkat_core::Observed<usize, &'static str>,
}

/// The limits in force on the mob's member lanes. The capacity is a
/// constant of the build (`meerkat_mob::MEMBER_ADMISSION_LANE_CAPACITY`),
/// the same for every mob and every caller, so it tells a caller nothing
/// of the mob it asked about.
#[derive(Serialize)]
struct MemberLoadLimits {
    /// The most deliveries one member's lane parks; a delivery past it is
    /// refused.
    admission_lane_capacity: usize,
}

/// Why a fact of a `mob_member_load` answer was not read: the mob holds no
/// observation of the member's run yet (its status was never read).
const MEMBER_LOAD_NEVER_OBSERVED: &str = "never_observed";

impl MemberLoadResult {
    /// The answer for `member`. `progress` is the mob's last record of the
    /// member's run; without one, the two facts it holds read
    /// `not_observed` and never a zero or a health class. `parked` is the
    /// lane's depth as it was read.
    fn of(
        member: &AgentIdentity,
        progress: Option<&meerkat_mob::MemberProgressSnapshot>,
        parked: usize,
        limits: meerkat_mob::MemberAdmissionLimits,
    ) -> Self {
        use meerkat_core::Observed;
        let (in_flight, health) = match progress {
            Some(progress) => (
                Observed::Observed {
                    value: progress.in_flight_work,
                },
                Observed::Observed {
                    value: progress.health,
                },
            ),
            None => (
                Observed::NotObserved {
                    cause: MEMBER_LOAD_NEVER_OBSERVED,
                },
                Observed::NotObserved {
                    cause: MEMBER_LOAD_NEVER_OBSERVED,
                },
            ),
        };
        Self {
            member_id: member.to_string(),
            queue: MemberLoadQueue {
                in_flight,
                parked: Observed::Observed { value: parked },
            },
            health,
            limits: MemberLoadLimits {
                admission_lane_capacity: limits.lane_capacity,
            },
        }
    }
}

/// How many of the most recently ended inputs `mob_member_inbox` reads for a
/// caller entitled to see every member.
const MEMBER_INBOX_ENDED_TAIL: usize = 16;

/// `mob_member_input_cause` result: what one input of a member answers and
/// what it replaced, as the calling member is shown it. Ids only.
#[derive(Serialize)]
struct MemberInputCauseResult {
    member_id: String,
    input_id: String,
    /// `complete`, or `may_be_incomplete`: said from who asked alone.
    completeness: &'static str,
    cause: InputCauseAnswer,
    note: &'static str,
}

/// The cause of the asked input, or why there is none to say.
#[derive(Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum InputCauseAnswer {
    /// The caller is shown the input.
    Observed { value: InputCauseValue },
    /// No input the caller is shown has that id: one of a sender it is not
    /// shown, one its inbox answer leaves out, or an id the member does not
    /// hold. Nothing tells them apart.
    NotShown,
    /// The member's inputs could not be read.
    NotObserved { cause: &'static str },
}

#[derive(Serialize)]
struct InputCauseValue {
    /// The delivery the input's message says it answers.
    #[serde(skip_serializing_if = "Option::is_none")]
    answers: Option<String>,
    /// The input that took this one's place, when this one ended superseded.
    #[serde(skip_serializing_if = "Option::is_none")]
    replaced_by: Option<String>,
    /// The inputs that ended superseded by this one. Hidden from a caller
    /// who is not entitled to see every member, on every answer.
    replaces: meerkat_core::Observed<InputReplacedValue, &'static str>,
}

#[derive(Serialize)]
struct InputReplacedValue {
    /// Oldest end first.
    inputs: Vec<String>,
    /// `false`: older ended inputs lie beyond what was read, so an empty
    /// list means "not known", not "none".
    complete: bool,
}

impl MemberInputCauseResult {
    /// The written form of a read, or the refusal text when a part of it is
    /// in a state this build does not name.
    fn of(read: &meerkat_mob::MemberInputCause) -> Result<Self, &'static str> {
        use meerkat_core::Observed;
        let complete = matches!(
            read.completeness,
            meerkat_mob::MemberInboxCompleteness::Complete
        );
        let cause = match &read.cause {
            Observed::Observed { value: None } => InputCauseAnswer::NotShown,
            Observed::Observed { value: Some(shown) } => InputCauseAnswer::Observed {
                value: InputCauseValue {
                    answers: shown.answers.map(|id| id.0.to_string()),
                    replaced_by: shown.replaced_by.as_ref().map(ToString::to_string),
                    replaces: match &shown.replaces {
                        Observed::Observed { value } => Observed::Observed {
                            value: InputReplacedValue {
                                inputs: value.inputs.iter().map(ToString::to_string).collect(),
                                complete: value.complete,
                            },
                        },
                        Observed::NotObserved { cause } => Observed::NotObserved {
                            cause: inbox_unread_word(*cause),
                        },
                        Observed::Hidden => Observed::Hidden,
                        // A state this build does not name: the read is
                        // refused whole.
                        _ => return Err(crate::member_inbox_wire::UNNAMED_PART_STATE),
                    },
                },
            },
            Observed::NotObserved { cause } => InputCauseAnswer::NotObserved {
                cause: inbox_unread_word(*cause),
            },
            // The cause itself is never hidden from a caller, and a state
            // this build does not name is refused whole: neither is written
            // as another state.
            _ => return Err(crate::member_inbox_wire::UNNAMED_PART_STATE),
        };
        Ok(Self {
            member_id: read.member.as_str().to_string(),
            input_id: read.input_id.to_string(),
            completeness: if complete {
                "complete"
            } else {
                "may_be_incomplete"
            },
            cause,
            note: if complete {
                "Nothing is left out of this answer because of who asked."
            } else {
                "This answer may be incomplete: it is given for an input that waits or runs \
                 of a sender you are shown, and what that input replaced is not said to you."
            },
        })
    }
}

/// `mob_member_inbox` result: one member's inbox as the calling member is
/// shown it. Every part says whether it was read (`observed`), could not be
/// read (`not_observed` with its cause) or is not said to this caller
/// (`hidden`); no row holds the content of a message.
#[derive(Serialize)]
struct MemberInboxResult {
    member_id: String,
    /// `complete`, or `may_be_incomplete`: said from who asked alone.
    completeness: &'static str,
    queued: meerkat_core::Observed<Vec<InboxQueuedRow>, &'static str>,
    waiting: meerkat_core::Observed<Vec<InboxInputRow>, &'static str>,
    running: meerkat_core::Observed<Vec<InboxInputRow>, &'static str>,
    delivered: meerkat_core::Observed<Vec<InboxDeliveredRow>, &'static str>,
    ended: meerkat_core::Observed<Vec<InboxInputRow>, &'static str>,
    /// Left out when none of `queued`, `waiting` and `running` was read: no
    /// list could be made, which is not an empty list.
    #[serde(skip_serializing_if = "Option::is_none")]
    senders: Option<Vec<InboxSenderRow>>,
    note: &'static str,
}

/// Who sent a row.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum InboxSender {
    /// A member of the same mob.
    Member { member_id: String },
    /// A comms peer that is no member of the mob.
    Peer {
        peer_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        display_name: Option<String>,
    },
    /// No peer sent it: an operator's input, a flow step, an external event
    /// or the system's own.
    NoPeer,
    /// The record no longer says who sent it.
    NotKnown,
}

#[derive(Serialize)]
struct InboxQueuedRow {
    from: InboxSender,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    interaction_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    queued_at: Option<String>,
}

#[derive(Serialize)]
struct InboxInputRow {
    input_id: String,
    from: InboxSender,
    phase: meerkat_runtime::InputLifecycleState,
    admitted_at: String,
    updated_at: String,
    /// The session's number of this input among all it admitted. Said only
    /// to a caller entitled to see every member.
    #[serde(skip_serializing_if = "Option::is_none")]
    admission_sequence: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    outcome: Option<meerkat_runtime::InputTerminalOutcome>,
}

#[derive(Serialize)]
struct InboxDeliveredRow {
    from: InboxSender,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    interaction_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    queued_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    delivered_at: Option<String>,
    outcome: InboxDeliveredOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    input_id: Option<String>,
}

/// How an item left the comms queue.
#[derive(Serialize)]
#[serde(tag = "by", rename_all = "snake_case")]
enum InboxDeliveredOutcome {
    /// The runtime's admission answered it.
    Runtime {
        answer: meerkat_core::interaction::PeerIngressTerminalOutcomeKind,
    },
    /// It was handed to the control consumer; no runtime admission stands
    /// behind it.
    Control,
    /// An outcome this build does not name.
    NotKnown,
}

/// One sender's counts. Each says how it was read: the number when its
/// part was read, the cause when it was not; a count of a part that was not
/// read is never a number.
#[derive(Serialize)]
struct InboxSenderRow {
    from: InboxSender,
    queued: meerkat_core::Observed<usize, &'static str>,
    waiting: meerkat_core::Observed<usize, &'static str>,
    running: meerkat_core::Observed<usize, &'static str>,
    /// How many of this sender's hand-offs the queue keeps a row of now. No
    /// count of what the sender ever sent.
    delivered_kept: meerkat_core::Observed<usize, &'static str>,
}

fn inbox_count(
    count: &meerkat_core::Observed<usize, meerkat_mob::MemberInboxUnread>,
) -> Result<meerkat_core::Observed<usize, &'static str>, &'static str> {
    use meerkat_core::Observed;
    Ok(match count {
        Observed::Observed { value } => Observed::Observed { value: *value },
        Observed::NotObserved { cause } => Observed::NotObserved {
            cause: inbox_unread_word(*cause),
        },
        Observed::Hidden => Observed::Hidden,
        // A state this build does not name: the read is refused whole,
        // never written as hidden or as not read in its place.
        _ => return Err(crate::member_inbox_wire::UNNAMED_PART_STATE),
    })
}

fn inbox_unread_word(cause: meerkat_mob::MemberInboxUnread) -> &'static str {
    use meerkat_mob::MemberInboxUnread as Unread;
    match cause {
        Unread::MemberNotBuilt => "member_not_built",
        Unread::NoCommsRuntime => "no_comms_runtime",
        Unread::CommsReadFailed => "comms_read_failed",
        Unread::NoRuntimeAdapter => "no_runtime_adapter",
        Unread::RuntimeReadFailed => "runtime_read_failed",
        // A cause this build does not name: still not read, never empty.
        _ => "not_read",
    }
}

fn inbox_rows<T, R>(
    part: &meerkat_core::Observed<Vec<T>, meerkat_mob::MemberInboxUnread>,
    row: impl Fn(&T) -> R,
) -> Result<meerkat_core::Observed<Vec<R>, &'static str>, &'static str> {
    use meerkat_core::Observed;
    Ok(match part {
        Observed::Observed { value } => Observed::Observed {
            value: value.iter().map(row).collect(),
        },
        Observed::NotObserved { cause } => Observed::NotObserved {
            cause: inbox_unread_word(*cause),
        },
        Observed::Hidden => Observed::Hidden,
        // A state this build does not name: the read is refused whole.
        _ => return Err(crate::member_inbox_wire::UNNAMED_PART_STATE),
    })
}

/// A wall clock as text. `None` for a clock that cannot be written as a
/// date (before the epoch, or beyond the calendar): it is left out, never
/// replaced by another instant.
fn inbox_clock(at: meerkat_core::time_compat::SystemTime) -> Option<String> {
    let since_epoch = at
        .duration_since(meerkat_core::time_compat::SystemTime::UNIX_EPOCH)
        .ok()?;
    let millis = i64::try_from(since_epoch.as_millis()).ok()?;
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(millis)
        .map(|at| at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
}

fn inbox_kind_word(kind: meerkat_core::PeerIngressKind) -> &'static str {
    use meerkat_core::PeerIngressKind as Kind;
    match kind {
        Kind::Message => "message",
        Kind::Request => "request",
        Kind::Response => "response",
        Kind::Ack => "ack",
        Kind::PlainEvent => "plain_event",
    }
}

impl InboxSender {
    fn of(sender: Option<&meerkat_mob::MemberInboxSender>) -> Self {
        use meerkat_mob::MemberInboxSender as Sender;
        match sender {
            Some(Sender::Member(member)) => Self::Member {
                member_id: member.as_str().to_string(),
            },
            Some(Sender::Peer {
                peer_id,
                display_name,
            }) => Self::Peer {
                peer_id: peer_id.0.to_string(),
                display_name: display_name.clone(),
            },
            Some(Sender::NoPeer) => Self::NoPeer,
            // No sender on the record, or a kind this build does not name.
            _ => Self::NotKnown,
        }
    }
}

impl MemberInboxResult {
    /// The written form of a read, or the refusal text when a part of it is
    /// in a state this build does not name.
    fn of(read: &meerkat_mob::MemberInboxRead) -> Result<Self, &'static str> {
        use meerkat_core::PeerIngressDeliveredOutcome as Outcome;
        let complete = matches!(
            read.completeness,
            meerkat_mob::MemberInboxCompleteness::Complete
        );
        let input_row = |row: &meerkat_mob::MemberInboxInput| InboxInputRow {
            input_id: row.input_id.to_string(),
            from: InboxSender::of(row.sender.as_ref()),
            phase: row.phase,
            admitted_at: row
                .created_at
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            updated_at: row
                .updated_at
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            admission_sequence: row.admission_sequence,
            outcome: row.terminal_outcome.clone(),
        };
        Ok(Self {
            member_id: read.member.as_str().to_string(),
            completeness: if complete {
                "complete"
            } else {
                "may_be_incomplete"
            },
            queued: inbox_rows(&read.arriving, |row| InboxQueuedRow {
                from: InboxSender::of(Some(&row.sender)),
                kind: inbox_kind_word(row.kind),
                interaction_id: row.interaction_id.map(|id| id.0.to_string()),
                queued_at: row.enqueued_at.and_then(inbox_clock),
            })?,
            waiting: inbox_rows(&read.waiting, input_row)?,
            running: inbox_rows(&read.running, input_row)?,
            delivered: inbox_rows(&read.delivered, |row| InboxDeliveredRow {
                from: InboxSender::of(Some(&row.sender)),
                kind: inbox_kind_word(row.kind),
                interaction_id: row.interaction_id.map(|id| id.0.to_string()),
                queued_at: inbox_clock(row.enqueued_at),
                delivered_at: inbox_clock(row.delivered_at),
                outcome: match row.outcome {
                    Outcome::Runtime(answer) => InboxDeliveredOutcome::Runtime { answer },
                    Outcome::VolatileHandedOff => InboxDeliveredOutcome::Control,
                    _ => InboxDeliveredOutcome::NotKnown,
                },
                input_id: row.runtime_input_id.as_ref().map(ToString::to_string),
            })?,
            ended: inbox_rows(&read.ended_tail, input_row)?,
            // A list of senders is made from the parts that were read. With
            // none of them read there is no list, which is not an empty one.
            senders: (read.arriving.value().is_some()
                || read.waiting.value().is_some()
                || read.running.value().is_some())
            .then(|| {
                read.senders
                    .iter()
                    .map(|counts| {
                        Ok(InboxSenderRow {
                            from: InboxSender::of(Some(&counts.sender)),
                            queued: inbox_count(&counts.arriving)?,
                            waiting: inbox_count(&counts.waiting)?,
                            running: inbox_count(&counts.running)?,
                            delivered_kept: inbox_count(&counts.delivered_kept)?,
                        })
                    })
                    .collect::<Result<Vec<_>, &'static str>>()
            })
            .transpose()?,
            note: if complete {
                "Nothing is left out of this answer because of who asked."
            } else {
                "This answer may be incomplete: it shows what is queued, waiting and running \
                 of the senders you are shown. It does not say whether anything was left out, \
                 and the hand-off history and the ended inputs are not shown to you."
            },
        })
    }
}

/// `mob_check_member` result. The status read never waits for the member's
/// running turn, so while that turn is open, or when the read could not
/// observe the member's session, the note says which fields are current.
/// `standing` is the member's standing as one closed word, chosen from the
/// typed status fields; the note opens with the sentence for that word.
#[derive(Serialize)]
struct CheckMemberResult {
    #[serde(flatten)]
    status: meerkat_contracts::MobMemberStatusResult,
    standing: MemberStanding,
    note: String,
}

/// A member's standing as one closed word, chosen from the typed fields of
/// its status result and from nothing else. No word says "idle": the status
/// reads whether a turn is open, not the member's queued inputs or pending
/// operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum MemberStanding {
    /// This incarnation's retirement is recorded.
    Finished,
    /// A turn of the member is open.
    Running,
    /// The member is retiring.
    Retiring,
    /// The member failed to restore and needs repair.
    Broken,
    /// The member is seated and no turn of it is open.
    NoRunOpen,
    /// The member is seated and its run state could not be read.
    RunStateUnread,
    /// The mob has no record of the member.
    Unknown,
}

impl MemberStanding {
    fn of(status: &meerkat_contracts::MobMemberStatusResult) -> Self {
        use meerkat_contracts::{WireMemberRunState, WireMobMemberStatus};
        match status.status {
            WireMobMemberStatus::Completed => Self::Finished,
            WireMobMemberStatus::Unknown => Self::Unknown,
            WireMobMemberStatus::Broken => Self::Broken,
            WireMobMemberStatus::Retiring => Self::Retiring,
            WireMobMemberStatus::Active => {
                match status.progress.as_ref().map(|progress| progress.run_state) {
                    Some(WireMemberRunState::RunOpen) => Self::Running,
                    Some(WireMemberRunState::Idle) => Self::NoRunOpen,
                    Some(WireMemberRunState::Unknown) | None => Self::RunStateUnread,
                }
            }
        }
    }

    /// The sentence the note opens with. A running member's is the running
    /// note itself.
    const fn sentence(self) -> &'static str {
        match self {
            Self::Finished => {
                "The member has finished: its retirement is recorded and it takes no more work."
            }
            Self::Running => MEMBER_TURN_RUNNING_SENTENCE,
            Self::Retiring => "The member is retiring.",
            Self::Broken => "The member failed to restore and needs repair.",
            Self::NoRunOpen => {
                "The member is seated and no turn is open. Queued inputs and pending operations \
                 are not read by this status."
            }
            Self::RunStateUnread => {
                "The member is seated, but its run state could not be read: do not take it for \
                 idle."
            }
            Self::Unknown => "The mob has no record of this member.",
        }
    }
}

/// What `auto_wire_parent` did for one `mob_spawn_member` call, reported as
/// the result's `parent_wiring`, with `wired` true only for
/// [`Self::MemberPeer`]. It is read from the target mob's committed wiring
/// once the spawn returned, never assumed from the request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum SpawnParentWiring {
    /// The caller is a member of the target mob and the new member is its
    /// wired peer there: each trusts the other and they can message each
    /// other.
    MemberPeer,
    /// `auto_wire_parent` was false or omitted, and no edge joins the caller
    /// to the new member.
    NotRequested,
    /// The caller is not a member of the target mob (for example a mob it
    /// created with `mob_create`), so nothing was wired to it.
    CallerOutsideMob,
    /// `auto_wire_parent` was requested and the caller is a member of the
    /// target mob, but no edge between them was committed.
    NotWired,
}

impl SpawnParentWiring {
    /// The one classification: an edge the target mob committed between the
    /// caller and the new member is the only way to report it wired.
    fn classify(requested: bool, caller_in_mob: bool, edge_committed: bool) -> Self {
        if edge_committed {
            Self::MemberPeer
        } else if !requested {
            Self::NotRequested
        } else if !caller_in_mob {
            Self::CallerOutsideMob
        } else {
            Self::NotWired
        }
    }

    const fn is_wired(self) -> bool {
        matches!(self, Self::MemberPeer)
    }
}

const MEMBER_TURN_RUNNING_NOTE: &str = "The member's turn is still running. output_preview \
     and tokens_used are as of its last completed turn.";

/// Leads the preview note while the member's turn is open: the running note's
/// second sentence would contradict a preview that was not observed.
const MEMBER_TURN_RUNNING_SENTENCE: &str = "The member's turn is still running.";

const PREVIEW_OBSERVATION_DEADLINE_NOTE: &str = "This status read could not read the member's \
     session in time, so output_preview and tokens_used are missing, not empty or zero. status \
     and progress.run_state are current; the other progress fields may be from an earlier read. \
     Check again later for the preview.";

const PREVIEW_READ_FAILED_NOTE: &str = "Reading the member's session failed, so output_preview \
     and tokens_used are missing, not empty or zero. status and progress.run_state are current; \
     the other progress fields may be from an earlier read. Check again later for the preview.";

const PREVIEW_SESSION_ABSENT_NOTE: &str = "The member has no readable session (it is missing \
     from the session store or archived), so there is no output_preview or tokens_used to report, \
     and checking again will not bring them back while it stays bound to that session. status is \
     current.";

const PREVIEW_NOT_OBSERVED_WHILE_RETIRING_NOTE: &str = "The member is retiring, so this status \
     read did not read its session: output_preview and tokens_used are missing, not empty or \
     zero. status is current.";

const PREVIEW_STORE_REFUSED_NOTE: &str = "The store refuses to read the member's session now, so \
     output_preview and tokens_used are missing, not empty or zero. A later check asks the store \
     again; whether it answers then depends on the store (the refusal can last until the store is \
     repaired or its realm is reopened). status and progress.run_state are current; the other \
     progress fields may be from an earlier read.";

/// The plain-language note a `mob_check_member` result carries, chosen from
/// the typed status fields: it opens with the sentence of the member's
/// standing, the preview marker's variant then says why the preview is
/// missing and whether it can come back, and an open turn keeps its running
/// note.
fn check_member_note(
    status: &meerkat_contracts::MobMemberStatusResult,
    standing: MemberStanding,
) -> String {
    let running = standing == MemberStanding::Running;
    let preview_note = status.preview_unavailable.map(|marker| match marker {
        meerkat_contracts::WireMemberPreviewUnavailable::ObservationDeadline => {
            PREVIEW_OBSERVATION_DEADLINE_NOTE
        }
        meerkat_contracts::WireMemberPreviewUnavailable::ReadFailed => PREVIEW_READ_FAILED_NOTE,
        meerkat_contracts::WireMemberPreviewUnavailable::SessionAbsent => {
            PREVIEW_SESSION_ABSENT_NOTE
        }
        meerkat_contracts::WireMemberPreviewUnavailable::NotObservedWhileRetiring => {
            PREVIEW_NOT_OBSERVED_WHILE_RETIRING_NOTE
        }
        meerkat_contracts::WireMemberPreviewUnavailable::StoreRefused => PREVIEW_STORE_REFUSED_NOTE,
    });
    // The retiring marker's own note opens with the standing's sentence.
    let retiring_unread = standing == MemberStanding::Retiring
        && status.preview_unavailable
            == Some(meerkat_contracts::WireMemberPreviewUnavailable::NotObservedWhileRetiring);
    match (running, preview_note) {
        (true, None) => MEMBER_TURN_RUNNING_NOTE.to_string(),
        (_, Some(preview_note)) if retiring_unread => preview_note.to_string(),
        (_, Some(preview_note)) => format!("{} {preview_note}", standing.sentence()),
        (false, None) => standing.sentence().to_string(),
    }
}

/// Immediate `fork_off` result: the child is seated and its turn admitted.
/// Carries no `cache_inheritance`, for the reason given on [`ForkOffResult`].
#[derive(Serialize)]
struct ForkOffStarted {
    status: ForkOffStartedStatus,
    mob_id: String,
    source_member_id: String,
    agent_identity: String,
    member_ref: meerkat_contracts::WireMemberRef,
    fork_session_id: String,
    /// Background job that reports the child's outcome when its turn ends.
    job_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_run_secs: Option<u64>,
    /// Plain-language statement of the contract for the model.
    note: String,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum ForkOffStartedStatus {
    Running,
}

/// The child's outcome, delivered to the forker as the background job's
/// completion detail.
#[derive(Serialize)]
pub(crate) struct ForkOffCompletion {
    pub(crate) agent_identity: String,
    pub(crate) member_ref: meerkat_contracts::WireMemberRef,
    pub(crate) status: ForkOffCompletionStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) bounded_result: Option<meerkat_contracts::MobBoundedHelperResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) usage: Option<meerkat_core::Usage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) turns: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) tool_calls: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) max_run_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) retirement_error: Option<String>,
    /// Why a `restart_interrupted` outcome was reached, when the re-link
    /// knows more than "the turn did not survive".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) restart_reason: Option<RestartInterruptedReason>,
}

/// Why the restart re-link delivered `restart_interrupted`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RestartInterruptedReason {
    /// At the re-link's commit ceiling the runtime still showed machine
    /// evidence that the child's last boundary commit had not landed: a run
    /// input still staged or applied, unconsumed, or degraded durability
    /// after a failed boundary commit. An inconclusive read (one that timed
    /// out or failed) at the ceiling carries no reason.
    CommitNeverLanded,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ForkOffCompletionStatus {
    /// The turn completed; the child stays seated for further work.
    Completed,
    /// The turn failed; the child was retired.
    Failed,
    /// `max_run_secs` elapsed; the run was cancelled and the child retired.
    MaxRunElapsed,
    /// The runtime supervising the child stopped before the turn ended.
    SupervisorStopped,
    /// The host restarted while the child's turn was running and the turn
    /// did not survive; the child is still seated for its forker.
    RestartInterrupted,
}

impl ForkOffCompletionStatus {
    /// Whether delivering this outcome retires the child: a job that ended
    /// by its limit, or whose own turn failed. The child of any other outcome
    /// stays seated for its forker.
    pub(crate) fn retires_child(&self) -> bool {
        matches!(self, Self::MaxRunElapsed | Self::Failed)
    }

    /// The typed status of the forker's completion record. One mapping for
    /// the live custodian and the restart re-link: an opt-in max_run
    /// autokill is `Terminated`, every other outcome that is not a
    /// completed turn is `Failed`.
    pub(crate) fn terminal_status(&self) -> meerkat_core::event::BackgroundJobTerminalStatus {
        match self {
            Self::Completed => meerkat_core::event::BackgroundJobTerminalStatus::Completed,
            Self::MaxRunElapsed => meerkat_core::event::BackgroundJobTerminalStatus::Terminated,
            Self::Failed | Self::SupervisorStopped | Self::RestartInterrupted => {
                meerkat_core::event::BackgroundJobTerminalStatus::Failed
            }
        }
    }
}

impl ForkOffCompletion {
    /// This outcome as the forker's agent reads it. The texts of a
    /// failed run and of a failed retirement are the mob's own: from a
    /// mob with a member tool audience (`has_audience`) each is logged
    /// whole and replaced by the fixed text, as a refused call's is; the
    /// typed fields stay.
    pub(crate) fn for_agent(mut self, mob_id: &MobId, has_audience: bool) -> Self {
        for text in [&mut self.error, &mut self.retirement_error] {
            if let Some(whole) = text.take() {
                *text = Some(crate::mob_failure_text_for_agent(
                    TOOL_FORK_OFF,
                    mob_id,
                    has_audience,
                    whole,
                ));
            }
        }
        self
    }

    pub(crate) fn empty(
        agent_identity: String,
        member_ref: meerkat_contracts::WireMemberRef,
        status: ForkOffCompletionStatus,
    ) -> Self {
        Self {
            agent_identity,
            member_ref,
            status,
            bounded_result: None,
            usage: None,
            turns: None,
            tool_calls: None,
            error: None,
            max_run_secs: None,
            retirement_error: None,
            restart_reason: None,
        }
    }

    /// Record the child's completed turn. One mapping for the live custodian
    /// and the restart re-link, which reads the same result from the
    /// runtime's terminal receipt.
    pub(crate) fn record_completed_turn(&mut self, turn: &meerkat_mob::BoundedTurnResult) {
        self.status = ForkOffCompletionStatus::Completed;
        self.bounded_result = Some(turn.result().to_wire());
        self.usage = Some(turn.usage().clone());
        self.turns = Some(turn.turns());
        self.tool_calls = Some(turn.tool_calls());
    }

    /// Returns the completion and whether it reports a failure.
    fn from_outcome(
        agent_identity: String,
        member_ref: meerkat_contracts::WireMemberRef,
        outcome: Option<meerkat_mob::ForkChildRunOutcome>,
    ) -> Self {
        let mut completion = Self {
            agent_identity,
            member_ref,
            status: ForkOffCompletionStatus::SupervisorStopped,
            bounded_result: None,
            usage: None,
            turns: None,
            tool_calls: None,
            error: None,
            max_run_secs: None,
            retirement_error: None,
            restart_reason: None,
        };
        match outcome {
            Some(meerkat_mob::ForkChildRunOutcome::Completed(turn)) => {
                completion.record_completed_turn(turn.result());
            }
            Some(meerkat_mob::ForkChildRunOutcome::Failed(error)) => {
                completion.status = ForkOffCompletionStatus::Failed;
                completion.error = Some(error.to_string());
            }
            Some(meerkat_mob::ForkChildRunOutcome::MaxRunElapsed {
                max_run,
                retirement_error,
            }) => {
                completion.status = ForkOffCompletionStatus::MaxRunElapsed;
                completion.max_run_secs = Some(max_run.as_secs());
                completion.retirement_error = retirement_error;
            }
            Some(_) | None => {}
        }
        completion
    }
}

/// Where the completion custodian obtains this job's terminal.
enum DetachedJobCompletion {
    /// A fork_off job: a `ForkJobTerminal` event in the child's mob.
    Fork {
        mob: meerkat_mob::MobHandle,
        child: meerkat_mob::AgentIdentity,
        retained_work: Option<meerkat_core::retained_work::RetainedWorkIdentity>,
        completion: Box<ForkOffCompletion>,
    },
    /// The council owner answered the call without inserting a new job.
    AnsweredInline,
    /// A council: the committed terminal on its custody record.
    Council {
        state: Arc<crate::MobMcpState>,
        council_id: meerkat_mob::temporary_council::TemporaryCouncilId,
        expected_job: meerkat_mob::temporary_council::TemporaryCouncilJobBinding,
    },
}

/// Own one detached tool run's completion: when `outcome` resolves, record
/// it once with the job's committed owner, under its result digest, and
/// submit it as the owner's one durable completion (see
/// [`crate::detached_completion_sink`]). A recorded outcome can be
/// submitted again by the restart re-link.
fn spawn_detached_completion_custodian<F>(
    state: &MobMcpState,
    sink: crate::detached_completion_sink::DetachedCompletionSink,
    owner_session_id: SessionId,
    owner: DetachedCompletionOwner,
    job_id: String,
    tool_name: &'static str,
    outcome: F,
) where
    F: std::future::Future<Output = DetachedJobCompletion> + Send + 'static,
{
    // OWNED: a stand-down joins it. It is refused only once the state is
    // sealed, when no work of the state can still be running; the restart
    // re-link then delivers the recorded outcome.
    let admitted = state.state_tasks.spawn(
        crate::state_tasks::StateTaskKind::Owned,
        "detached completion custodian",
        async move {
        let completion = outcome.await;
        let recorded = match &completion {
            DetachedJobCompletion::AnsweredInline => return,
            DetachedJobCompletion::Fork {
                mob,
                child,
                retained_work,
                completion,
            } => {
                let status = completion.status.terminal_status();
                let value = serde_json::to_value(completion).unwrap_or_else(|error| {
                    json!({ "error": format!("{tool_name} could not encode its outcome: {error}") })
                });
                let result_digest = meerkat_mob::detached_outcome_digest(&value);
                let terminal = meerkat_mob::ForkJobTerminalEvent {
                    job_id: job_id.clone(),
                    child: child.clone(),
                    owner_session_id: owner_session_id.clone(),
                    retained_work: retained_work.clone(),
                    status,
                    outcome: value.clone(),
                    result_digest: result_digest.clone(),
                };
                match mob.record_fork_job_terminal(terminal).await {
                    Ok(()) => Ok((status, value, result_digest)),
                    Err(error) => match mob.fork_job_terminal(&job_id, child).await {
                        Ok(Some(recorded)) => {
                            Ok((recorded.status, recorded.outcome, recorded.result_digest))
                        }
                        _ => Err((error.to_string(), (status, value, result_digest))),
                    },
                }
            }
            DetachedJobCompletion::Council { state, council_id, expected_job } => {
                match crate::council_relink::record_terminal(state, council_id, expected_job, false).await {
                    Ok(Some(terminal)) => Ok((terminal.status, terminal.outcome, terminal.result_digest)),
                    Ok(None) => {
                        tracing::warn!(%job_id, "no matching council job confirmed after possible insertion");
                        return;
                    }
                    Err(error) => {
                        tracing::warn!(
                            %job_id, %error,
                            "the council owner could not confirm its terminal; delivery remains owed"
                        );
                        return;
                    }
                }
            }
        };
        let (status, value, result_digest) = recorded.unwrap_or_else(|(error, unrecorded)| {
            tracing::warn!(
                tool = tool_name,
                job_id = %job_id,
                error = %error,
                "detached outcome could not be recorded with its job owner"
            );
            unrecorded
        });
        match sink
            .submit(
                &owner,
                &owner_session_id,
                tool_name,
                &job_id,
                status,
                &value,
                &result_digest,
            )
            .await
        {
            Ok(_) => {
                if let DetachedJobCompletion::Council { state, council_id, expected_job } = &completion {
                    crate::council_relink::mark_settled(state, council_id, expected_job, &result_digest).await;
                }
            }
            Err(error) => tracing::warn!(
                tool = tool_name,
                job_id = %job_id,
                error = %error,
                "detached completion was not submitted now; only recorded jobs can be re-linked"
            ),
        }
    },
    );
    if admitted.is_none() {
        tracing::warn!(
            "a detached completion arrived after this mob state stood down; the restart \
             re-link delivers its recorded outcome"
        );
    }
}

/// The plain-language note carried on a detached start result, so a model
/// that has only the tool contract knows the job is not a blocker.
/// Plain-language contract of a detached start. `control` says how the
/// caller can check on or end the job.
fn detached_started_note(tool: &'static str, job_id: &str, control: &str) -> String {
    format!(
        "Running in the background. When it ends, the result is added to your conversation as \"Background {tool} job {job_id} finished\": at your next model call if you are mid-turn (or in one follow-up turn if your turn ends first), or in a new turn if you are idle. Nothing is waiting on it: continue with other work. {control}"
    )
}

/// The typed status of a council's completion record, for the live
/// custodian and the restart re-link alike.
pub(crate) fn council_terminal_status(
    outcome: &crate::temporary_council::TemporaryCouncilOutcome,
) -> meerkat_core::event::BackgroundJobTerminalStatus {
    if outcome.result.exit_reason.is_failure() {
        meerkat_core::event::BackgroundJobTerminalStatus::Failed
    } else {
        meerkat_core::event::BackgroundJobTerminalStatus::Completed
    }
}

pub(crate) fn council_outcome_json(
    outcome: &crate::temporary_council::TemporaryCouncilOutcome,
) -> serde_json::Value {
    json!({
        "result": outcome.result,
        "cleanup": outcome.cleanup,
        "replayed": outcome.replayed,
    })
}

fn fork_off_default_result_label() -> String {
    "fork_off_result".to_string()
}

const fn fork_off_default_max_text_bytes() -> usize {
    16 * 1024
}

fn fork_off_child_input(task: &str, expected_output: Option<&str>) -> String {
    let expected_output = expected_output.unwrap_or(
        "Report the work performed and the final result clearly in your final assistant text.",
    );
    format!(
        "DELEGATED DURABLE FORK\n\nTask:\n{task}\n\nExpected output guidance:\n{expected_output}\n\nInstructions:\n- This is a delegated durable transcript fork.\n- Perform the task, then report the work performed and the final result in your final assistant text.\n- The parent remains responsible for replying to the user.\n- Do not attempt autonomous cross-session delivery."
    )
}

#[derive(Deserialize, JsonSchema)]
struct ConcludeObjectiveArgs {
    /// Final answer or terminal outcome for the current objective.
    outcome: String,
}

#[derive(Deserialize, JsonSchema)]
struct MobCreateArgs {
    /// Explicit mob definition. Minimal useful shape:
    /// {"id":"mob-id","profiles":{"role":{"model":"gpt-5.5","tools":{"builtins":true,"shell":true,"comms":true}}}}.
    /// An id that starts with "council--" is reserved and refused.
    #[schemars(with = "serde_json::Value")]
    definition: MobDefinitionInput,
}

#[derive(Deserialize, JsonSchema)]
struct MobIdArgs {
    /// Mob identifier.
    mob_id: String,
}

#[derive(Deserialize, JsonSchema)]
struct ListMembersArgs {
    /// Mob identifier.
    mob_id: String,
    /// Also say where the mob as a whole stands (busy, finished, closed,
    /// stopped or unknown). Needs manage scope over the mob. Off by
    /// default: it costs the mob one step of its own work loop.
    #[serde(default)]
    include_standing: bool,
}

/// What the standing an agent's mob tool carries covers, in the words
/// every such standing carries as its member `covers`. They are the same
/// in every answer, whatever the standing and whether or not a mob below
/// was left out of the read: the statement is the tool's contract, never a
/// sign of what one read met. The tool's description holds the same words.
pub(crate) const MOB_STANDING_COVERS: &str = "this mob and the mobs below it that you may view \
     and that are loaded; it says nothing of any other mob below, not even whether one exists";

/// The standing `mob_list_members` carries when it is asked for: the mob's
/// standing as the surface composed it under the caller's view, and what
/// that standing covers ([`MOB_STANDING_COVERS`]).
#[derive(serde::Serialize)]
struct ListedMobStanding {
    #[serde(flatten)]
    standing: crate::MobStandingView,
    covers: &'static str,
}

#[derive(Deserialize, JsonSchema)]
struct SpawnMemberArgs {
    /// Mob identifier (from mob_create response).
    mob_id: String,
    /// Role name (profile key) from the mob definition's profiles map.
    profile: String,
    /// Unique member identifier within this mob.
    member_id: String,
    /// Initial message/task for the member. Required for autonomous_host members.
    #[serde(default)]
    #[schemars(with = "serde_json::Value")]
    initial_message: Option<WireContentInput>,
    /// autonomous_host (default): runs autonomously. turn_driven: waits for explicit turns.
    #[serde(default)]
    #[schemars(with = "serde_json::Value")]
    runtime_mode: Option<MobRuntimeMode>,
    /// session (default): runs in session runtime. external: delegates to external process.
    #[serde(default)]
    #[schemars(with = "serde_json::Value")]
    backend: Option<MobBackendKind>,
    /// Bound host peer ID for placed execution; omit for the controlling host.
    #[serde(default)]
    placement: Option<WireHostRef>,
    /// If true and you are a member of the target mob, wire the new member to
    /// you. Nothing is wired to a caller outside the target mob; the result's
    /// wired and parent_wiring fields report what happened.
    #[serde(default)]
    auto_wire_parent: Option<bool>,
    /// Optional tool-surface override for this member (same shape as delegate's tooling).
    #[serde(default)]
    #[schemars(with = "serde_json::Value")]
    tooling: Option<SpawnToolingInput>,
    /// Per-member auth binding (deferral §1). Accepts the struct
    /// `{"realm": "...", "binding": "..."}` (wire-contract shape).
    /// When set, this member resolves credentials via the named
    /// realm + binding; otherwise the member uses env-default /
    /// config-realm fallback.
    #[serde(default)]
    #[schemars(with = "serde_json::Value")]
    auth_binding: Option<meerkat_contracts::wire::WireAuthBindingRef>,
}

#[derive(Deserialize, JsonSchema)]
struct MemberArgs {
    /// Mob identifier.
    mob_id: String,
    /// Member identifier within the mob.
    member_id: String,
}

#[derive(Deserialize, JsonSchema)]
struct MemberInputArgs {
    /// Mob identifier.
    mob_id: String,
    /// Member identifier within the mob.
    member_id: String,
    /// The input to ask about: the `input_id` of a row that mob_member_inbox
    /// returned for this member.
    // Held as it was sent: the tool settles the member before it judges
    // this argument, so a value that is no id does not fail the parse. The
    // schema stays a required string.
    #[schemars(with = "String")]
    input_id: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct WireArgs {
    /// Mob identifier.
    mob_id: String,
    /// Local member to wire from.
    member_id: String,
    /// Target peer: local member or typed external binding.
    peer: WirePeerArg,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct UnwireArgs {
    /// Mob identifier.
    mob_id: String,
    /// Local member to unwire from.
    member_id: String,
    /// Target peer to unwire.
    peer: UnwirePeerArg,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(untagged)]
enum WirePeerArg {
    Local(LocalPeerArg),
    ExternalBinding(WireExternalPeerBindingArg),
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(untagged)]
enum UnwirePeerArg {
    Local(LocalPeerArg),
    External(UnwireExternalPeerHandleArg),
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct LocalPeerArg {
    /// Another member in this mob.
    local: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct WireExternalPeerBindingArg {
    external_binding: ExternalPeerBindingArg,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct UnwireExternalPeerHandleArg {
    external: ExternalPeerHandleArg,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ExternalPeerBindingArg {
    name: String,
    address: String,
    #[schemars(with = "serde_json::Value")]
    identity: meerkat_contracts::WireTrustedPeerIdentity,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ExternalPeerHandleArg {
    name: String,
}

fn wire_peer_target_from_args(peer: WirePeerArg) -> meerkat_mob::PeerTarget {
    match peer {
        WirePeerArg::Local(LocalPeerArg { local }) => meerkat_mob::PeerTarget::Local(local.into()),
        WirePeerArg::ExternalBinding(WireExternalPeerBindingArg { external_binding }) => {
            meerkat_mob::PeerTarget::ExternalBinding(meerkat_mob::ExternalPeerBindingSpec::new(
                external_binding.name,
                external_binding.address,
                external_binding.identity,
            ))
        }
    }
}

fn unwire_peer_target_from_args(
    peer: UnwirePeerArg,
) -> Result<meerkat_mob::PeerTarget, meerkat_core::error::ToolError> {
    match peer {
        UnwirePeerArg::Local(LocalPeerArg { local }) => {
            Ok(meerkat_mob::PeerTarget::Local(local.into()))
        }
        UnwirePeerArg::External(UnwireExternalPeerHandleArg { external }) => {
            let peer_name = PeerName::new(external.name)
                .map_err(|e| meerkat_core::error::ToolError::invalid_arguments("mob_unwire", e))?;
            Ok(meerkat_mob::PeerTarget::ExternalName(peer_name))
        }
    }
}

#[derive(Deserialize, JsonSchema)]
struct ProfileCreateArgs {
    /// Unique profile name. Use descriptive role names like 'researcher', 'code-reviewer'.
    name: String,
    /// Profile definition. Required field: model (string). Optional: tools,
    /// skills, peer_description, runtime_mode, backend, external_addressable.
    #[schemars(with = "serde_json::Value")]
    profile: MobProfileInput,
}

#[derive(Deserialize, JsonSchema)]
struct ProfileNameArgs {
    /// Profile name to retrieve.
    name: String,
}

#[derive(Deserialize, JsonSchema)]
struct ProfileUpdateArgs {
    /// Profile name to update.
    name: String,
    /// Complete updated profile definition (full replacement, not merge).
    #[schemars(with = "serde_json::Value")]
    profile: MobProfileInput,
    /// Current revision from mob_profile_get. Prevents accidental overwrites.
    expected_revision: u64,
}

#[derive(Deserialize, JsonSchema)]
struct ProfileDeleteArgs {
    /// Profile name to delete.
    name: String,
    /// Current revision from mob_profile_get. Prevents accidental deletion.
    expected_revision: u64,
}

/// Schema source for agent mob tools that accept no parameters.
#[derive(Debug, Deserialize, JsonSchema)]
struct NoParamsArgs {}

// ─── Mob cleanup helper ─────────────────────────────────────────────────

/// Archive a session and clean up any mobs it owns.
///
/// Single-function cleanup path used by CLI delete_session.
pub async fn archive_session_with_mob_cleanup<S>(
    service: Arc<S>,
    mob_state: Arc<MobMcpState>,
    session_id: &SessionId,
) -> Result<(), SessionError>
where
    S: MobSessionService + ?Sized + 'static,
{
    let session_id = session_id.clone();
    let result_session_id = session_id.clone();
    let (result_tx, result_rx) = oneshot::channel();
    let tasks = Arc::clone(&mob_state);
    let admitted = tasks.state_tasks.spawn(
        crate::state_tasks::StateTaskKind::Owned,
        "session archive mob cleanup",
        async move {
            let session_key = session_id.to_string();
            let result = match mob_state
                .archive_mob_owned_bridge_session_with_cleanup(
                    &session_id,
                    "mob cleanup during archive incomplete",
                )
                .await
            {
                Ok(true) => Ok(()),
                Ok(false) => {
                    let had_cleanup_anchor =
                        mob_state.has_bridge_session_scoped_mobs(&session_key).await;
                    match service
                        .archive_with_mob_lifecycle_authority(&session_id)
                        .await
                    {
                        Ok(()) => mob_state
                            .destroy_bridge_session_mobs(&session_key)
                            .await
                            .map_err(|error| {
                                error.into_session_error("mob cleanup during archive incomplete")
                            }),
                        Err(SessionError::NotFound { .. }) if had_cleanup_anchor => mob_state
                            .destroy_bridge_session_mobs(&session_key)
                            .await
                            .map_err(|error| {
                                error.into_session_error("mob cleanup during archive incomplete")
                            }),
                        Err(error) => Err(error),
                    }
                }
                Err(error) => Err(error),
            };
            let _ = result_tx.send(result);
        },
    );
    if admitted.is_none() {
        return Err(SessionError::Agent(
            meerkat_core::error::AgentError::InternalError(format!(
                "mob cleanup for archived session {result_session_id} not run: the mob state \
                 has stood down"
            )),
        ));
    }
    result_rx.await.map_err(|_| {
        SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
            "mob archive task ended before reporting a result for {result_session_id}"
        )))
    })?
}

// ─── Tests ───────────────────────────────────────────────────────────────

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use meerkat_core::agent::CommsRuntime as CoreCommsRuntime;
    use meerkat_core::comms::{
        CommsCommand, PeerCapabilitySet, PeerDirectoryEntry, PeerDirectorySource, PeerSendability,
        SendError, SendReceipt, TrustedPeerDescriptor,
    };
    use meerkat_core::event::AgentEvent;
    use meerkat_core::event_injector::{InteractionSubscription, SubscribableInjector};
    use meerkat_core::interaction::{
        InboxInteraction, InteractionContent, InteractionId, PeerInputCandidate, PeerInputClass,
    };
    use meerkat_core::service::{
        AppendSystemContextRequest, AppendSystemContextResult, MobToolAuthorityContext,
        MobToolSnapshotContext, MobToolsFactory, SessionControlError, SessionHistoryPage,
        SessionHistoryQuery, SessionInfo, SessionQuery, SessionService, SessionServiceCommsExt,
        SessionServiceControlExt, SessionServiceHistoryExt, SessionSummary, SessionUsage,
        SessionView, StartTurnRequest,
    };
    use meerkat_core::time_compat::SystemTime;
    use meerkat_core::types::{ContentInput, HandlingMode, RenderMetadata, RunResult, Usage};
    use meerkat_core::{
        AppendSystemContextStatus, EventInjector, EventStream, Provider, StreamError,
    };
    use meerkat_core::{EventInjectorError, PlainEventSource};
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    const ED25519_PUBLIC_KEY_7: &str = "ed25519:BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=";

    fn assert_agent_mob_catalog_and_deadlines(dispatcher: &dyn AgentToolDispatcher) {
        use meerkat_core::{
            ToolDeadlineChain, ToolDeadlineContributor, ToolDeadlineOwner,
            ToolExecutionResolutionContext,
        };
        use std::time::Duration;
        let tools = dispatcher.tools();
        let catalog = dispatcher.tool_catalog();
        assert_eq!(catalog.len(), tools.len());
        assert!(!catalog.is_empty());
        let names = catalog
            .iter()
            .map(|entry| entry.tool.name.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(names.len(), tools.len());
        let args = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        let resolution = ToolExecutionResolutionContext::new(
            ToolDeadlineChain::new(vec![
                ToolDeadlineContributor::finite(
                    ToolDeadlineOwner::CoreToolDispatch,
                    Duration::from_secs(10),
                ),
                ToolDeadlineContributor::finite(
                    ToolDeadlineOwner::GatewayWire,
                    Duration::from_secs(15),
                ),
            ])
            .unwrap(),
        );
        for (entry, tool) in catalog.iter().zip(tools.iter()) {
            assert_eq!(
                serde_json::to_value(entry.tool.as_ref()).unwrap(),
                serde_json::to_value(tool.as_ref()).unwrap()
            );
            assert_eq!(entry.plane, meerkat_core::ToolPlaneClass::Session);
            assert_eq!(entry.callability, meerkat_core::ToolCallability::Callable);
            assert_eq!(
                entry.deferred_eligibility,
                meerkat_core::ToolCatalogDeferredEligibility::InlineOnly
            );
            let owns_deadline = matches!(
                tool.name.as_str(),
                TOOL_DELEGATE | TOOL_FORK_OFF | TOOL_COUNCIL
            );
            let expected = if owns_deadline {
                meerkat_core::ToolExecutionContract::default().with_tool_owned_deadline()
            } else {
                meerkat_core::ToolExecutionContract::default()
            };
            assert_eq!(entry.execution, expected, "{}", tool.name);
            let plan = dispatcher
                .resolve_execution_plan(
                    ToolCallView {
                        id: "catalog-deadline",
                        name: tool.name.as_str(),
                        args: &args,
                    },
                    &meerkat_core::ToolDispatchContext::default(),
                    &resolution,
                )
                .expect("resolve the owner's contract");
            assert_eq!(
                plan.effective_timeout(),
                Some(Duration::from_secs(if owns_deadline { 15 } else { 10 })),
                "{}",
                tool.name
            );
        }
        for owner in [TOOL_DELEGATE, TOOL_FORK_OFF, TOOL_COUNCIL] {
            assert!(
                names.contains(owner),
                "the fixture contains each lifetime owner"
            );
        }
    }

    #[derive(Debug, PartialEq)]
    struct AgentMobCatalogSnapshot {
        definition: String,
        plane: meerkat_core::ToolPlaneClass,
        callability: meerkat_core::ToolCallability,
        eligibility: meerkat_core::ToolCatalogDeferredEligibility,
        execution: meerkat_core::ToolExecutionContract,
        binding: meerkat_core::EphemeralToolBindingFingerprint,
    }

    fn agent_mob_catalog_snapshot(
        dispatcher: &dyn AgentToolDispatcher,
    ) -> Vec<AgentMobCatalogSnapshot> {
        let tools = dispatcher.tools();
        let catalog = dispatcher.tool_catalog();
        assert_eq!(tools.len(), catalog.len());
        tools
            .iter()
            .zip(catalog.iter())
            .map(|(tool, entry)| {
                let definition = serde_json::to_string(entry.tool.as_ref()).unwrap();
                assert_eq!(
                    definition,
                    serde_json::to_string(tool.as_ref()).unwrap(),
                    "tools and catalog retain the same ordered definitions"
                );
                AgentMobCatalogSnapshot {
                    definition,
                    plane: entry.plane,
                    callability: entry.callability,
                    eligibility: entry.deferred_eligibility.clone(),
                    execution: entry.execution.clone(),
                    binding: dispatcher
                        .execution_binding_fingerprint(tool.name.as_str())
                        .unwrap(),
                }
            })
            .collect()
    }

    #[tokio::test]
    async fn agent_mob_catalog_is_exact_only_for_explicit_deferred_discovery() {
        use meerkat_core::{ToolDiscovery, ToolDiscoveryMode};
        let state = MobMcpState::new_in_memory();
        let legacy = AgentMobToolSurface::new(
            Arc::clone(&state),
            None,
            create_only_authority(),
            "gpt-5.5".to_string(),
            SessionId::new(),
            None,
            None,
            None,
        );
        let original = agent_mob_catalog_snapshot(&legacy);
        assert!(!original.is_empty());
        assert_eq!(legacy.tool_catalog_capabilities(), Default::default());
        assert_agent_mob_catalog_and_deadlines(&legacy);
        let factory = AgentMobToolSurfaceFactory::new(state);
        let mut pins_only = ToolDiscovery::default();
        pins_only.inline.insert(TOOL_DELEGATE);
        let mut exactness = Vec::new();
        for (label, discovery, expected_exact) in [
            ("unset", ToolDiscovery::default(), false),
            (
                "inline",
                ToolDiscovery::with_mode(Some(ToolDiscoveryMode::Inline)),
                false,
            ),
            (
                "deferred",
                ToolDiscovery::with_mode(Some(ToolDiscoveryMode::Deferred)),
                true,
            ),
            ("pin without mode", pins_only, false),
        ] {
            let owner = SessionId::new();
            let surface = factory
                .build_mob_tools(meerkat_core::service::MobToolsBuildArgs {
                    session_id: owner.clone(),
                    model: "gpt-5.5".to_string(),
                    provider: meerkat_core::Provider::OpenAI,
                    self_hosted_server_id: None,
                    authority_context: Some(create_only_authority()),
                    effective_authority: None,
                    comms_name: None,
                    comms_runtime: None,
                    snapshot_context: meerkat_core::service::MobToolSnapshotContext::Standalone,
                    tool_discovery: discovery,
                })
                .await
                .expect("construct the actual source through its factory");
            assert_eq!(
                agent_mob_catalog_snapshot(surface.as_ref()),
                original,
                "{label}"
            );
            assert_agent_mob_catalog_and_deadlines(surface.as_ref());
            let before_binding = surface.tool_catalog_capabilities();
            assert!(!before_binding.may_require_catalog_control_plane);
            let surface = surface
                .bind_ops_lifecycle(
                    Arc::new(meerkat_runtime::ops_lifecycle::RuntimeOpsLifecycleRegistry::new()),
                    owner,
                )
                .expect("bind a uniquely held source")
                .into_dispatcher();
            assert_eq!(
                agent_mob_catalog_snapshot(surface.as_ref()),
                original,
                "{label} after binding"
            );
            assert_agent_mob_catalog_and_deadlines(surface.as_ref());
            assert_eq!(
                surface.tool_catalog_capabilities(),
                before_binding,
                "ops binding retains the host's discovery choice for {label}"
            );
            let gateway = meerkat_core::ToolGatewayBuilder::new()
                .add_dispatcher(surface)
                .build()
                .expect("compose the bound source");
            assert_agent_mob_catalog_and_deadlines(&gateway);
            exactness.push((
                label,
                before_binding.exact_catalog,
                gateway.tool_catalog_capabilities().exact_catalog,
                expected_exact,
            ));
        }
        // Every mode has already passed the same catalogue and deadline
        // controls before this assertion distinguishes the explicit opt-in.
        for (label, leaf, gateway, expected) in exactness {
            assert_eq!((leaf, gateway), (expected, expected), "{label}");
        }
    }

    /// The worker tools make workers. No worker tool's text sends a model to
    /// them for an agent that should stay: `delegate` and `mob_create` name
    /// `identity_create` for a long-term agent, as a tool a host may offer.
    #[test]
    fn the_worker_tools_text_keeps_workers_for_workers() {
        let tools = build_tool_defs();
        for tool in tools.iter() {
            let text = tool.description.to_lowercase();
            for sent_here in ["long-lived collaborator", "long-lived team"] {
                assert!(
                    !text.contains(sent_here),
                    "{} still says `{sent_here}`",
                    tool.name
                );
            }
        }
        for name in [TOOL_DELEGATE, TOOL_MOB_CREATE] {
            let tool = tools
                .iter()
                .find(|tool| tool.name == name)
                .unwrap_or_else(|| panic!("{name} is a worker tool"));
            assert!(
                tool.description
                    .contains("identity_create (when your tool list has it)"),
                "{name} names identity_create for a long-term agent, as a tool that may be \
                 absent"
            );
            assert!(
                tool.description.contains("long-term agent"),
                "{name} says what identity_create is for"
            );
        }
    }

    /// A mob that is not served has a word of its own for each reason, and
    /// none of them reads idle, busy or finished.
    #[test]
    fn a_mob_that_is_not_served_stands_by_its_own_word() {
        use crate::{HostedMobIdle, MobStandingView};
        for (observed, word) in [
            (HostedMobIdle::Unloading, "unloading"),
            (HostedMobIdle::Held, "held"),
            (HostedMobIdle::Quarantined, "quarantined"),
            (HostedMobIdle::Dormant, "dormant"),
            (HostedMobIdle::Loading, "loading"),
            (HostedMobIdle::Changed, "changed"),
            (HostedMobIdle::SetIncomplete, "set_incomplete"),
            (HostedMobIdle::Absent, "absent"),
        ] {
            let view = MobStandingView::of(&observed);
            assert_eq!(view.standing.as_str(), word);
            assert!(view.counts.is_none() && view.causes.is_empty() && view.reason.is_none());
            assert!(!view.sentence.is_empty());
            let rendered = json!(view);
            assert_eq!(rendered["standing"], json!(word));
            assert!(rendered.get("counts").is_none(), "{rendered}");
            // The wire answer is the same word and nothing else.
            let mob_id = MobId::from("asked");
            assert_eq!(
                json!(crate::wire_mob_standing(&mob_id, &observed)),
                json!({ "mob_id": "asked", "standing": word })
            );
        }
    }

    /// What the set's own record answers for a mob with no actor to ask
    /// reads in a served mob's words, with no counts: a mob that is not
    /// loaded and stopped reads `stopped`, and a mob this process destroyed
    /// reads `finished` with `destroyed`.
    #[test]
    fn a_mob_the_sets_record_answers_for_stands_in_a_served_mobs_words_without_counts() {
        use crate::{HostedMobIdle, MobStandingView};
        let mob_id = MobId::from("asked");

        let stopped = MobStandingView::of(&HostedMobIdle::DormantStopped);
        assert_eq!(stopped.standing.as_str(), "stopped");
        assert!(stopped.reason.is_none() && stopped.counts.is_none() && stopped.causes.is_empty());
        assert_eq!(
            json!(crate::wire_mob_standing(
                &mob_id,
                &HostedMobIdle::DormantStopped
            )),
            json!({ "mob_id": "asked", "standing": "stopped" })
        );

        let destroyed = MobStandingView::of(&HostedMobIdle::Destroyed);
        assert_eq!(destroyed.standing.as_str(), "finished");
        assert_eq!(
            destroyed
                .reason
                .as_ref()
                .map(meerkat_contracts::WireMobStandingReason::as_str),
            Some("destroyed")
        );
        assert!(destroyed.counts.is_none() && destroyed.causes.is_empty());
        assert!(
            destroyed.sentence.contains("finished (destroyed)"),
            "{}",
            destroyed.sentence
        );
        assert_eq!(
            json!(crate::wire_mob_standing(&mob_id, &HostedMobIdle::Destroyed)),
            json!({ "mob_id": "asked", "standing": "finished", "reason": "destroyed" })
        );
    }

    /// The served words through this crate's one projection, on real mobs:
    /// a mob closed idle reads `closed` with the reason's wire word, in the
    /// view and on the wire; a completed mob reads `finished` with
    /// `completed` and no causes; the counts are the wire's four; and a mob
    /// whose actor can no longer be asked reads `unknown` with the cause
    /// `observation_failed`, no counts and nothing of an error's text.
    #[tokio::test]
    async fn a_served_mob_stands_in_the_wires_words_in_the_view_and_on_the_wire() {
        use crate::{HostedMobIdle, MobStandingView};
        let zero_counts = json!({
            "roster_transitions": 0,
            "runs": 0,
            "parked_admission": 0,
            "foreground_owners": 0,
        });
        let state = MobMcpState::new_in_memory();

        let closed_id = state
            .mob_create_definition(sample_definition("standing-closed"))
            .await
            .expect("create the mob to close");
        let handle = state.handle_for(&closed_id).await.expect("its handle");
        assert!(
            matches!(
                handle.close_if_idle().await,
                Ok(meerkat_mob::CloseIfIdleOutcome::Closed)
            ),
            "a quiet mob closes idle"
        );
        let observation = handle
            .observe_idle()
            .await
            .expect("a closed actor still answers the read");
        let view = MobStandingView::of_observation(&observation);
        assert_eq!(view.standing.as_str(), "closed");
        assert_eq!(
            view.reason
                .as_ref()
                .map(meerkat_contracts::WireMobStandingReason::as_str),
            Some("idle_close")
        );
        assert!(view.causes.is_empty());
        assert!(
            view.sentence.contains("closed (idle_close)") && view.sentence.contains("not finished"),
            "{}",
            view.sentence
        );
        let rendered = json!(view);
        assert_eq!(rendered["reason"], json!("idle_close"), "{rendered}");
        assert_eq!(rendered["counts"], zero_counts, "{rendered}");
        assert_eq!(
            json!(crate::wire_mob_standing(
                &closed_id,
                &HostedMobIdle::Observed(observation)
            )),
            json!({
                "mob_id": "standing-closed",
                "standing": "closed",
                "reason": "idle_close",
                "counts": zero_counts,
            })
        );

        let finished_id = state
            .mob_create_definition(sample_definition("standing-finished"))
            .await
            .expect("create the mob to complete");
        state
            .mob_complete(&finished_id)
            .await
            .expect("complete the mob");
        let finished = state
            .mob_standing(&finished_id)
            .await
            .expect("the standing of a completed mob");
        assert_eq!(
            json!(finished),
            json!({
                "mob_id": "standing-finished",
                "standing": "finished",
                "reason": "completed",
                "counts": zero_counts,
            })
        );

        let gone_id = state
            .mob_create_definition(sample_definition("standing-gone"))
            .await
            .expect("create the mob to destroy");
        let gone = state.handle_for(&gone_id).await.expect("its handle");
        state.mob_destroy(&gone_id).await.expect("destroy the mob");
        let unanswered = json!(MobStandingView::ask(&gone).await);
        assert_eq!(unanswered["standing"], json!("unknown"), "{unanswered}");
        assert_eq!(
            unanswered["causes"],
            json!(["observation_failed"]),
            "{unanswered}"
        );
        assert!(unanswered.get("counts").is_none(), "{unanswered}");
        assert!(unanswered.get("reason").is_none(), "{unanswered}");
        assert_eq!(
            unanswered["sentence"],
            json!(
                "The mob's actor refused this read or could not be asked: where the mob stands \
                 is unknown, not idle."
            ),
            "the sentence is the cause's own, never an error's text"
        );
    }

    /// Every cause an observation can give for an unknown standing goes out
    /// under its own word: the wire's word is the word the observation's
    /// own type gives the cause, and none is dropped or sent as a word this
    /// version does not name.
    #[test]
    fn every_cause_of_an_unknown_standing_has_its_wire_word() {
        let mut unread = meerkat_mob::MobUnread::default();
        unread.no_runtime_adapter = true;
        unread.members_placed = 1;
        unread.sessions_not_readable = 1;
        unread.member_inbox_unread = 1;
        unread.peer_delivery_unconfirmed = 1;
        unread.unstable = true;
        unread.member_work_unvalidated = 1;
        unread.detached_work_lost = true;
        unread.aborted_task_left_work = 1;
        unread.session_exit_unread = true;
        unread.live_channel_unread = 1;
        unread.remote_turn_intents_unread = true;
        unread.previous_attachment_cleanup = 1;
        unread.inputs_owed_to_no_registration = 1;
        unread.owned_mob_members_unread = 1;
        unread.member_operation_missing = 1;
        unread.scan_not_run = true;
        let causes: Vec<meerkat_mob::MobUnknownCause> = unread.causes().collect();
        assert_eq!(causes.len(), 17, "{causes:?}");
        for cause in causes {
            let wire = crate::wire_mob_unknown_cause(cause);
            assert!(
                !matches!(
                    wire,
                    meerkat_contracts::WireMobUnknownCause::Unrecognized(_)
                ),
                "{cause:?} has no wire word of its own"
            );
            assert_eq!(wire.as_str(), cause.as_str(), "{cause:?}");
        }
    }

    /// The standing read of a hosted mob is bounded. An observation that
    /// does not come back within the bound reads `unknown` with the cause
    /// `observation_timed_out` and no counts, as a typed answer and not an
    /// error; the read after it answers what the actor observed.
    #[tokio::test(start_paused = true)]
    async fn a_standing_read_not_answered_in_time_reads_unknown_with_its_cause() {
        let state = MobMcpState::new_in_memory();
        let mob_id = state
            .mob_create_definition(sample_definition("standing-slow"))
            .await
            .expect("create the mob");
        // Park the observation right after the actor answered it, so that
        // it does not come back to the caller.
        let hold = Arc::new(crate::InsertHold::default());
        *state
            .idle_observation_hold
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::clone(&hold));

        let late = state
            .mob_standing(&mob_id)
            .await
            .expect("a late observation is a typed answer, not an error");
        assert!(
            hold.reached.load(std::sync::atomic::Ordering::SeqCst),
            "the observation was parked, so the bound is what answered"
        );
        assert_eq!(
            json!(late),
            json!({
                "mob_id": "standing-slow",
                "standing": "unknown",
                "causes": ["observation_timed_out"],
            })
        );
        hold.release.notify_waiters();

        let answered = json!(
            state
                .mob_standing(&mob_id)
                .await
                .expect("the next read is answered")
        );
        // What the actor observed, whichever word it is: its counts are
        // there, and the bound's cause is not.
        assert!(answered["counts"].is_object(), "{answered}");
        assert!(
            !answered["causes"]
                .as_array()
                .is_some_and(|causes| causes.contains(&json!("observation_timed_out"))),
            "{answered}"
        );
    }

    /// One answer on both paths for an actor that cannot be asked: a mob
    /// whose actor is gone while the set's record still serves it reads
    /// `unknown` with `observation_failed` and no counts on the wire answer,
    /// as the handle's view reads it, and the released observation still
    /// answers the actor's error.
    #[tokio::test]
    async fn the_wire_answer_reads_unknown_when_the_serving_actor_cannot_be_asked() {
        use crate::MobStandingView;
        let state = MobMcpState::new_in_memory();
        let mob_id = state
            .mob_create_definition(sample_definition("standing-unasked"))
            .await
            .expect("create the mob");
        // Ended through its own handle, behind the set's back: the record
        // still serves this actor.
        let handle = state.handle_for(&mob_id).await.expect("its handle");
        handle.destroy().await.expect("destroy through the handle");

        let on_the_wire = json!(
            state
                .mob_standing(&mob_id)
                .await
                .expect("an actor's refusal is a typed answer on the wire")
        );
        println!("the serving actor cannot be asked: {on_the_wire}");
        assert_eq!(
            on_the_wire,
            json!({
                "mob_id": "standing-unasked",
                "standing": "unknown",
                "causes": ["observation_failed"],
            })
        );
        let in_the_view = json!(MobStandingView::ask(&handle).await);
        assert_eq!(in_the_view["standing"], on_the_wire["standing"]);
        assert_eq!(in_the_view["causes"], on_the_wire["causes"]);
        assert!(
            state.mob_idle_observation(&mob_id).await.is_err(),
            "the released observation still answers the actor's error"
        );
    }

    /// The `mob_check_member` note is chosen from typed fields. It opens
    /// with the sentence of the member's standing. Each preview
    /// marker says why the preview is missing and whether checking again
    /// helps, and claims only `status` and `progress.run_state` as current
    /// where a degraded read still observed them; an open turn keeps its
    /// running note, which alone says the preview is from the last completed
    /// turn when the preview was observed.
    #[test]
    fn check_member_note_is_chosen_by_marker_and_run_state() {
        use meerkat_contracts::{WireMemberPreviewUnavailable as Marker, WireMemberRunState};
        let status = |preview_unavailable: Option<Marker>,
                      run_state: Option<WireMemberRunState>| {
            meerkat_contracts::MobMemberStatusResult {
                status: meerkat_contracts::WireMobMemberStatus::Active,
                member_ref: meerkat_contracts::WireMemberRef::encode("mob", "member"),
                output_preview: None,
                error: None,
                tokens_used: 0,
                is_final: false,
                current_session_id: None,
                peer_connectivity: None,
                kickoff: None,
                external_member: None,
                resolved_capabilities: None,
                progress: run_state.map(|run_state| {
                    meerkat_contracts::WireMemberProgressSnapshot {
                        run_state,
                        in_flight_work: 0,
                        last_progress_at_ms: 0,
                        last_progress_event: meerkat_contracts::WireMemberProgressEvent::Unchanged,
                        health: meerkat_contracts::WireMemberHealthClass::Unknown,
                    }
                }),
                activity: None,
                detached_jobs: None,
                placement: None,
                control_reachability: None,
                comms_reachability: None,
                last_seen_ms: None,
                freshness_reason: None,
                lifecycle_capabilities: None,
                non_portable_disabled: None,
                preview_unavailable,
                registration_refusal: None,
                custody_deferred: None,
            }
        };
        let note = |marker: Option<Marker>, run_state: Option<WireMemberRunState>| {
            let status = status(marker, run_state);
            Some(check_member_note(&status, MemberStanding::of(&status)))
        };
        let seated = MemberStanding::NoRunOpen.sentence();
        let unread = MemberStanding::RunStateUnread.sentence();
        assert!(seated.contains("no turn is open") && !seated.contains("idle"));
        assert!(unread.contains("do not take it for idle"));

        // No marker: the running note while a turn is open; otherwise the
        // standing's own sentence, which never says idle.
        assert_eq!(
            note(None, Some(WireMemberRunState::RunOpen)).as_deref(),
            Some(MEMBER_TURN_RUNNING_NOTE)
        );
        assert_eq!(
            note(None, Some(WireMemberRunState::Idle)).as_deref(),
            Some(seated)
        );
        assert_eq!(
            note(None, Some(WireMemberRunState::Unknown)).as_deref(),
            Some(unread)
        );
        assert_eq!(note(None, None).as_deref(), Some(unread));

        // A transient miss: retry later; only status and run_state are claimed
        // current.
        for (marker, expected) in [
            (
                Marker::ObservationDeadline,
                PREVIEW_OBSERVATION_DEADLINE_NOTE,
            ),
            (Marker::ReadFailed, PREVIEW_READ_FAILED_NOTE),
        ] {
            assert_eq!(
                note(Some(marker), Some(WireMemberRunState::Idle)),
                Some(format!("{seated} {expected}"))
            );
            assert!(expected.contains("Check again later"));
            assert!(expected.contains("status and progress.run_state are current"));
            assert!(expected.contains("the other progress fields may be from an earlier read"));
            assert_eq!(
                note(Some(marker), Some(WireMemberRunState::RunOpen)),
                Some(format!("{MEMBER_TURN_RUNNING_SENTENCE} {expected}")),
                "an open turn keeps its running note alongside the marker's"
            );
        }

        // No readable session: the preview will not come back by retrying.
        let absent = note(Some(Marker::SessionAbsent), Some(WireMemberRunState::Idle))
            .expect("an absent session is called out");
        assert_eq!(absent, format!("{seated} {PREVIEW_SESSION_ABSENT_NOTE}"));
        assert!(absent.contains("no readable session"));
        assert!(absent.contains("checking again will not bring them back"));
        assert!(!absent.contains("Check again later"));

        // Retiring: the fast path reads no session and carries no progress.
        // The marker's note opens with the standing itself, so it stands
        // alone.
        let mut retiring_status = status(Some(Marker::NotObservedWhileRetiring), None);
        retiring_status.status = meerkat_contracts::WireMobMemberStatus::Retiring;
        assert_eq!(
            MemberStanding::of(&retiring_status),
            MemberStanding::Retiring
        );
        let retiring = check_member_note(&retiring_status, MemberStanding::Retiring);
        assert_eq!(retiring, PREVIEW_NOT_OBSERVED_WHILE_RETIRING_NOTE);
        assert!(retiring.contains("retiring"));
        assert!(!retiring.contains("progress"));

        // A store that refuses the session read now: a later check asks the
        // store again, with no promise that it answers then, and the run
        // state was still observed.
        let refused = note(Some(Marker::StoreRefused), Some(WireMemberRunState::Idle))
            .expect("a refused session read is called out");
        assert_eq!(refused, format!("{seated} {PREVIEW_STORE_REFUSED_NOTE}"));
        assert!(refused.contains("refuses to read the member's session now"));
        assert!(refused.contains("A later check asks the store again"));
        assert!(!refused.contains("checking again will not bring them back"));
        assert!(!refused.contains("Check again later"));
        assert!(refused.contains("status and progress.run_state are current"));
        assert_eq!(
            note(
                Some(Marker::StoreRefused),
                Some(WireMemberRunState::RunOpen)
            ),
            Some(format!(
                "{MEMBER_TURN_RUNNING_SENTENCE} {PREVIEW_STORE_REFUSED_NOTE}"
            )),
            "an open turn keeps its running note alongside the marker's"
        );

        // The standing is chosen from the typed status alone, one word for
        // each: finished and unknown never read as seated, and a seated
        // member whose run state was not read has a word of its own.
        for (wire, run_state, expected, word) in [
            (
                meerkat_contracts::WireMobMemberStatus::Completed,
                Some(WireMemberRunState::Idle),
                MemberStanding::Finished,
                "finished",
            ),
            (
                meerkat_contracts::WireMobMemberStatus::Unknown,
                None,
                MemberStanding::Unknown,
                "unknown",
            ),
            (
                meerkat_contracts::WireMobMemberStatus::Broken,
                None,
                MemberStanding::Broken,
                "broken",
            ),
            (
                meerkat_contracts::WireMobMemberStatus::Active,
                Some(WireMemberRunState::RunOpen),
                MemberStanding::Running,
                "running",
            ),
            (
                meerkat_contracts::WireMobMemberStatus::Active,
                Some(WireMemberRunState::Idle),
                MemberStanding::NoRunOpen,
                "no_run_open",
            ),
            (
                meerkat_contracts::WireMobMemberStatus::Active,
                Some(WireMemberRunState::Unknown),
                MemberStanding::RunStateUnread,
                "run_state_unread",
            ),
            (
                meerkat_contracts::WireMobMemberStatus::Active,
                None,
                MemberStanding::RunStateUnread,
                "run_state_unread",
            ),
        ] {
            let mut member = status(None, run_state);
            member.status = wire;
            let standing = MemberStanding::of(&member);
            assert_eq!(standing, expected, "{wire:?} {run_state:?}");
            assert_eq!(json!(standing), json!(word));
            let rendered = json!(CheckMemberResult {
                note: check_member_note(&member, standing),
                status: member,
                standing,
            });
            assert_eq!(rendered["standing"], json!(word));
            assert!(
                rendered["note"]
                    .as_str()
                    .is_some_and(|note| !note.is_empty()),
                "{rendered}"
            );
        }

        // Every note is distinct: the variant decides it.
        let notes = [
            PREVIEW_OBSERVATION_DEADLINE_NOTE,
            PREVIEW_READ_FAILED_NOTE,
            PREVIEW_SESSION_ABSENT_NOTE,
            PREVIEW_NOT_OBSERVED_WHILE_RETIRING_NOTE,
            PREVIEW_STORE_REFUSED_NOTE,
            MEMBER_TURN_RUNNING_NOTE,
        ];
        let distinct: std::collections::BTreeSet<_> = notes.iter().collect();
        assert_eq!(distinct.len(), notes.len());
    }

    /// T-B12 (DEC-P7B-18, ADJ-P7-6): the LLM-visible delegation roster is
    /// snapshot-pinned. No live, host, grant, or member-history tools may drift
    /// into the agent-facing surface without a reviewed roster change.
    #[test]
    fn agent_tool_roster_unchanged() {
        let names = |defs: Arc<[Arc<ToolDef>]>| -> Vec<String> {
            defs.iter().map(|def| def.name.to_string()).collect()
        };

        // Full composition (profile store + snapshot provider present).
        assert_eq!(
            names(build_tool_defs_with_profile_support(true, true, true)),
            vec![
                "delegate",
                "conclude_objective",
                "mob_create",
                "mob_destroy",
                "mob_spawn_member",
                "fork_off",
                "council",
                "mob_retire_member",
                "mob_check_member",
                "mob_member_inbox",
                "mob_member_input_cause",
                "mob_member_load",
                "mob_list_members",
                "mob_list",
                "mob_wire",
                "mob_unwire",
                "mob_profile_create",
                "mob_profile_get",
                "mob_profile_list",
                "mob_profile_update",
                "mob_profile_delete",
                "mob_profile_list_sources",
            ],
            "agent-facing roster (full composition) must stay exactly this set"
        );

        // Minimal composition.
        assert_eq!(
            names(build_tool_defs()),
            vec![
                "delegate",
                "conclude_objective",
                "mob_create",
                "mob_destroy",
                "mob_spawn_member",
                "fork_off",
                "council",
                "mob_retire_member",
                "mob_check_member",
                "mob_member_inbox",
                "mob_member_input_cause",
                "mob_member_load",
                "mob_list_members",
                "mob_list",
                "mob_wire",
                "mob_unwire",
            ],
            "agent-facing roster (minimal composition) must stay exactly this set"
        );

        // Explicit negatives (SD-4/SD-7/§16.9): none of the phase-7
        // console verbs leak into the LLM-visible tool surface.
        let full = names(build_tool_defs_with_profile_support(true, true, true));
        for forbidden in [
            "mob_member_history",
            "mob_hosts",
            "mob_route_installs",
            "mob_bind_host",
            "mob_revoke_host",
            "mob_grant_scopes",
            "mob_revoke_scopes",
            "mob_grants",
            "mob_member_live_open",
            "mob_member_live_close",
            "mob_member_live_status",
            "mob_member_live_control",
            "mob_hard_cancel_member",
        ] {
            assert!(
                !full.iter().any(|name| name == forbidden),
                "{forbidden} must never appear in the agent-facing roster"
            );
        }
    }

    #[test]
    fn fork_off_commits_caller_task_and_guidance_visibly() {
        let input = fork_off_child_input("Inspect the ledger", Some("Return a concise finding"));

        assert!(input.contains("DELEGATED DURABLE FORK"));
        assert!(input.contains("Task:\nInspect the ledger"));
        assert!(input.contains("Expected output guidance:\nReturn a concise finding"));
        assert!(input.contains("parent remains responsible for replying to the user"));
        assert!(input.contains("Do not attempt autonomous cross-session delivery"));
    }

    #[test]
    fn fork_off_schema_keeps_source_authority_out_of_llm_arguments() {
        let definitions = build_tool_defs();
        let definition = definitions
            .iter()
            .find(|definition| definition.name == "fork_off")
            .expect("fork_off tool definition");
        let required = definition.input_schema["required"]
            .as_array()
            .expect("fork_off required fields");
        for field in ["member_id", "task"] {
            assert!(
                required.iter().any(|entry| entry == field),
                "fork_off schema must require {field}"
            );
        }
        let properties = definition.input_schema["properties"]
            .as_object()
            .expect("fork_off properties");
        for forbidden in ["mob_id", "source_member_id", "profile"] {
            assert!(
                !properties.contains_key(forbidden),
                "fork_off must infer {forbidden} from the current durable session binding"
            );
        }
    }

    /// The schemas advertise the numeric bounds the tools enforce, so a
    /// value the schema allows is never rejected (0 used to be advertised for
    /// max_run_secs and the council bounds, and refused).
    #[test]
    fn fork_off_and_council_schemas_advertise_the_enforced_numeric_bounds() {
        use meerkat_mob::temporary_council::{
            MAX_TEMPORARY_COUNCIL_DURATION, MAX_TEMPORARY_COUNCIL_EXCHANGES,
            MAX_TEMPORARY_COUNCIL_RESULT_BYTES, MAX_TEMPORARY_COUNCIL_ROUNDS,
            MIN_TEMPORARY_COUNCIL_RESULT_BYTES,
        };
        let definitions = build_tool_defs();
        let property = |tool: &str, field: &str| {
            let definition = definitions
                .iter()
                .find(|definition| definition.name == tool)
                .unwrap_or_else(|| panic!("{tool} tool definition"));
            definition.input_schema["properties"][field].clone()
        };
        let bounds = |tool: &str, field: &str| {
            let schema = property(tool, field);
            (schema["minimum"].as_u64(), schema["maximum"].as_u64())
        };

        assert_eq!(bounds("fork_off", "max_run_secs"), (Some(1), None));
        assert_eq!(
            bounds("fork_off", "max_text_bytes"),
            (
                Some(meerkat_mob::HELPER_RESULT_TRUNCATION_MARKER.len() as u64),
                None
            )
        );
        assert_eq!(
            bounds("council", "timeout_seconds"),
            (Some(1), Some(MAX_TEMPORARY_COUNCIL_DURATION.as_secs()))
        );
        assert_eq!(
            bounds("council", "max_rounds"),
            (Some(1), Some(u64::from(MAX_TEMPORARY_COUNCIL_ROUNDS)))
        );
        assert_eq!(
            bounds("council", "max_exchanges"),
            (Some(1), Some(u64::from(MAX_TEMPORARY_COUNCIL_EXCHANGES)))
        );
        assert_eq!(
            bounds("council", "max_result_bytes"),
            (
                Some(MIN_TEMPORARY_COUNCIL_RESULT_BYTES as u64),
                Some(MAX_TEMPORARY_COUNCIL_RESULT_BYTES as u64)
            )
        );
    }

    #[test]
    fn fork_off_common_case_uses_bounded_result_defaults() {
        let args: ForkOffArgs = serde_json::from_value(serde_json::json!({
            "member_id": "analysis-fork",
            "task": "Inspect the ledger"
        }))
        .expect("minimal fork_off args");

        assert_eq!(args.result_label, "fork_off_result");
        assert_eq!(args.max_text_bytes, 16 * 1024);
        assert_eq!(args.message_count, None);
        assert_eq!(args.expected_output, None);
    }

    #[test]
    fn fork_off_rejects_unknown_arguments_instead_of_ignoring_them() {
        // Regression: a downstream calendar member passed a field fork_off does
        // not define and the call proceeded as if it had been honoured.
        let raw = serde_json::value::RawValue::from_string(
            serde_json::json!({
                "member_id": "analysis-fork",
                "task": "Inspect the ledger",
                "retire_after_secs": 300
            })
            .to_string(),
        )
        .expect("raw args");
        let call = ToolCallView {
            id: "fork-unknown-arg",
            name: "fork_off",
            args: &raw,
        };
        let error = call
            .parse_args::<ForkOffArgs>()
            .err()
            .expect("an unknown fork_off argument must be rejected");
        assert!(
            error.to_string().contains("retire_after_secs"),
            "the rejection must name the unknown field so the model can correct it: {error}"
        );

        let schema = serde_json::to_value(schemars::schema_for!(ForkOffArgs)).expect("schema");
        assert_eq!(
            schema["additionalProperties"],
            serde_json::Value::Bool(false),
            "the advertised schema must match the parser and refuse extra fields"
        );
    }

    #[test]
    fn test_agent_surface_destroy_error_preserves_incomplete_error_data() {
        let raw = serde_json::value::RawValue::from_string("{}".to_string()).expect("raw args");
        let call = ToolCallView {
            id: "test-1",
            name: "mob_destroy",
            args: &raw,
        };
        let mut report = meerkat_mob::MobDestroyReport::default();
        report.errors.push("worker: archive failed".to_string());

        let error = AgentMobToolSurface::map_destroy_error(
            call,
            crate::MobMcpDestroyError::Incomplete { report },
        );
        let data = error
            .structured_data()
            .expect("incomplete destroy should include structured data");

        assert_eq!(
            data.get("code").and_then(serde_json::Value::as_str),
            Some("mob_destroy_incomplete")
        );
        assert_eq!(
            data.get("retryable").and_then(serde_json::Value::as_bool),
            Some(true)
        );
        assert!(data.get("destroy_report").is_some());
    }

    #[test]
    fn test_agent_surface_mob_error_preserves_provider_auth_data() {
        let raw = serde_json::value::RawValue::from_string("{}".to_string()).expect("raw args");
        let call = ToolCallView {
            id: "test-1",
            name: "mob_spawn_member",
            args: &raw,
        };
        let failure = meerkat_core::service::SessionProviderAuthFailure {
            kind: meerkat_core::AuthErrorKind::InteractiveLoginRequired,
            provider: meerkat_core::Provider::OpenAI,
            realm_id: Some(meerkat_core::RealmId::parse("project").expect("realm")),
            binding_id: Some(meerkat_core::BindingId::parse("openai").expect("binding")),
        };

        let error = AgentMobToolSurface::map_mob_error(
            call,
            MobError::SessionError(meerkat_core::SessionError::provider_auth_failure(failure)),
        );
        let data = error
            .structured_data()
            .expect("provider-auth failures should retain typed data");

        assert_eq!(data["cause"], "provider_auth");
        assert_eq!(data["kind"], "interactive_login_required");
        assert_eq!(data["provider"], "openai");
        assert_eq!(data["realm_id"], "project");
        assert_eq!(data["binding_id"], "openai");
    }

    /// A refusal that is not passed on keeps the two typed facts that carry
    /// no member identity, its class and whether a retry can help, in its
    /// text and in its data, and nothing else of the refusal. The outcome
    /// of a fork's run and a council's failure follow the mob's audience
    /// the same way: their texts are the fixed text from a mob that has
    /// one, and their own from a mob that has none.
    #[test]
    fn a_refusal_not_passed_on_keeps_its_class_and_retry_flag_and_nothing_else() {
        use meerkat_contracts::MobSpawnManyFailureCause as Class;
        let raw = serde_json::value::RawValue::from_string("{}".to_string()).expect("raw args");
        let call = ToolCallView {
            id: "test-1",
            name: "mob_retire_member",
            args: &raw,
        };
        let answered = |class: Option<Class>, retryable: bool| {
            let error = AgentMobToolSurface::answer_mob_refusal(
                call,
                crate::AgentMobRefusal::NotShown { class, retryable },
            );
            (
                error.to_string(),
                error.structured_data().map(|data| data.to_string()),
            )
        };
        let (text, data) = answered(None, true);
        assert!(
            text.contains(crate::MOB_REFUSED) && text.contains("The call can be retried."),
            "{text}"
        );
        assert_eq!(data, Some(json!({ "retryable": true }).to_string()));
        let (text, data) = answered(Some(Class::WiringError), false);
        assert!(
            text.contains(crate::MOB_REFUSED)
                && text.contains("Refusal class: wiring_error.")
                && !text.contains("retried"),
            "{text}"
        );
        assert_eq!(data, Some(json!({ "class": "wiring_error" }).to_string()));
        let (text, data) = answered(None, false);
        assert!(text.contains(crate::MOB_REFUSED), "{text}");
        assert_eq!(data, None, "no member, stage or session reaches the data");

        // The outcome of a fork's run.
        let mob_id = MobId::from("guarded-mob");
        let failed = || {
            let mut completion = ForkOffCompletion::empty(
                "forked-child".to_string(),
                meerkat_contracts::WireMemberRef::encode("guarded-mob", "forked-child"),
                ForkOffCompletionStatus::Failed,
            );
            completion.error = Some("the run failed while other-worker held the store".into());
            completion.retirement_error = Some("retire of other-worker is stuck".into());
            completion
        };
        let whole = failed().for_agent(&mob_id, false);
        assert_eq!(whole.error, failed().error);
        assert_eq!(whole.retirement_error, failed().retirement_error);
        let cut = failed().for_agent(&mob_id, true);
        for text in [cut.error.as_deref(), cut.retirement_error.as_deref()] {
            let text = text.expect("the field stays present");
            assert!(
                text.contains(crate::MOB_REFUSED) && !text.contains("other-worker"),
                "{text}"
            );
        }
        assert!(matches!(cut.status, ForkOffCompletionStatus::Failed));

        // A council's failure, as the tool answers it and as a detached
        // council's completion carries it.
        let failure = TemporaryCouncilError::InvalidRequest {
            detail: "participant other-worker is not seated".to_string(),
        };
        assert!(
            AgentMobToolSurface::council_failure_text("council", false, &failure)
                .contains("other-worker")
        );
        assert_eq!(
            AgentMobToolSurface::council_failure_text("council", true, &failure),
            crate::MOB_REFUSED
        );
    }

    /// A Rust source with its comments, string literals and character
    /// literals blanked to spaces, line ends kept. What is left is code, so
    /// a count over it counts calls and not their mention. A lifetime is
    /// code.
    fn code_only(source: &str) -> String {
        let chars: Vec<char> = source.chars().collect();
        let len = chars.len();
        let at = |index: usize| chars.get(index).copied().unwrap_or('\0');
        let is_name = |c: char| c.is_alphanumeric() || c == '_';
        let mut code = chars.clone();
        let mut blank = |from: usize, to: usize| {
            for slot in code.iter_mut().take(to.min(len)).skip(from) {
                if *slot != '\n' {
                    *slot = ' ';
                }
            }
        };
        let mut i = 0;
        while i < len {
            match (at(i), at(i + 1)) {
                ('/', '/') => {
                    let mut end = i;
                    while end < len && at(end) != '\n' {
                        end += 1;
                    }
                    blank(i, end);
                    i = end;
                }
                ('/', '*') => {
                    // Block comments nest.
                    let mut depth = 1;
                    let mut end = i + 2;
                    while end < len && depth > 0 {
                        match (at(end), at(end + 1)) {
                            ('/', '*') => {
                                depth += 1;
                                end += 2;
                            }
                            ('*', '/') => {
                                depth -= 1;
                                end += 2;
                            }
                            _ => end += 1,
                        }
                    }
                    blank(i, end);
                    i = end;
                }
                ('"', _) => {
                    let mut end = i + 1;
                    while end < len && at(end) != '"' {
                        end += if at(end) == '\\' { 2 } else { 1 };
                    }
                    blank(i + 1, end);
                    i = end + 1;
                }
                // A raw string, also behind a `b` or `c` prefix: `r`, any
                // number of `#`, then the quote. An `r` inside a name is
                // not one.
                ('r', '"' | '#')
                    if i == 0
                        || !is_name(at(i - 1))
                        || (matches!(at(i - 1), 'b' | 'c') && (i < 2 || !is_name(at(i - 2)))) =>
                {
                    let mut open = i + 1;
                    while at(open) == '#' {
                        open += 1;
                    }
                    let hashes = open - (i + 1);
                    if at(open) == '"' {
                        let mut end = open + 1;
                        while end < len
                            && !(at(end) == '"' && (1..=hashes).all(|k| at(end + k) == '#'))
                        {
                            end += 1;
                        }
                        blank(open + 1, end);
                        i = end + 1 + hashes;
                    } else {
                        i += 1;
                    }
                }
                ('\'', '\\') => {
                    // The escaped character is never the closing quote.
                    let mut end = i + 3;
                    while end < len && at(end) != '\'' {
                        end += 1;
                    }
                    blank(i + 1, end);
                    i = end + 1;
                }
                ('\'', _) if at(i + 2) == '\'' => {
                    blank(i + 1, i + 2);
                    i += 3;
                }
                _ => i += 1,
            }
        }
        code.into_iter().collect()
    }

    /// The source guard below counts in code only: a call that stands in a
    /// comment or in a string literal is not counted, and a quote, a brace
    /// or a comment mark inside a literal does not move what is read as
    /// code after it.
    #[test]
    fn the_source_guard_reads_code_and_not_comments_or_literals() {
        for (source, code) in [
            ("a // b \"c\"\nd", "a         \nd"),
            ("a /* b /* c */ d */ e", "a                   e"),
            ("x = \"a\\\"b // c\"; y", "x = \"         \"; y"),
            ("x = r#\"a\"b\"#; y", "x = r#\"   \"#; y"),
            ("x = br\"a\\\"; y", "x = br\"  \"; y"),
            (
                "x = '{'; y = '\\''; z: &'a str",
                "x = ' '; y = '  '; z: &'a str",
            ),
            ("x = '\\u{7b}'; y", "x = '      '; y"),
            ("fn r(a: u8) { r\"x\" }", "fn r(a: u8) { r\" \" }"),
            ("let for_r = 1; \"s\"", "let for_r = 1; \" \""),
            ("let r#type = '\"'; f(\"}\")", "let r#type = ' '; f(\" \")"),
        ] {
            assert_eq!(code_only(source), code, "{source:?}");
        }
        let site = "        handle\n            // .map_err(|e| Self::map_mob_refusal(call, e))\n            \
                    .map_err(|e| other(\"Self::map_mob_refusal(\", e))?;\n";
        let code = code_only(site);
        assert_eq!(code.matches("Self::map_mob_refusal(").count(), 0, "{code}");
        assert_eq!(code.matches(".map_err(").count(), 1, "{code}");
        assert_eq!(code.lines().count(), site.lines().count());
    }

    /// Every site at which an agent mob tool answers a refusal of a mob
    /// asks the mapper. A source guard, by site: the code of each tool's
    /// function is read from this file (comments and literals blanked,
    /// [`code_only`]) and must hold its calls of the mapper, and the mob's
    /// own text (`map_mob_error`) only where the refusal is of no hosted
    /// mob or is the answer for a name the mob does not hold. A site that
    /// passes the mob's refusal on as its own text fails the line named
    /// for it. Every tool function is in the table or is exempt with its
    /// reason, and the table pins how many error paths (`.map_err(`) each
    /// listed function has: a new one is recorded here, beside the line
    /// that says who answers it. What a helper is handed at a site is not
    /// read here but for the lines that spell their arguments; the helpers
    /// themselves have a row that runs them.
    #[test]
    fn every_agent_mob_tool_site_asks_the_mapper() {
        let source = code_only(include_str!("agent_tools.rs"));
        // The two patterns below are spelled so that this line holds neither
        // the test attribute's text nor a lone brace: the workspace's tool
        // schema literal gate (meerkat-tools, `rct_manual_schema_literals`)
        // finds a test module by that text and by the braces of each line,
        // and would take the rest of this module for production code.
        let product = source
            .split(concat!("\n#[cfg(", "test)]\n#[allow("))
            .next()
            .expect("the part before the tests");
        let body = |name: &str| {
            let start = product
                .find(&format!("fn {name}("))
                .unwrap_or_else(|| panic!("fn {name} is in the file"));
            let rest = &product[start..];
            let end = rest.find("\n    \u{7d}\n").expect("the function ends");
            &rest[..end]
        };
        // function, needle, times it occurs in the function's code
        let sites: &[(&str, &str, usize)] = &[
            (
                "ensure_owned_member_authority",
                "Self::map_admission_refusal(",
                1,
            ),
            ("ensure_owned_member_authority", ".map_err(", 2),
            ("current_mob_admission", "Self::map_admission_refusal(", 1),
            ("current_mob_admission", ".map_err(", 1),
            (
                "ensure_spawn_member_scope",
                "Self::map_admission_refusal(",
                1,
            ),
            ("ensure_spawn_member_scope", ".map_err(", 2),
            (
                "map_bounded_member_run_error",
                "Self::map_mob_refusal(call, handle, named, error)",
                1,
            ),
            (
                "map_bounded_member_run_error",
                "Self::map_mob_failure_text(",
                1,
            ),
            // Before the session's implicit mob exists.
            ("dispatch_delegate", "Self::map_lookup_refusal(", 1),
            ("dispatch_delegate", "Self::map_unnamed_mob_refusal(", 1),
            ("dispatch_delegate", "Self::map_mob_error(", 1),
            ("dispatch_delegate", "Self::with_delegate_ids(", 1),
            ("dispatch_delegate", ".map_err(", 6),
            // In the implicit mob, and the answers of a run with no result.
            ("delegate_in_mob", "Self::map_lookup_refusal(", 1),
            ("delegate_in_mob", "Self::map_mob_refusal(", 1),
            ("delegate_in_mob", "Self::map_mob_error(", 0),
            ("delegate_in_mob", ".map_err(", 2),
            ("delegate_run_failure", "Self::map_mob_refusal(", 1),
            ("delegate_run_failure", "Self::mob_failure_text(", 2),
            ("delegate_run_failure", "Self::map_mob_failure_text(", 2),
            ("delegate_run_failure", "Self::map_mob_error(", 0),
            ("delegate_run_failure", ".map_err(", 0),
            (
                "delegate_helper_ended",
                "if !handle.has_member_tool_audience()",
                1,
            ),
            ("dispatch_mob_create", "self.map_create_refusal(", 1),
            ("dispatch_mob_create", "Self::map_mob_error(", 0),
            ("dispatch_mob_create", ".map_err(", 4),
            ("map_create_refusal", "Self::map_lookup_refusal(", 2),
            ("map_create_refusal", "Self::map_unnamed_mob_refusal(", 1),
            ("map_create_refusal", "Self::map_mob_error(", 1),
            ("dispatch_mob_spawn_member", "Self::map_mob_refusal(", 2),
            ("dispatch_mob_spawn_member", "Self::map_mob_error(", 0),
            ("dispatch_mob_spawn_member", ".map_err(", 5),
            ("dispatch_fork_off", "Self::map_seat_lookup_error(", 1),
            ("dispatch_fork_off", "Self::map_mob_refusal(", 1),
            (
                "dispatch_fork_off",
                "Self::map_bounded_member_run_error(",
                1,
            ),
            // The two live deliveries of a fork's outcome, each with the
            // audience of the forker's own mob.
            ("dispatch_fork_off", ".for_agent(", 2),
            (
                "dispatch_fork_off",
                "let guarded = owner.has_member_tool_audience();",
                1,
            ),
            ("dispatch_fork_off", ".for_agent(&mob_id, guarded)", 1),
            (
                "dispatch_fork_off",
                ".for_agent(&mob_id, audit_handle.has_member_tool_audience())",
                1,
            ),
            ("dispatch_fork_off", "Self::map_mob_error(", 0),
            ("dispatch_fork_off", ".map_err(", 7),
            (
                "dispatch_council",
                "guarded |= source.has_member_tool_audience();",
                1,
            ),
            ("dispatch_council", "Self::map_mob_refusal(", 1),
            (
                "dispatch_council",
                "Self::map_council_error(call, guarded, error)",
                1,
            ),
            (
                "dispatch_council",
                "Self::council_failure_text(TOOL_COUNCIL, guarded, &error)",
                1,
            ),
            // The answer for a participant the audience hides, in the form
            // of a name the mob does not hold.
            ("dispatch_council", "Self::map_mob_error(", 1),
            ("dispatch_council", ".map_err(", 5),
            (
                "dispatch_conclude_objective",
                "Self::map_seat_lookup_error(",
                1,
            ),
            ("dispatch_conclude_objective", "Self::map_mob_refusal(", 1),
            (
                "dispatch_conclude_objective",
                "crate::mob_refusal_for_agent(call.name, &mob_id, true, &[&identity], error)",
                1,
            ),
            ("dispatch_conclude_objective", "Self::map_mob_error(", 0),
            ("dispatch_conclude_objective", ".map_err(", 2),
            ("dispatch_mob_retire_member", "Self::map_mob_refusal(", 1),
            ("dispatch_mob_retire_member", "Self::map_mob_error(", 0),
            ("dispatch_mob_retire_member", ".map_err(", 2),
            ("dispatch_mob_check_member", "Self::map_mob_refusal(", 1),
            ("dispatch_mob_check_member", "Self::map_mob_error(", 0),
            ("dispatch_mob_check_member", ".map_err(", 3),
            ("dispatch_mob_member_inbox", "Self::map_mob_refusal(", 1),
            ("dispatch_mob_member_inbox", "Self::map_mob_error(", 0),
            // The third is the tool's own refusal to write a read with a
            // part in a state this build does not name: its own fixed text,
            // no refusal of a mob, so it asks no mapper.
            ("dispatch_mob_member_inbox", ".map_err(", 3),
            (
                "dispatch_mob_member_input_cause",
                "Self::map_mob_refusal(",
                1,
            ),
            ("dispatch_mob_member_input_cause", "Self::map_mob_error(", 0),
            // Beside the mob's refusal: the arguments, the `input_id` that
            // is missing or is no input id, and the tool's own refusal to
            // write a read in a state this build does not name. None is a
            // refusal of a mob.
            ("dispatch_mob_member_input_cause", ".map_err(", 4),
            // Its admission answers every refusal; the three reads after it
            // cannot be refused.
            ("dispatch_mob_member_load", "Self::map_mob_error(", 0),
            ("dispatch_mob_member_load", ".map_err(", 1),
            ("dispatch_mob_list_members", "Self::map_mob_refusal(", 2),
            ("dispatch_mob_list_members", "Self::map_mob_error(", 0),
            ("dispatch_mob_list_members", ".map_err(", 4),
            (
                "dispatch_mob_list",
                "crate::wire_mob_lifecycle_failure_for_agent(",
                1,
            ),
            // The state's own read of the mobs it manages: no hosted mob
            // answers it.
            ("dispatch_mob_list", "Self::map_mob_error(", 1),
            ("dispatch_mob_list", ".map_err(", 1),
            ("dispatch_mob_wire", "Self::map_mob_refusal(", 1),
            ("dispatch_mob_wire", "Self::map_mob_error(", 0),
            ("dispatch_mob_wire", ".map_err(", 2),
            ("dispatch_mob_unwire", "Self::map_mob_refusal(", 1),
            ("dispatch_mob_unwire", "Self::map_mob_error(", 0),
            ("dispatch_mob_unwire", ".map_err(", 2),
        ];
        // Tool functions with no line above, each with the reason.
        let exempt: &[(&str, &str)] = &[
            (
                "dispatch_mob_destroy",
                "a destroy's refusals are answered by the destroy's own decision",
            ),
            (
                "dispatch_mob_profile_create",
                "acts on the realm's profile store, on no mob",
            ),
            (
                "dispatch_mob_profile_get",
                "acts on the realm's profile store, on no mob",
            ),
            (
                "dispatch_mob_profile_list",
                "acts on the realm's profile store, on no mob",
            ),
            (
                "dispatch_mob_profile_update",
                "acts on the realm's profile store, on no mob",
            ),
            (
                "dispatch_mob_profile_delete",
                "acts on the realm's profile store, on no mob",
            ),
            (
                "dispatch_mob_profile_list_sources",
                "reads the caller's own profile sources, on no mob",
            ),
            (
                "dispatch_with_context_stack_bounded",
                "hands a call to its tool's function",
            ),
            (
                "dispatch_with_context",
                "hands a call to its tool's function",
            ),
            (
                "dispatch_resolved_with_context",
                "hands a call to its tool's function",
            ),
        ];
        let mut wrong = Vec::new();
        for (name, needle, times) in sites {
            let found = body(name).matches(needle).count();
            if found != *times {
                wrong.push(format!(
                    "{name}: `{needle}` occurs {found} times, the site needs {times}"
                ));
            }
        }
        // The census: every tool function is listed with its error paths
        // or is exempt, and never both.
        let mut census = Vec::new();
        for (at, _) in product.match_indices("async fn dispatch_") {
            let name: String = product[at + "async fn ".len()..]
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            census.push(name);
        }
        assert!(
            !census.is_empty(),
            "the tool functions are read from the file"
        );
        for name in &census {
            let listed = sites
                .iter()
                .any(|(function, needle, _)| *function == name.as_str() && *needle == ".map_err(");
            let exempted = exempt
                .iter()
                .any(|(function, _)| *function == name.as_str());
            if listed == exempted {
                wrong.push(format!(
                    "{name}: a tool function is in the table with its `.map_err(` count or \
                     exempt with its reason, and not both (listed: {listed}, exempt: {exempted})"
                ));
            }
        }
        for (name, reason) in exempt {
            if !census.iter().any(|function| function.as_str() == *name) {
                wrong.push(format!("{name}: exempt ({reason}) and not in the file"));
            }
        }
        // Every tool's call is handed to a function of the census: each
        // arm of the dispatcher but its last hands the call on, and to
        // nothing else.
        let router = body("dispatch_with_context_stack_bounded");
        let handed = router.matches("self.").count();
        for (at, _) in router.match_indices("self.") {
            let callee: String = router[at + "self.".len()..]
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            let known = callee
                .strip_suffix("_boxed")
                .is_some_and(|name| census.iter().any(|function| function.as_str() == name));
            if !known {
                wrong.push(format!(
                    "{callee}: the dispatcher hands a tool's call to it, and it is no tool \
                     function of the census"
                ));
            }
        }
        let arms = router.matches("=>").count();
        if arms != handed + 1 {
            wrong.push(format!(
                "the dispatcher has {arms} arms and hands {handed} calls on: an arm other than \
                 the last answers a tool without a function of the census"
            ));
        }
        // A fork's outcome delivered after a restart goes through the same
        // cut, at the re-link's one delivery point.
        let relinked = code_only(include_str!("fork_relink.rs"))
            .matches("completion.for_agent(child_mob, handle.has_member_tool_audience())")
            .count();
        if relinked != 1 {
            wrong.push(format!(
                "fork_relink deliver: the outcome is cut for the forker's agent {relinked} times, \
                 the site needs 1"
            ));
        }
        assert!(
            wrong.is_empty(),
            "a site no longer asks the mapper as recorded here:\n{}",
            wrong.join("\n")
        );
    }

    /// The helpers through which a tool answers a mob's refusal, the
    /// refusal of an admission, a failure text and the error of a bounded
    /// run read the audience of the mob they are handed: a free text
    /// reaches the agent from a mob with no member tool audience and is
    /// the fixed text from a mob that has one.
    #[tokio::test]
    async fn the_helpers_that_answer_a_mobs_refusal_read_the_audience_of_the_mob_they_are_handed() {
        const FREE_TEXT: &str = "archive refused while member kept-peer held the store";
        let state = MobMcpState::new_in_memory();
        let guarded = host_mob_with_kept_members(&state, "helpers-guarded", &[]).await;
        let open = meerkat_mob::MobBuilder::new(
            sample_definition("helpers-open"),
            meerkat_mob::MobStorage::in_memory(),
        )
        .with_session_service(state.session_service())
        .allow_ephemeral_sessions(true)
        .create()
        .await
        .expect("create the mob with no audience");
        assert!(guarded.has_member_tool_audience());
        assert!(!open.has_member_tool_audience());

        let raw = serde_json::value::RawValue::from_string("{}".to_string()).expect("raw args");
        let call = ToolCallView {
            id: "test-1",
            name: "mob_retire_member",
            args: &raw,
        };
        let refusal = || MobError::Internal(FREE_TEXT.to_string());
        let answers = |handle: &MobHandle| {
            [
                (
                    "a mob's refusal",
                    AgentMobToolSurface::map_mob_refusal(call, handle, &[], refusal()),
                ),
                (
                    "an admission's refusal",
                    AgentMobToolSurface::map_admission_refusal(
                        call.name,
                        "member",
                        handle,
                        refusal(),
                    ),
                ),
                (
                    "a failure text",
                    AgentMobToolSurface::map_mob_failure_text(
                        call.name,
                        handle,
                        format!("tool '{}' failed: {FREE_TEXT}", call.name),
                    ),
                ),
                (
                    "a bounded run refused at its admission",
                    AgentMobToolSurface::map_bounded_member_run_error(
                        call,
                        handle,
                        &[],
                        meerkat_mob::BoundedMemberRunError::Admission(refusal()),
                    ),
                ),
                (
                    "a bounded run that failed after it started",
                    AgentMobToolSurface::map_bounded_member_run_error(
                        call,
                        handle,
                        &[],
                        meerkat_mob::BoundedMemberRunError::CleanupDebt {
                            operation: Box::new(meerkat_mob::BoundedMemberRunError::Admission(
                                refusal(),
                            )),
                            retirement_error: refusal(),
                        },
                    ),
                ),
            ]
        };
        let mut wrong = Vec::new();
        for (what, answer) in answers(&open) {
            let text = answer.to_string();
            if !text.contains(FREE_TEXT) {
                wrong.push(format!(
                    "{what}, from a mob with no audience, is answered whole: {text}"
                ));
            }
        }
        for (what, answer) in answers(&guarded) {
            let text = format!("{answer} | {answer:?} | {}", answer.to_error_payload());
            if !text.contains(crate::MOB_REFUSED) || text.contains("kept-peer") {
                wrong.push(format!(
                    "{what}, from a mob with an audience, is the fixed text: {text}"
                ));
            }
        }
        assert!(
            wrong.is_empty(),
            "a helper does not read the audience of the mob it is handed:\n{}",
            wrong.join("\n")
        );
    }

    /// The refusal of a read that looks for the session's own seat across
    /// the state's mobs is answered whole only when its type says that it
    /// names nothing: it can come from a mob the caller has nothing to do
    /// with. A council's failure is answered whole unless a source mob of
    /// its participants has a member tool audience.
    #[test]
    fn a_seat_lookup_refusal_and_a_guarded_councils_failure_are_fixed_texts() {
        let raw = serde_json::value::RawValue::from_string("{}".to_string()).expect("raw args");
        let call = |name: &'static str| ToolCallView {
            id: "test-1",
            name,
            args: &raw,
        };

        let typed = AgentMobToolSurface::map_seat_lookup_error(
            call("fork_off"),
            MobError::ActorCommandChannelClosed,
        );
        assert!(
            typed
                .to_string()
                .contains(&MobError::ActorCommandChannelClosed.to_string()),
            "{typed}"
        );
        for elsewhere in [
            MobError::Internal("restore of member other-worker failed".into()),
            MobError::MobNotFound(MobId::from("another-mob")),
            MobError::MemberNotFound(AgentIdentity::from("other-worker")),
        ] {
            let answered = AgentMobToolSurface::map_seat_lookup_error(call("fork_off"), elsewhere);
            let text = format!(
                "{answered} | {answered:?} | {}",
                answered.to_error_payload()
            );
            assert!(
                text.contains("the session's seat could not be looked up")
                    && !text.contains("other-worker")
                    && !text.contains("another-mob")
                    && answered.structured_data().is_none(),
                "{text}"
            );
        }

        let failure = || TemporaryCouncilError::InvalidRequest {
            detail: "participant other-worker is not seated".to_string(),
        };
        let whole = AgentMobToolSurface::map_council_error(call("council"), false, failure());
        assert!(whole.to_string().contains("other-worker"), "{whole}");
        let cut = AgentMobToolSurface::map_council_error(call("council"), true, failure());
        assert!(
            cut.to_string().contains(crate::MOB_REFUSED)
                && !cut.to_string().contains("other-worker"),
            "{cut}"
        );
    }

    fn canonical_agent_wire_peer_arg() -> WirePeerArg {
        serde_json::from_value(serde_json::json!({
            "external_binding": {
                "name": "external-worker",
                "address": "inproc://external-worker",
                "identity": {
                    "kind": "ed25519_public_key",
                    "public_key": ED25519_PUBLIC_KEY_7
                }
            }
        }))
        .expect("canonical agent external peer target should deserialize")
    }

    #[test]
    fn agent_mcp_wire_accepts_typed_external_binding_request() {
        let target = wire_peer_target_from_args(canonical_agent_wire_peer_arg());

        let meerkat_mob::PeerTarget::ExternalBinding(binding) = target else {
            panic!("canonical agent external peer should remain a mob-resolved external binding");
        };
        assert_eq!(binding.name, "external-worker");
        assert_eq!(binding.address, "inproc://external-worker");
    }

    #[test]
    fn agent_mcp_wire_rejects_external_peer_raw_peer_id_shape() {
        let err = serde_json::from_value::<WirePeerArg>(serde_json::json!({
            "external": {
                "name": "external-worker",
                "peer_id": meerkat_core::comms::PeerId::from_ed25519_pubkey(&[7u8; 32]).to_string(),
                "address": "inproc://external-worker",
                "pubkey": vec![7u8; 32]
            }
        }))
        .expect_err("agent MCP raw peer_id/pubkey external peer shape must be rejected");

        let msg = err.to_string();
        assert!(
            msg.contains("external")
                || msg.contains("external_binding")
                || msg.contains("did not match"),
            "unexpected error: {msg}"
        );
    }

    #[test]
    fn agent_mcp_wire_rejects_external_peer_missing_pubkey_material() {
        let err = serde_json::from_value::<WirePeerArg>(serde_json::json!({
            "external_binding": {
                "name": "external-worker",
                "address": "inproc://external-worker",
                "identity": {
                    "kind": "ed25519_public_key"
                }
            }
        }))
        .expect_err("agent MCP external peer identity must not default missing pubkey material");

        let msg = err.to_string();
        assert!(
            msg.contains("public_key") || msg.contains("identity") || msg.contains("did not match"),
            "unexpected error: {msg}"
        );
    }

    #[test]
    fn agent_mcp_wire_rejects_ambiguous_peer_target_shape() {
        let err = serde_json::from_value::<WirePeerArg>(serde_json::json!({
            "local": "worker-a",
            "external_binding": {
                "name": "external-worker",
                "address": "inproc://external-worker",
                "identity": {
                    "kind": "ed25519_public_key",
                    "public_key": ED25519_PUBLIC_KEY_7
                }
            }
        }))
        .expect_err("agent MCP wire peer target must not accept multiple target shapes");

        let msg = err.to_string();
        assert!(
            msg.contains("did not match")
                || msg.contains("unknown field")
                || msg.contains("external_binding"),
            "unexpected error: {msg}"
        );
    }

    #[test]
    fn agent_mcp_unwire_accepts_external_peer_name_handle() {
        let target = unwire_peer_target_from_args(
            serde_json::from_value::<UnwirePeerArg>(serde_json::json!({
                "external": { "name": "external-worker" }
            }))
            .expect("external handle should deserialize"),
        )
        .expect("external handle should convert");

        let meerkat_mob::PeerTarget::ExternalName(peer_name) = target else {
            panic!("unwire external should use the external peer handle");
        };
        assert_eq!(peer_name.as_str(), "external-worker");
    }

    #[test]
    fn agent_mcp_unwire_rejects_ambiguous_peer_target_shape() {
        let err = serde_json::from_value::<UnwirePeerArg>(serde_json::json!({
            "local": "worker-a",
            "external": { "name": "external-worker" }
        }))
        .expect_err("agent MCP unwire peer target must not accept multiple target shapes");

        let msg = err.to_string();
        assert!(
            msg.contains("did not match") || msg.contains("unknown field"),
            "unexpected error: {msg}"
        );
    }

    #[test]
    fn agent_mcp_wire_schema_uses_external_binding_without_raw_peer_atoms() {
        let tools = build_tool_defs();
        let schema = tools
            .iter()
            .find(|tool| tool.name == TOOL_MOB_WIRE)
            .map(|tool| &tool.input_schema)
            .expect("wire tool schema present");
        let schema_text = serde_json::to_string(schema).expect("schema should encode");

        assert!(schema_text.contains("external_binding"));
        assert!(
            !schema_text.contains("\"peer_id\"") && !schema_text.contains("\"pubkey\""),
            "wire schema must not expose raw comms identity atoms: {schema_text}"
        );
    }

    #[derive(Default)]
    struct TestCommsRegistry {
        runtimes: tokio::sync::RwLock<HashMap<String, Arc<TestCommsRuntime>>>,
    }

    struct TestInjector;

    impl meerkat_core::EventInjector for TestInjector {
        fn inject(
            &self,
            _body: ContentInput,
            _source: PlainEventSource,
            _handling_mode: HandlingMode,
            _render_metadata: Option<RenderMetadata>,
        ) -> Result<(), EventInjectorError> {
            Ok(())
        }
    }

    impl SubscribableInjector for TestInjector {
        fn inject_with_delivery_identity(
            &self,
            _input_identity: meerkat_core::service::StartTurnInputIdentity,
            _objective_id: Option<meerkat_core::interaction::ObjectiveId>,
            _content: ContentInput,
            _source: PlainEventSource,
            _handling_mode: HandlingMode,
            _render_metadata: Option<RenderMetadata>,
        ) -> Result<(), EventInjectorError> {
            Err(EventInjectorError::Closed)
        }

        fn inject_with_subscription(
            &self,
            body: ContentInput,
            source: PlainEventSource,
            handling_mode: HandlingMode,
            render_metadata: Option<RenderMetadata>,
        ) -> Result<InteractionSubscription, EventInjectorError> {
            self.inject(body, source, handling_mode, render_metadata)?;
            let (tx, rx) = tokio::sync::mpsc::channel(1);
            let interaction_id = InteractionId(uuid::Uuid::new_v4());
            let interaction_id_for_task = interaction_id;
            tokio::spawn(async move {
                let _ = tx
                    .send(AgentEvent::InteractionComplete {
                        interaction_id: interaction_id_for_task,
                        result: "ok".to_string(),
                        structured_output: None,
                    })
                    .await;
            });
            Ok(InteractionSubscription {
                id: interaction_id,
                events: rx,
            })
        }

        fn inject_with_interaction_id(
            &self,
            _interaction_id: InteractionId,
            body: ContentInput,
            source: PlainEventSource,
            handling_mode: HandlingMode,
            render_metadata: Option<RenderMetadata>,
        ) -> Result<(), EventInjectorError> {
            self.inject(body, source, handling_mode, render_metadata)
        }
    }

    impl TestCommsRegistry {
        async fn insert(&self, runtime: Arc<TestCommsRuntime>) {
            self.runtimes
                .write()
                .await
                .insert(runtime.peer_id.as_str(), runtime);
        }

        async fn get(&self, peer_id: &str) -> Option<Arc<TestCommsRuntime>> {
            self.runtimes.read().await.get(peer_id).cloned()
        }
    }

    struct TestCommsRuntime {
        name: String,
        peer_id: PeerId,
        public_key_bytes: [u8; 32],
        trusted: tokio::sync::RwLock<HashMap<String, TrustedPeerDescriptor>>,
        mob_machine_trust_owner: std::sync::RwLock<Option<Arc<dyn std::any::Any + Send + Sync>>>,
        inbox: tokio::sync::RwLock<Vec<InboxInteraction>>,
        notify: Arc<tokio::sync::Notify>,
        registry: Arc<TestCommsRegistry>,
    }

    impl TestCommsRuntime {
        async fn new(name: &str, registry: Arc<TestCommsRegistry>) -> Arc<Self> {
            // SHA-256 of the name: deterministic and collision-resistant (a
            // byte fold collided for sibling names).
            let public_key_bytes: [u8; 32] = {
                use sha2::Digest as _;
                sha2::Sha256::digest(name.as_bytes()).into()
            };
            let peer_id = PeerId::from_ed25519_pubkey(&public_key_bytes);
            let runtime = Arc::new(Self {
                name: name.into(),
                peer_id,
                public_key_bytes,
                trusted: tokio::sync::RwLock::new(HashMap::new()),
                mob_machine_trust_owner: std::sync::RwLock::new(None),
                inbox: tokio::sync::RwLock::new(Vec::new()),
                notify: Arc::new(tokio::sync::Notify::new()),
                registry,
            });
            runtime.registry.insert(runtime.clone()).await;
            runtime
        }

        fn validate_mob_trust_authority_owner(
            &self,
            authority: &meerkat_core::comms::CommsTrustMutationAuthority,
        ) -> Result<(), SendError> {
            if !authority.is_mob_machine_source() {
                return Ok(());
            }
            let expected = self
                .mob_machine_trust_owner
                .read()
                .expect("poisoned mob_machine_trust_owner lock in test comms runtime");
            authority
                .validate_raw_source_owner_token(expected.as_ref())
                .map_err(SendError::Validation)
        }
    }

    #[async_trait]
    impl CoreCommsRuntime for TestCommsRuntime {
        fn peer_id(&self) -> Option<PeerId> {
            Some(self.peer_id)
        }

        fn public_key(&self) -> Option<String> {
            use base64::Engine as _;

            Some(format!(
                "ed25519:{}",
                base64::engine::general_purpose::STANDARD.encode(self.public_key_bytes)
            ))
        }

        fn public_key_bytes(&self) -> Option<[u8; 32]> {
            Some(self.public_key_bytes)
        }

        fn comms_name(&self) -> Option<String> {
            Some(self.name.clone())
        }

        fn advertised_address(&self) -> Option<String> {
            Some(format!("inproc://{}", self.name))
        }

        async fn apply_trust_mutation(
            &self,
            mutation: CommsTrustMutation,
        ) -> Result<CommsTrustMutationResult, SendError> {
            match mutation {
                CommsTrustMutation::AddTrustedPeer { peer, authority } => {
                    self.validate_mob_trust_authority_owner(&authority)?;
                    authority
                        .validate_public_add(self.peer_id(), &peer)
                        .map_err(SendError::Validation)?;
                    TrustedPeerDescriptor::validate_pubkey_for_peer_id(peer.peer_id, &peer.pubkey)
                        .map_err(SendError::Validation)?;
                    let created = self
                        .trusted
                        .write()
                        .await
                        .insert(peer.peer_id.as_str().to_string(), peer)
                        .is_none();
                    Ok(CommsTrustMutationResult::Added { created })
                }
                CommsTrustMutation::RemoveTrustedPeer { peer_id, authority } => {
                    self.validate_mob_trust_authority_owner(&authority)?;
                    let parsed_peer_id = PeerId::parse(&peer_id)
                        .map_err(|err| SendError::Validation(err.to_string()))?;
                    authority
                        .validate_public_remove(self.peer_id(), parsed_peer_id)
                        .map_err(SendError::Validation)?;
                    let removed = self.trusted.write().await.remove(&peer_id).is_some();
                    Ok(CommsTrustMutationResult::Removed { removed })
                }
                CommsTrustMutation::AddPrivateTrustedPeer { peer, authority } => {
                    self.validate_mob_trust_authority_owner(&authority)?;
                    authority
                        .validate_private_add(self.peer_id(), &peer)
                        .map_err(SendError::Validation)?;
                    TrustedPeerDescriptor::validate_pubkey_for_peer_id(peer.peer_id, &peer.pubkey)
                        .map_err(SendError::Validation)?;
                    Ok(CommsTrustMutationResult::Added { created: true })
                }
                CommsTrustMutation::RemovePrivateTrustedPeer { peer_id, authority } => {
                    self.validate_mob_trust_authority_owner(&authority)?;
                    let parsed_peer_id = PeerId::parse(&peer_id)
                        .map_err(|err| SendError::Validation(err.to_string()))?;
                    authority
                        .validate_private_remove(self.peer_id(), parsed_peer_id)
                        .map_err(SendError::Validation)?;
                    let removed = self.trusted.write().await.remove(&peer_id).is_some();
                    Ok(CommsTrustMutationResult::Removed { removed })
                }
            }
        }

        async fn install_generated_mob_trust_owner(
            &self,
            owner: Arc<dyn std::any::Any + Send + Sync>,
        ) -> Result<(), SendError> {
            let mut expected = self
                .mob_machine_trust_owner
                .write()
                .expect("poisoned mob_machine_trust_owner lock in test comms runtime");
            if let Some(existing) = expected.as_ref() {
                if Arc::ptr_eq(existing, &owner) {
                    return Ok(());
                }
                return Err(SendError::Validation(
                    "target runtime is already bound to a different generated MobMachine trust owner"
                        .to_string(),
                ));
            }
            *expected = Some(owner);
            Ok(())
        }

        async fn validate_recovered_generated_mob_trust_owner(
            &self,
            owner: Arc<dyn std::any::Any + Send + Sync>,
        ) -> Result<(), SendError> {
            let expected = self
                .mob_machine_trust_owner
                .read()
                .expect("poisoned mob_machine_trust_owner lock in test comms runtime");
            if let Some(existing) = expected.as_ref()
                && !Arc::ptr_eq(existing, &owner)
            {
                return Err(SendError::Validation(
                    "target runtime is already bound to a different generated MobMachine trust owner"
                        .to_string(),
                ));
            }
            Ok(())
        }

        async fn install_recovered_generated_mob_trust_owner(
            &self,
            owner: Arc<dyn std::any::Any + Send + Sync>,
        ) -> Result<(), SendError> {
            let mut expected = self
                .mob_machine_trust_owner
                .write()
                .expect("poisoned mob_machine_trust_owner lock in test comms runtime");
            if let Some(existing) = expected.as_ref() {
                if Arc::ptr_eq(existing, &owner) {
                    return Ok(());
                }
                return Err(SendError::Validation(
                    "target runtime is already bound to a different generated MobMachine trust owner"
                        .to_string(),
                ));
            }
            *expected = Some(owner);
            Ok(())
        }

        async fn add_private_trusted_peer(
            &self,
            peer: TrustedPeerDescriptor,
        ) -> Result<(), SendError> {
            TrustedPeerDescriptor::validate_pubkey_for_peer_id(peer.peer_id, &peer.pubkey)
                .map_err(SendError::Validation)?;
            Ok(())
        }

        async fn send(&self, cmd: CommsCommand) -> Result<SendReceipt, SendError> {
            match cmd {
                CommsCommand::PeerRequest {
                    objective_id: None,
                    to,
                    intent,
                    params,
                    blocks,
                    content_taint: _,
                    handling_mode: _,
                    stream: _,
                } => {
                    let trusted = self.trusted.read().await;
                    let peer_id = to.peer_id.as_str();
                    if !trusted.contains_key(&peer_id) {
                        return Err(SendError::PeerNotFound(to.label()));
                    }
                    drop(trusted);
                    let recipient = self
                        .registry
                        .get(&peer_id)
                        .await
                        .ok_or_else(|| SendError::PeerNotFound(to.label()))?;
                    recipient.inbox.write().await.push(InboxInteraction {
                        objective_id: None,
                        sender_taint: None,
                        id: InteractionId(uuid::Uuid::new_v4()),
                        from_route: Some(self.peer_id),
                        from: self.name.clone(),
                        content: InteractionContent::Request {
                            intent,
                            params,
                            blocks,
                        },
                        rendered_text: String::new(),
                        handling_mode: HandlingMode::Queue,
                        render_metadata: None,
                    });
                    recipient.notify.notify_waiters();
                    Ok(SendReceipt::PeerRequestSent {
                        envelope_id: uuid::Uuid::new_v4(),
                        interaction_id: InteractionId(uuid::Uuid::new_v4()),
                        stream_reserved: false,
                        delivery: meerkat_core::comms::PeerDeliveryOutcome::Queued,
                    })
                }
                unsupported => Err(SendError::Unsupported(format!(
                    "unsupported test comms command: {unsupported:?}"
                ))),
            }
        }

        async fn peers(&self) -> Vec<PeerDirectoryEntry> {
            self.trusted
                .read()
                .await
                .values()
                .filter_map(|peer| {
                    Some(PeerDirectoryEntry {
                        name: meerkat_core::comms::PeerName::new(peer.name.as_str()).ok()?,
                        peer_id: peer.peer_id.clone(),
                        address: peer.address.clone(),
                        source: PeerDirectorySource::Trusted,
                        sendable_kinds: vec![PeerSendability::PeerRequest],
                        capabilities: PeerCapabilitySet::default(),
                        meta: Default::default(),
                    })
                })
                .collect()
        }

        fn inbox_notify(&self) -> Arc<tokio::sync::Notify> {
            self.notify.clone()
        }

        async fn handoff_volatile_peer_input_candidates(
            &self,
        ) -> Result<Vec<PeerInputCandidate>, meerkat_core::CommsCapabilityError> {
            let peer_id_by_name: HashMap<String, PeerId> = self
                .trusted
                .read()
                .await
                .values()
                .map(|peer| (peer.name.as_string(), peer.peer_id))
                .collect();
            let interactions = {
                let mut inbox = self.inbox.write().await;
                std::mem::take(&mut *inbox)
            };
            Ok(interactions
                .into_iter()
                .map(|interaction| {
                    let canonical_peer_id = peer_id_by_name
                        .get(interaction.from.as_str())
                        .copied()
                        .unwrap_or_else(PeerId::new);
                    meerkat_runtime::test_peer_input_candidate_from_interaction(
                        interaction,
                        canonical_peer_id,
                    )
                })
                .collect())
        }
    }

    struct RealCommsSessionActor {
        comms: Arc<TestCommsRuntime>,
        witness: meerkat_session::LiveSessionActorWitness,
    }

    struct RealCommsSessionSvc {
        sessions: tokio::sync::RwLock<HashMap<SessionId, RealCommsSessionActor>>,
        persisted_sessions: tokio::sync::RwLock<HashMap<SessionId, meerkat_core::Session>>,
        persisted_metadata_loads: AtomicU64,
        /// Report the persistent mob contract while keeping sessions in memory
        /// without a retained metadata authority, as a CLI run host does.
        reports_persistent_sessions: std::sync::atomic::AtomicBool,
        actor_registry: meerkat_session::LiveSessionActorRegistry,
        counter: AtomicU64,
        runtime_adapter: Option<Arc<meerkat_runtime::MeerkatMachine>>,
        registry: Arc<TestCommsRegistry>,
        injector: Arc<TestInjector>,
        /// A real session service, with the directory its factory stores
        /// under, whose attestation of a standalone session this double
        /// forwards as a decorator of a session service does
        /// ([`Self::attested_standalone_session`]).
        standalone_host: std::sync::OnceLock<(
            tempfile::TempDir,
            meerkat_session::EphemeralSessionService<meerkat::FactoryAgentBuilder>,
        )>,
    }

    impl RealCommsSessionSvc {
        fn new() -> Self {
            Self::with_optional_runtime(Some(
                Arc::new(meerkat_runtime::MeerkatMachine::ephemeral()),
            ))
        }

        fn with_optional_runtime(
            runtime_adapter: Option<Arc<meerkat_runtime::MeerkatMachine>>,
        ) -> Self {
            Self {
                sessions: tokio::sync::RwLock::new(HashMap::new()),
                persisted_sessions: tokio::sync::RwLock::new(HashMap::new()),
                persisted_metadata_loads: AtomicU64::new(0),
                reports_persistent_sessions: std::sync::atomic::AtomicBool::new(false),
                actor_registry: meerkat_session::LiveSessionActorRegistry::default(),
                counter: AtomicU64::new(0),
                runtime_adapter,
                registry: Arc::new(TestCommsRegistry::default()),
                injector: Arc::new(TestInjector),
                standalone_host: std::sync::OnceLock::new(),
            }
        }

        /// A plain top-level session no hosted roster names, which this
        /// service attests: a real session service creates it fresh, so its
        /// live actor holds that service's standalone mint, and this double
        /// answers `standalone_tool_caller_actor` from that service. An id
        /// alone is no such evidence: a child spawned under its caller's
        /// own tools (a delegate's default) is refused when the caller is
        /// neither a member's session nor attested, since its tool ceiling
        /// is then not known.
        async fn attested_standalone_session(&self) -> SessionId {
            use meerkat_core::service::SessionService as _;
            let (_, host) = self.standalone_host.get_or_init(|| {
                let root = tempfile::tempdir().expect("standalone host dir");
                let factory =
                    meerkat::AgentFactory::new(root.path().join("sessions")).builtins(false);
                let mut builder =
                    meerkat::FactoryAgentBuilder::new(factory, meerkat_core::Config::default());
                builder.default_llm_client = Some(Arc::new(
                    meerkat_client::TestClient::for_provider(meerkat_core::Provider::Anthropic),
                ));
                (
                    root,
                    meerkat_session::EphemeralSessionService::new(builder, 4),
                )
            });
            let session = host
                .create_session(meerkat_core::service::CreateSessionRequest {
                    injected_context: Vec::new(),
                    model: "claude-sonnet-4-5".to_string(),
                    prompt: ContentInput::Text(String::new()),
                    system_prompt: meerkat_core::SystemPromptOverride::Inherit,
                    max_tokens: None,
                    event_tx: None,
                    initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
                    deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
                    build: None,
                    labels: None,
                })
                .await
                .expect("the standalone host creates a fresh session")
                .session_id;
            assert!(
                host.standalone_mint_actor_witness(&session).await.is_some(),
                "the standalone host attests the session it created fresh"
            );
            session
        }

        async fn real_comms(&self, session_id: &SessionId) -> Option<Arc<TestCommsRuntime>> {
            self.sessions
                .read()
                .await
                .get(session_id)
                .map(|actor| actor.comms.clone())
        }

        async fn register_external_comms(&self, name: &str) -> Arc<TestCommsRuntime> {
            TestCommsRuntime::new(name, Arc::clone(&self.registry)).await
        }

        async fn seed_persisted_session(&self, session: meerkat_core::Session) {
            self.persisted_sessions
                .write()
                .await
                .insert(session.id().clone(), session);
        }

        async fn create_session_with_actor_slot(
            &self,
            req: meerkat_core::service::CreateSessionRequest,
            actor_witness_slot: &meerkat_session::LiveSessionActorWitnessSlot,
        ) -> Result<RunResult, SessionError> {
            let sid = req
                .build
                .as_ref()
                .and_then(|build| build.resume_session.as_ref())
                .map(|session| session.id().clone())
                .unwrap_or_default();
            let n = self.counter.fetch_add(1, Ordering::Relaxed);
            let name = req
                .build
                .as_ref()
                .and_then(|build| build.comms_name.clone())
                .unwrap_or_else(|| format!("real-comms-session-{n}"));
            let actor_materialization_permit =
                crate::begin_live_actor_materialization(req.build.as_ref().and_then(|build| {
                    match &build.runtime_build_mode {
                        meerkat_core::RuntimeBuildMode::SessionOwned(bindings) => Some(bindings),
                        meerkat_core::RuntimeBuildMode::StandaloneEphemeral => None,
                    }
                }))?;
            let comms = TestCommsRuntime::new(&name, Arc::clone(&self.registry)).await;
            let actor_witness = {
                let mut sessions = self.sessions.write().await;
                if sessions.contains_key(&sid) {
                    return Err(SessionError::Agent(
                        meerkat_core::error::AgentError::InternalError(format!(
                            "live session actor is already registered: {sid}"
                        )),
                    ));
                }
                let witness = crate::register_live_actor(
                    &self.actor_registry,
                    actor_witness_slot,
                    sid.clone(),
                )?;
                sessions.insert(
                    sid.clone(),
                    RealCommsSessionActor {
                        comms,
                        witness: witness.clone(),
                    },
                );
                witness
            };
            crate::commit_live_actor_materialization_or_discard(
                self,
                actor_materialization_permit,
                &actor_witness,
            )
            .await?;
            Ok(RunResult {
                reasoning_effort: None,
                text: "ok".to_string(),
                session_id: sid,
                usage: Usage::default(),
                turns: 1,
                tool_calls: 0,
                terminal_cause_kind: None,
                structured_output: None,
                extraction_error: None,
                schema_warnings: None,
                skill_diagnostics: None,
                run_usage: None,
                request_usage: Vec::new(),
            })
        }
    }

    #[async_trait]
    impl SessionService for RealCommsSessionSvc {
        async fn create_session(
            &self,
            req: meerkat_core::service::CreateSessionRequest,
        ) -> Result<RunResult, SessionError> {
            let actor_witness_slot = meerkat_session::LiveSessionActorWitnessSlot::default();
            self.create_session_with_actor_slot(req, &actor_witness_slot)
                .await
        }

        async fn start_turn(
            &self,
            id: &SessionId,
            _req: StartTurnRequest,
        ) -> Result<RunResult, SessionError> {
            if !self.sessions.read().await.contains_key(id) {
                return Err(SessionError::NotFound { id: id.clone() });
            }
            Ok(RunResult {
                reasoning_effort: None,
                text: "ok".to_string(),
                session_id: id.clone(),
                usage: Usage::default(),
                turns: 1,
                tool_calls: 0,
                terminal_cause_kind: None,
                structured_output: None,
                extraction_error: None,
                schema_warnings: None,
                skill_diagnostics: None,
                run_usage: None,
                request_usage: Vec::new(),
            })
        }

        async fn interrupt(&self, id: &SessionId) -> Result<(), SessionError> {
            if !self.sessions.read().await.contains_key(id) {
                return Err(SessionError::NotFound { id: id.clone() });
            }
            Ok(())
        }

        async fn read(&self, id: &SessionId) -> Result<SessionView, SessionError> {
            if !self.sessions.read().await.contains_key(id) {
                return Err(SessionError::NotFound { id: id.clone() });
            }
            Ok(SessionView {
                state: SessionInfo {
                    session_id: id.clone(),
                    created_at: SystemTime::now(),
                    updated_at: SystemTime::now(),
                    message_count: 0,
                    is_active: true,
                    model: "claude-sonnet-4-5".to_string(),
                    provider: Provider::Anthropic,
                    last_assistant_text: None,
                    labels: Default::default(),
                },
                billing: SessionUsage {
                    total_tokens: 0,
                    usage: Usage::default(),
                },
            })
        }

        async fn list(&self, _query: SessionQuery) -> Result<Vec<SessionSummary>, SessionError> {
            Ok(Vec::new())
        }

        async fn archive(&self, id: &SessionId) -> Result<(), SessionError> {
            let removed = {
                let mut sessions = self.sessions.write().await;
                let had_live_actor = sessions.contains_key(id);
                let removed_registry_actor = self.actor_registry.remove_current(id);
                if had_live_actor && !removed_registry_actor {
                    return Err(SessionError::Agent(
                        meerkat_core::error::AgentError::InternalError(format!(
                            "live actor registry omitted current session {id} during archive"
                        )),
                    ));
                }
                sessions.remove(id).is_some()
            };
            if removed {
                Ok(())
            } else {
                Err(SessionError::NotFound { id: id.clone() })
            }
        }
    }

    #[async_trait]
    impl SessionServiceCommsExt for RealCommsSessionSvc {
        async fn comms_runtime(&self, session_id: &SessionId) -> Option<Arc<dyn CoreCommsRuntime>> {
            self.sessions
                .read()
                .await
                .get(session_id)
                .map(|actor| actor.comms.clone() as Arc<dyn CoreCommsRuntime>)
        }

        async fn event_injector(
            &self,
            _session_id: &SessionId,
        ) -> Option<Arc<dyn meerkat_core::EventInjector>> {
            Some(self.injector.clone() as Arc<dyn meerkat_core::EventInjector>)
        }

        async fn interaction_event_injector(
            &self,
            _session_id: &SessionId,
        ) -> Option<Arc<dyn meerkat_core::event_injector::SubscribableInjector>> {
            Some(self.injector.clone() as Arc<dyn SubscribableInjector>)
        }
    }

    #[async_trait]
    impl SessionServiceControlExt for RealCommsSessionSvc {
        async fn append_system_context(
            &self,
            id: &SessionId,
            _req: AppendSystemContextRequest,
        ) -> Result<AppendSystemContextResult, SessionControlError> {
            if !self.sessions.read().await.contains_key(id) {
                return Err(SessionError::NotFound { id: id.clone() }.into());
            }
            Ok(AppendSystemContextResult {
                status: AppendSystemContextStatus::Applied,
            })
        }
    }

    #[async_trait]
    impl SessionServiceHistoryExt for RealCommsSessionSvc {
        async fn read_history(
            &self,
            id: &SessionId,
            query: SessionHistoryQuery,
        ) -> Result<SessionHistoryPage, SessionError> {
            if !self.sessions.read().await.contains_key(id) {
                return Err(SessionError::NotFound { id: id.clone() });
            }
            Ok(SessionHistoryPage::from_messages(id.clone(), &[], query))
        }
    }

    #[async_trait]
    impl meerkat_mob::MobSessionService for RealCommsSessionSvc {
        fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot {
            meerkat_core::SessionCommsIdentityRoot::NotKept
        }

        async fn subscribe_session_activity(
            &self,
            _session_id: &meerkat_core::SessionId,
        ) -> Result<meerkat_mob::MemberSessionActivity, meerkat_core::service::SessionError>
        {
            // This fixture's sessions never report an active turn.
            Ok(meerkat_mob::MemberSessionActivity::inactive())
        }

        async fn observe_member_status_view(
            &self,
            session_id: &SessionId,
        ) -> Result<meerkat_mob::MemberStatusSessionView, SessionError> {
            meerkat_mob::observe_member_status_view_via_read(self, session_id).await
        }

        async fn observe_live_durable_source(
            &self,
            session_id: &SessionId,
        ) -> Result<meerkat_mob::LiveDurableSourceObservation, SessionError> {
            meerkat_mob::observe_live_durable_source_via_projection_visibility(self, session_id)
                .await
        }

        async fn fork_persisted_session_at_turn_boundary(
            &self,
            _source_session_id: &meerkat_core::SessionId,
            _message_count: Option<usize>,
            _tool_access_policy: Option<meerkat_core::ops::ToolAccessPolicy>,
            _target: meerkat_core::DurableSessionForkTarget,
            _bound: std::time::Duration,
        ) -> Result<meerkat_core::DurableForkAtTurnBoundary, meerkat_core::service::SessionError>
        {
            Err(meerkat_core::service::SessionError::Unsupported(
                "real-comms test service has no durable fork authority".to_string(),
            ))
        }

        async fn commit_live_delegation_final_transcript(
            &self,
            _machine: &meerkat_runtime::MeerkatMachine,
            _session_id: &SessionId,
            _provisional: meerkat_core::ProvisionalLiveHandoff,
            _final_event: meerkat_core::RealtimeTranscriptEvent,
        ) -> Result<meerkat_core::FinalLiveUserTranscriptCommitEvidence, SessionError> {
            Err(SessionError::Unsupported(
                "real-comms test service does not support live delegation canonical projection"
                    .into(),
            ))
        }

        async fn commit_live_delegation_final_transcript_at_turn_boundary(
            &self,
            _machine: &meerkat_runtime::MeerkatMachine,
            _session_id: &SessionId,
            _provisional: meerkat_core::ProvisionalLiveHandoff,
            _final_event: meerkat_core::RealtimeTranscriptEvent,
            _bound: std::time::Duration,
        ) -> Result<meerkat_core::LiveFinalTranscriptCommitAtTurnBoundary, SessionError> {
            Err(SessionError::Unsupported(
                "real-comms test service does not support live delegation canonical projection"
                    .into(),
            ))
        }

        async fn materialize_session_resume_verdict(
            &self,
            session_id: &SessionId,
        ) -> Result<meerkat_mob::SessionResumeVerdict, SessionError> {
            meerkat_mob::materialize_nonpersistent_session_resume_verdict(self, session_id).await
        }

        async fn observe_session_resume_authority(
            &self,
            _session_id: &SessionId,
        ) -> Result<meerkat_mob::SessionResumeAuthority, SessionError> {
            // This process-local test map has no RuntimeStore authority.
            Ok(meerkat_mob::SessionResumeAuthority::default())
        }

        async fn acknowledge_committed_runtime_session_boundary_under_turn_finalization_boundary(
            &self,
            _session_id: &SessionId,
            _authority: &meerkat_core::CommittedSessionBoundaryAuthority,
        ) -> Result<(), SessionError> {
            Err(SessionError::Unsupported(
                "real-comms test service has no store-owned boundary authority".to_string(),
            ))
        }

        async fn enqueue_committed_parent_session_boundary_after_runtime_turn(
            &self,
            _session_id: &SessionId,
            _runtime_adapter: &meerkat_runtime::MeerkatMachine,
        ) -> Result<usize, SessionError> {
            Ok(0)
        }

        /// Test double: the two-read composition is the exact truth here.
        async fn load_session_for_resume(
            &self,
            session_id: &meerkat_core::SessionId,
        ) -> Result<meerkat_mob::runtime::ResumeSessionLoad, meerkat_core::service::SessionError>
        {
            use meerkat_mob::runtime::ResumeSessionLoad;
            if let Some(session) = self.load_persisted_session(session_id).await? {
                return Ok(ResumeSessionLoad::Active(Box::new(session)));
            }
            if let Some(session) = self.load_revivable_retired_session(session_id).await? {
                return Ok(ResumeSessionLoad::Revivable(Box::new(session)));
            }
            Ok(ResumeSessionLoad::Absent)
        }

        async fn create_session_under_runtime_turn_boundary(
            &self,
            req: meerkat_core::service::CreateSessionRequest,
        ) -> Result<RunResult, SessionError> {
            <Self as SessionService>::create_session(self, req).await
        }

        async fn create_session_with_actor_witness_under_runtime_turn_boundary(
            &self,
            req: meerkat_core::service::CreateSessionRequest,
            _resume_preparation: Option<meerkat_mob::SessionResumePreparationReceipt>,
            actor_witness_slot: &meerkat_session::LiveSessionActorWitnessSlot,
        ) -> Result<RunResult, SessionError> {
            self.create_session_with_actor_slot(req, actor_witness_slot)
                .await
        }

        async fn archive_with_mob_lifecycle_authority_under_runtime_turn_boundary(
            &self,
            session_id: &SessionId,
        ) -> Result<(), SessionError> {
            self.archive_with_mob_lifecycle_authority(session_id).await
        }

        async fn archive_with_mob_lifecycle_authority_under_runtime_turn_boundary_before(
            &self,
            session_id: &SessionId,
            _deadline: meerkat_core::time_compat::Instant,
        ) -> Result<(), SessionError> {
            self.archive_with_mob_lifecycle_authority_under_runtime_turn_boundary(session_id)
                .await
        }

        async fn discard_live_session_under_runtime_turn_boundary(
            &self,
            session_id: &SessionId,
        ) -> Result<(), SessionError> {
            self.discard_live_session(session_id).await
        }

        async fn discard_live_session_actor_under_runtime_turn_boundary(
            &self,
            witness: &meerkat_session::LiveSessionActorWitness,
        ) -> Result<bool, SessionError> {
            let removed = {
                let mut sessions = self.sessions.write().await;
                let Some(actor) = sessions.get(witness.session_id()) else {
                    return Ok(false);
                };
                if !actor.witness.eq(witness) {
                    return Ok(false);
                }
                if !self.actor_registry.compare_remove(witness) {
                    return Err(SessionError::Agent(
                        meerkat_core::error::AgentError::InternalError(format!(
                            "live actor registry rejected current witness for {}",
                            witness.session_id()
                        )),
                    ));
                }
                sessions.remove(witness.session_id()).is_some()
            };
            Ok(removed)
        }

        async fn subscribe_session_events(
            &self,
            session_id: &SessionId,
        ) -> Result<EventStream, StreamError> {
            Err(StreamError::NotFound(format!("session {session_id}")))
        }

        async fn live_session_actor_registered(
            &self,
            session_id: &SessionId,
        ) -> Result<bool, SessionError> {
            Ok(self.actor_registry.contains(session_id))
        }

        fn supports_runtime_turn_apply(&self) -> bool {
            self.runtime_adapter.is_some()
        }

        fn acquire_runtime_adapter(
            &self,
            explicit: Option<std::sync::Arc<meerkat_runtime::MeerkatMachine>>,
        ) -> Result<
            Option<std::sync::Arc<meerkat_runtime::MeerkatMachine>>,
            meerkat_runtime::RuntimeDriverError,
        > {
            let owner = self.runtime_adapter.clone();
            if let (Some(owner), Some(requested)) = (owner.as_ref(), explicit.as_ref())
                && !owner.shares_runtime_execution_owner_with(requested)
            {
                return Err(
                    meerkat_runtime::RuntimeDriverError::ControllerReadinessUnavailable {
                        reason:
                            meerkat_runtime::traits::ControllerReadinessFailure::AuthorityChanged,
                    },
                );
            }
            Ok(owner.or(explicit))
        }

        async fn discard_live_session(&self, session_id: &SessionId) -> Result<(), SessionError> {
            {
                let mut sessions = self.sessions.write().await;
                let had_live_actor = sessions.contains_key(session_id);
                let removed_registry_actor = self.actor_registry.remove_current(session_id);
                if had_live_actor && !removed_registry_actor {
                    return Err(SessionError::Agent(
                        meerkat_core::error::AgentError::InternalError(format!(
                            "live actor registry omitted current session {session_id} during discard"
                        )),
                    ));
                }
                sessions.remove(session_id);
            }
            Ok(())
        }

        async fn session_belongs_to_mob(&self, session_id: &SessionId, mob_id: &MobId) -> bool {
            self.sessions.read().await.contains_key(session_id) && !mob_id.as_str().is_empty()
        }

        async fn load_persisted_session(
            &self,
            session_id: &SessionId,
        ) -> Result<Option<meerkat_core::Session>, SessionError> {
            Ok(self
                .persisted_sessions
                .read()
                .await
                .get(session_id)
                .cloned())
        }

        /// Forwarded to the real session service this double keeps for its
        /// standalone sessions, when a row made one; no witness otherwise.
        async fn standalone_tool_caller_actor(
            &self,
            session_id: &SessionId,
        ) -> Option<meerkat_session::LiveSessionActorWitness> {
            let (_, host) = self.standalone_host.get()?;
            host.standalone_mint_actor_witness(session_id).await
        }

        fn supports_persistent_sessions(&self) -> bool {
            self.reports_persistent_sessions.load(Ordering::Relaxed)
        }

        /// This fake records no provisional durable tail.
        async fn provisional_tail_stands(
            &self,
            _session_id: &SessionId,
        ) -> Result<bool, SessionError> {
            Ok(false)
        }

        async fn load_persisted_session_metadata(
            &self,
            session_id: &SessionId,
        ) -> Result<Option<meerkat_core::PersistedSessionMetadataView>, SessionError> {
            self.persisted_metadata_loads
                .fetch_add(1, Ordering::Relaxed);
            let Some(session) = self
                .persisted_sessions
                .read()
                .await
                .get(session_id)
                .cloned()
            else {
                return Ok(None);
            };
            meerkat_core::PersistedSessionMetadataView::try_from_session(&session)
                .map(Some)
                .map_err(|error| {
                    SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
                        "session {session_id} metadata projection failed in test service: {error}"
                    )))
                })
        }

        async fn apply_runtime_turn(
            &self,
            session_id: &SessionId,
            run_id: meerkat_core::RunId,
            req: StartTurnRequest,
            boundary: meerkat_core::lifecycle::run_primitive::RunApplyBoundary,
            contributing_input_ids: Vec<meerkat_core::InputId>,
        ) -> Result<meerkat_core::lifecycle::core_executor::CoreApplyOutput, SessionError> {
            let run_result = <Self as SessionService>::start_turn(self, session_id, req).await?;
            Ok(
                meerkat_core::lifecycle::core_executor::CoreApplyOutput::with_run_result(
                    meerkat_core::lifecycle::run_receipt::RunBoundaryReceiptDraft {
                        run_id,
                        boundary,
                        contributing_input_ids,
                        conversation_digest: None,
                        message_count: 0,
                    },
                    None,
                    run_result,
                ),
            )
        }
    }

    fn create_only_authority() -> MobToolAuthorityContext {
        meerkat_runtime::mob_operator_authority::create_only_mob_operator_authority()
            .expect("generated create-only mob authority should be accepted")
    }

    /// The incarnation the live mob `mob_id` runs at, as its handle's
    /// witness: the binding a grant over that mob names.
    async fn live_incarnation(
        state: &MobMcpState,
        mob_id: &MobId,
    ) -> meerkat_core::service::LiveMobIncarnation {
        state
            .handle_for(mob_id)
            .await
            .expect("live mob handle")
            .live_incarnation()
    }

    fn scope_only_authority(
        mob_id: &str,
        incarnation: meerkat_core::service::LiveMobIncarnation,
    ) -> MobToolAuthorityContext {
        let authority = meerkat_runtime::mob_operator_authority::set_create_authority(
            &create_only_authority(),
            false,
        )
        .expect("generated mob authority should disable create scope");
        meerkat_runtime::mob_operator_authority::grant_manage_mob(&authority, mob_id, incarnation)
            .expect("generated mob authority should grant managed mob scope")
    }

    fn spawn_profile_authority(
        mob_id: &str,
        incarnation: meerkat_core::service::LiveMobIncarnation,
        profile: &str,
    ) -> MobToolAuthorityContext {
        let authority = meerkat_runtime::mob_operator_authority::set_create_authority(
            &create_only_authority(),
            false,
        )
        .expect("generated mob authority should disable create scope");
        meerkat_runtime::mob_operator_authority::grant_spawn_profile_in_mob(
            &authority,
            mob_id,
            incarnation,
            profile,
        )
        .expect("generated mob authority should grant spawn profile scope")
    }

    fn create_only_authority_with_provenance() -> MobToolAuthorityContext {
        let authority = meerkat_runtime::mob_operator_authority::with_caller_provenance(
            &create_only_authority(),
            meerkat_core::service::MobToolCallerProvenance::new()
                .with_session_id(SessionId::new())
                .with_member_id("lead-1"),
        )
        .expect("generated mob authority should attach caller provenance");
        meerkat_runtime::mob_operator_authority::with_audit_invocation_id(
            &authority,
            "audit-create",
        )
        .expect("generated mob authority should attach audit invocation id")
    }

    struct TestVisibilityToolDispatcher {
        tools: Arc<[Arc<ToolDef>]>,
    }

    #[async_trait]
    impl AgentToolDispatcher for TestVisibilityToolDispatcher {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            Arc::clone(&self.tools)
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
            Err(ToolError::not_found(call.name))
        }
    }

    struct CaptureSnapshotMobFactory {
        captured: Arc<std::sync::Mutex<Option<MobToolSnapshotContext>>>,
    }

    #[async_trait]
    impl MobToolsFactory for CaptureSnapshotMobFactory {
        async fn build_mob_tools(
            &self,
            args: meerkat_core::service::MobToolsBuildArgs,
        ) -> Result<Arc<dyn AgentToolDispatcher>, Box<dyn std::error::Error + Send + Sync>>
        {
            *self.captured.lock().expect("snapshot capture lock") =
                Some(args.snapshot_context.clone());
            Ok(Arc::new(TestVisibilityToolDispatcher {
                tools: Arc::from(Vec::<Arc<ToolDef>>::new()),
            }))
        }
    }

    async fn parent_snapshot_context_for_tools_with_filter(
        session: &SessionId,
        tools: Vec<Arc<ToolDef>>,
        initial_filter: Option<meerkat_core::ToolFilter>,
    ) -> MobToolSnapshotContext {
        parent_snapshot_context_for_build(
            session,
            tools,
            initial_filter,
            meerkat_core::SessionBuildIntent::Mint,
        )
        .await
    }

    /// The snapshot context of a factory build of `session` that names no
    /// member: one that mints under the id it was handed, or one that
    /// resumes it (`intent`).
    async fn parent_snapshot_context_for_build(
        session: &SessionId,
        tools: Vec<Arc<ToolDef>>,
        initial_filter: Option<meerkat_core::ToolFilter>,
        intent: meerkat_core::SessionBuildIntent,
    ) -> MobToolSnapshotContext {
        parent_snapshot_context_for_member_build(session, tools, initial_filter, intent, None).await
    }

    /// The snapshot context of a factory build of `session`, which names
    /// the member `member` where one is given.
    async fn parent_snapshot_context_for_member_build(
        session: &SessionId,
        tools: Vec<Arc<ToolDef>>,
        initial_filter: Option<meerkat_core::ToolFilter>,
        intent: meerkat_core::SessionBuildIntent,
        member: Option<meerkat_core::MobMemberBinding>,
    ) -> MobToolSnapshotContext {
        let captured = Arc::new(std::sync::Mutex::new(None));
        let mob_factory = Arc::new(CaptureSnapshotMobFactory {
            captured: Arc::clone(&captured),
        });
        let temp = tempfile::tempdir().expect("temp agent factory dir");
        let factory = meerkat::AgentFactory::new(temp.path().join("sessions"))
            .builtins(false)
            .mob(true)
            .mob_tools_factory(mob_factory.clone());
        let mut build = meerkat::AgentBuildConfig::new("claude-sonnet-4-5");
        build.provider = Some(meerkat_core::Provider::Anthropic);
        build.llm_client_override = Some(Arc::new(meerkat_client::TestClient::default()));
        build.override_mob = meerkat_core::ToolCategoryOverride::Enable;
        build.mob_tool_authority_context = Some(create_only_authority());
        build.mob_tools = Some(mob_factory);
        build.mob_member_binding = member;
        build.resume_session = Some(meerkat_core::Session::with_id(session.clone()));
        build.resume_session_intent = intent;
        // A carrier of an id alone holds no durable metadata, and the
        // factory admits such a carrier only where a machine created the
        // session's runtime first.
        let machine = meerkat_runtime::MeerkatMachine::ephemeral();
        let bindings = machine
            .prepare_bindings(session.clone())
            .await
            .expect("runtime bindings for the parent session");
        build.runtime_build_mode = meerkat_core::RuntimeBuildMode::SessionOwned(bindings);
        build.tool_dispatcher_override = Some(Arc::new(TestVisibilityToolDispatcher {
            tools: Arc::from(tools),
        }));
        if let Some(filter) = initial_filter {
            build.set_initial_tool_filter(filter);
        }

        let agent = factory
            .build_agent(build, &meerkat_core::Config::default())
            .await
            .expect("agent build should mint parent tool composition authority");
        let context = captured
            .lock()
            .expect("snapshot capture lock")
            .take()
            .expect("mob factory should capture snapshot context");
        // The context's authority belongs to this agent, and the agent's
        // runtime to this machine: both outlive the row.
        let _kept = Box::leak(Box::new((agent, machine)));
        context
    }

    async fn parent_snapshot_context_for_tools(
        session: &SessionId,
        tools: Vec<Arc<ToolDef>>,
    ) -> MobToolSnapshotContext {
        parent_snapshot_context_for_tools_with_filter(session, tools, None).await
    }

    fn sample_definition(mob_id: &str) -> MobDefinition {
        let mut profiles = std::collections::BTreeMap::new();
        profiles.insert(
            ProfileName::from("delegate"),
            meerkat_mob::ProfileBinding::Inline(Box::new(meerkat_mob::Profile {
                model_fallback: None,
                model: "claude-sonnet-4-5".to_string(),
                provider: None,
                self_hosted_server_id: None,
                auth_binding: None,
                image_generation_provider: None,
                auto_compact_threshold: None,
                resume_overrides: Vec::new(),
                skills: Vec::new(),
                tools: meerkat_mob::ToolConfig {
                    comms: true,
                    ..Default::default()
                },
                peer_description: "delegate helper".to_string(),
                external_addressable: false,
                backend: None,
                runtime_mode: MobRuntimeMode::AutonomousHost,
                max_inline_peer_notifications: None,
                output_schema: None,
                provider_params: None,
                durable: false,
            })),
        );
        profiles.insert(
            ProfileName::from("worker"),
            meerkat_mob::ProfileBinding::Inline(Box::new(meerkat_mob::Profile {
                model_fallback: None,
                model: "claude-sonnet-4-5".to_string(),
                provider: None,
                self_hosted_server_id: None,
                auth_binding: None,
                image_generation_provider: None,
                auto_compact_threshold: None,
                resume_overrides: Vec::new(),
                skills: Vec::new(),
                tools: meerkat_mob::ToolConfig {
                    comms: true,
                    ..Default::default()
                },
                peer_description: "worker".to_string(),
                external_addressable: false,
                backend: None,
                runtime_mode: MobRuntimeMode::TurnDriven,
                max_inline_peer_notifications: None,
                output_schema: None,
                provider_params: None,
                durable: false,
            })),
        );

        let mut definition = MobDefinition::explicit(MobId::from(mob_id));
        definition.profiles = profiles;
        definition
    }

    #[test]
    fn test_all_tool_definitions_present() {
        let defs = build_tool_defs();
        assert_eq!(defs.len(), 16);
        let names: Vec<&str> = defs.iter().map(|d| d.name.as_str()).collect();
        assert!(names.contains(&"mob_member_inbox"));
        assert!(names.contains(&"mob_member_input_cause"));
        assert!(names.contains(&"mob_member_load"));
        assert!(names.contains(&"delegate"));
        assert!(names.contains(&"fork_off"));
        assert!(names.contains(&"council"));
        assert!(names.contains(&"conclude_objective"));
        assert!(names.contains(&"mob_create"));
        assert!(names.contains(&"mob_destroy"));
        assert!(names.contains(&"mob_spawn_member"));
        assert!(names.contains(&"mob_retire_member"));
        assert!(names.contains(&"mob_check_member"));
        assert!(names.contains(&"mob_list_members"));
        assert!(names.contains(&"mob_list"));
        assert!(names.contains(&"mob_wire"));
        assert!(names.contains(&"mob_unwire"));
    }

    #[test]
    fn test_tool_schemas_are_valid_json_objects() {
        let defs = build_tool_defs();
        for def in defs.iter() {
            assert!(
                def.input_schema.is_object(),
                "tool '{}' schema is not an object",
                def.name
            );
            let schema = def.input_schema.as_object().unwrap();
            assert_eq!(
                schema.get("type").and_then(|v| v.as_str()),
                Some("object"),
                "tool '{}' schema type is not 'object'",
                def.name
            );
        }
    }

    /// Gate for remediation row #32: every agent-facing mob tool's
    /// `input_schema` must be produced by `schema_for!` via [`typed_schema`],
    /// never a hand-authored `json!({...})` literal. `schema_for!` always stamps
    /// the root with a `$schema` meta-schema URL; the deleted hand-written object
    /// literals in this surface never carried one. The full profile-store
    /// surface (15 tools) is exercised so every tool_def call is covered.
    #[test]
    fn agent_mob_tool_schemas_are_typed_not_handwritten() {
        let defs = build_tool_defs_with_profile_support(true, true, false);
        for def in defs.iter() {
            assert!(
                def.input_schema
                    .get("$schema")
                    .and_then(serde_json::Value::as_str)
                    .is_some(),
                "agent mob tool '{}' has a hand-authored json! schema (missing \
                 $schema marker); it must derive from schema_for! via typed_schema::<T>()",
                def.name
            );
        }
    }

    #[test]
    fn agent_mob_tools_have_mob_provenance() {
        let defs = build_tool_defs();
        for def in defs.iter() {
            let prov = def
                .provenance
                .as_ref()
                .unwrap_or_else(|| panic!("agent mob tool '{}' is missing provenance", def.name));
            assert_eq!(
                prov.kind,
                meerkat_core::types::ToolSourceKind::Mob,
                "agent mob tool '{}' should have Mob provenance",
                def.name
            );
            assert_eq!(prov.source_id, "mob");
        }
    }

    /// How long a delegate waits: what its call's outside bound allows by
    /// default, a shorter `max_run_secs` as given, a longer one clamped, and
    /// a constant only where neither is known.
    #[test]
    fn a_delegates_wait_follows_its_calls_outside_bound() {
        use std::time::Duration;
        let secs = Duration::from_secs;
        let wait = |requested: Option<u64>, outside: Option<u64>| {
            let wait = DelegateWait::derive(requested.map(secs), outside.map(secs), Duration::ZERO)
                .expect("a wait");
            (wait.max_run, wait.clamped_to_call_deadline)
        };
        // The default: the bound less 15 s, or less a quarter of a short bound.
        assert_eq!(wait(None, Some(600)), (secs(585), false));
        assert_eq!(wait(None, Some(12)), (secs(9), false));
        // A shorter wait stands; a longer one is clamped and marked.
        assert_eq!(wait(Some(60), Some(600)), (secs(60), false));
        assert_eq!(wait(Some(585), Some(600)), (secs(585), false));
        assert_eq!(wait(Some(586), Some(600)), (secs(585), true));
        assert_eq!(wait(Some(3600), Some(600)), (secs(585), true));
        // No outside bound: the caller's value stands, however long, and a
        // call that names none is still bounded.
        assert_eq!(wait(Some(7200), None), (secs(7200), false));
        assert_eq!(wait(None, None), (DELEGATE_UNBOUNDED_CALL_MAX_RUN, false));

        let mut data = json!({});
        DelegateWait::derive(Some(secs(3600)), Some(secs(600)), Duration::ZERO)
            .expect("a wait")
            .describe(&mut data);
        assert_eq!(
            data,
            json!({ "max_run_secs": 585, "max_run_limited_by": "call_deadline" })
        );
        let mut data = json!({});
        DelegateWait::derive(None, Some(secs(600)), Duration::ZERO)
            .expect("a wait")
            .describe(&mut data);
        assert_eq!(data, json!({ "max_run_secs": 585 }));
    }

    /// The outside bound counts from the start of the call's dispatch, not
    /// from the call's entry into the tool: what the call used of it before
    /// it reached the tool (its plan's resolution, a wait for a dispatch
    /// slot, a host's checks above the tool) is taken off the wait, so that
    /// the tool still ends before the bound. A caller's shorter
    /// `max_run_secs` counts from the entry and stands while it fits.
    #[test]
    fn a_delegates_wait_takes_off_what_its_call_used_before_it_reached_the_tool() {
        use std::time::Duration;
        let secs = Duration::from_secs;
        let wait = |requested: Option<u64>, outside: u64, spent: Duration| {
            DelegateWait::derive(requested.map(secs), Some(secs(outside)), spent)
                .map(|wait| (wait.max_run, wait.clamped_to_call_deadline))
        };
        // 600 s, of which 30 s went by before the tool: 585 - 30.
        assert_eq!(wait(None, 600, secs(30)), Some((secs(555), false)));
        // A shorter request stands; one above what is left is clamped.
        assert_eq!(wait(Some(60), 600, secs(30)), Some((secs(60), false)));
        assert_eq!(wait(Some(570), 600, secs(30)), Some((secs(555), true)));
        // A few milliseconds before the tool do not show in the answer.
        let reported = DelegateWait::derive(None, Some(secs(600)), Duration::from_millis(7))
            .expect("a wait")
            .secs();
        assert_eq!(reported, 585);
        // Nothing left to wait in: no wait at all, whatever was asked.
        assert_eq!(wait(None, 600, secs(585)), None);
        assert_eq!(wait(Some(5), 600, secs(590)), None);
        assert_eq!(wait(None, 600, secs(900)), None);
    }

    /// A nested delegate waits what the delegate above it has left. A
    /// helper's tool call gets the wait less the report reserve, a
    /// `delegate` the helper makes reads that as its call's deadline, and so
    /// each level waits less than the one above: 585 s, 540 s, 495 s under
    /// the engine's defaults. A call is held to the nested floor only when
    /// its caller's bound is the narrowest of its deadlines.
    #[test]
    fn a_nested_delegates_wait_is_what_the_delegate_above_it_has_left() {
        use std::time::Duration;
        let secs = Duration::from_secs;
        let now = meerkat_core::time_compat::Instant::now();
        let helper_tool = |wait: Duration| {
            meerkat_core::ToolCallOuterBound::new(
                now + wait,
                DelegationExecutionService::HELPER_REPORT_RESERVE,
            )
            .allows_from(now)
        };
        let wait_under = |outside: Duration| {
            DelegateWait::derive(None, Some(outside), Duration::ZERO)
                .expect("a wait")
                .max_run
        };

        let first = wait_under(secs(600));
        assert_eq!(first, secs(585));
        assert_eq!(helper_tool(first), secs(555));
        let second = wait_under(helper_tool(first));
        assert_eq!(second, secs(540));
        assert_eq!(helper_tool(second), secs(510));
        let third = wait_under(helper_tool(second));
        assert_eq!(third, secs(495));
        // The order holds at every level: a helper's tool ends before the
        // wait above it, and that wait before its call's deadline.
        for wait in [first, second, third, secs(40), secs(8), secs(1)] {
            assert!(helper_tool(wait) < wait, "{wait:?}");
        }

        let bound = |outside: u64, caller: Option<u64>| DelegateCallBound {
            entered: now,
            outside: Some(secs(outside)),
            dispatch_started: None,
            caller_bound: caller.map(secs),
        };
        assert!(bound(555, Some(555)).narrowed_by_caller());
        assert!(
            !bound(555, None).narrowed_by_caller(),
            "a session nobody waits for is not a nested caller"
        );
        assert!(
            !bound(20, Some(555)).narrowed_by_caller(),
            "an operator's shorter deadline is the narrowest: the call is not held to the floor"
        );
        let left = |outside: u64| {
            DelegateWait::allowed(Some(secs(outside)), Duration::ZERO).expect("an outside bound")
        };
        assert!(left(22) < DELEGATE_NESTED_WAIT_FLOOR);
        assert!(left(39) < DELEGATE_NESTED_WAIT_FLOOR);
        assert!(left(40) >= DELEGATE_NESTED_WAIT_FLOOR);
        assert_eq!(DelegateWait::allowed(None, Duration::ZERO), None);
    }

    /// The refusal of a nested delegate with too little left is the typed
    /// answer of a call that started no helper: it names the member id the
    /// call gave, the wait that was left, and no mob.
    #[test]
    fn a_nested_delegate_under_the_floor_is_refused_in_the_typed_form_with_no_mob() {
        let refused = AgentMobToolSurface::delegate_refused_under_caller(
            "delegate",
            &AgentIdentity::from("inner"),
            std::time::Duration::from_millis(16_600),
        );
        assert_eq!(
            refused.structured_data(),
            Some(json!({
                "kind": "delegate_helper_ended",
                "reason": "not_started",
                "helper": "not_seated",
                "member_id": "inner",
                "retryable": false,
                "max_run_secs": 16,
                "max_run_limited_by": "call_deadline",
            }))
        );
        let text = refused.to_string();
        for needle in ["did not start helper `inner`", "Nothing was started"] {
            assert!(text.contains(needle), "{needle} missing from: {text}");
        }
    }

    /// The helper's end is waited for less than the settle margin, so that
    /// the call's own answer comes before its outside bound even when the
    /// end is still under way: wait, end and what the call used before the
    /// tool stay below the bound.
    #[test]
    fn a_delegates_wait_and_its_helpers_end_fit_under_the_outside_bound() {
        use std::time::Duration;
        let secs = Duration::from_secs;
        for (outside, spent) in [(600, 0), (600, 30), (12, 0), (30, 2), (1, 0)] {
            let wait =
                DelegateWait::derive(None, Some(secs(outside)), secs(spent)).expect("a wait");
            assert!(
                secs(spent) + wait.max_run + wait.end_within < secs(outside),
                "{outside} s bound, {spent} s spent: {wait:?}"
            );
        }
        // With no outside bound the end is waited for as under a long one.
        let unbounded = DelegateWait::derive(None, None, Duration::ZERO).expect("a wait");
        let bounded = DelegateWait::derive(None, Some(secs(600)), Duration::ZERO).expect("a wait");
        assert_eq!(unbounded.end_within, bounded.end_within);
        assert!(!unbounded.end_within.is_zero());
    }

    /// The answer of a delegate that ended without its helper's result
    /// follows what the mob's member tool audience said of the helper when
    /// it was seated: a helper the audience hides from the caller is named
    /// by the member id the call gave and its mob, with no addressable ref
    /// and no session, in the data and in the text. The mob's own failure
    /// texts stay out of the answer of a mob with an audience either way.
    #[tokio::test]
    async fn a_delegate_helper_ended_answer_follows_what_the_audience_said_at_the_seat() {
        const FREE_TEXT: &str = "archive refused while member kept-peer held the store";
        let state = MobMcpState::new_in_memory();
        let guarded = host_mob_with_kept_members(&state, "ended-guarded", &[]).await;
        let surface = AgentMobToolSurface::new(
            Arc::clone(&state),
            None,
            create_only_authority(),
            "claude-sonnet-4-5".to_string(),
            SessionId::new(),
            None,
            None,
            None,
        );
        let raw = serde_json::value::RawValue::from_string("{}".to_string()).expect("raw args");
        let call = ToolCallView {
            id: "test-1",
            name: "delegate",
            args: &raw,
        };
        let mob_id = guarded.mob_id().clone();
        let identity = AgentIdentity::from("helper");
        let session = SessionId::new();
        let wait = DelegateWait::derive(
            Some(std::time::Duration::from_secs(5)),
            Some(std::time::Duration::from_mins(10)),
            std::time::Duration::ZERO,
        )
        .expect("a wait");

        for hidden in [true, false] {
            let error = surface
                .delegate_run_failure(
                    call,
                    &guarded,
                    &mob_id,
                    &identity,
                    &wait,
                    meerkat_mob::DelegationRunFailure::max_run_elapsed_for_test(
                        meerkat_mob::DelegationHelperEnd::RetirementFailed,
                        Some(FREE_TEXT.to_string()),
                        Some(session.clone()),
                        Some(hidden),
                    ),
                )
                .await;
            let data = error.structured_data().expect("typed data");
            let whole = format!("{error} | {error:?} | {}", error.to_error_payload());
            assert_eq!(data["kind"], "delegate_helper_ended", "{data}");
            assert_eq!(data["reason"], "max_run_elapsed", "{data}");
            assert_eq!(data["helper"], "retirement_failed", "{data}");
            assert_eq!(data["mob_id"], mob_id.as_str(), "{data}");
            assert_eq!(data["member_id"], "helper", "{data}");
            assert_eq!(data["max_run_secs"], 5, "{data}");
            assert!(
                !whole.contains(FREE_TEXT) && data.get("retirement_error").is_none(),
                "a mob with an audience keeps its own failure texts: {whole}"
            );
            if hidden {
                assert!(data.get("member_ref").is_none(), "{data}");
                assert!(data.get("session_id").is_none(), "{data}");
                assert!(
                    !whole.contains(&session.to_string()),
                    "the session of a hidden helper is in no part of the answer: {whole}"
                );
            } else {
                assert!(data["member_ref"].as_str().is_some(), "{data}");
                assert_eq!(data["session_id"], session.to_string(), "{data}");
                assert!(error.to_string().contains(&session.to_string()), "{error}");
            }
        }
    }

    /// The recovery text of a delegate that ended without its helper's
    /// result, by what became of the helper and by what the calling session
    /// may do. A helper that is gone leaves nothing to do, and its ids are
    /// for the record. A helper that is or may still be a member is the
    /// caller's to check and retire only when the caller's session manages
    /// the mob: then the answer names the two tools with the ids; otherwise
    /// it says that those tools are refused for this session and that the
    /// ids are for the host. Where the call cannot tell what became of the
    /// helper, it says so. `session_manages_mob` carries the same fact as a
    /// flag, and nothing in the answer grants anything.
    #[tokio::test]
    async fn a_delegate_helper_ended_answer_says_what_the_caller_can_do_by_state() {
        use meerkat_mob::DelegationHelperEnd as End;

        const GONE: &[&str] = &["Nothing is left to do", "for the record"];
        const NO_TOOLS: &[&str] = &[
            "mob_check_member",
            "mob_retire_member",
            "are refused for this session",
            "This session manages mob",
        ];
        const MANAGES: &[&str] = &[
            "This session manages mob",
            "mob_check_member",
            "mob_retire_member",
        ];
        const REFUSED: &[&str] = &["are refused for this session", "for the host"];
        const NOT_KNOWN: &str = "is not known";

        let state = MobMcpState::new_in_memory();
        let mob = host_mob_with_kept_members(&state, "ended-states", &[]).await;
        let surface_holding = |authority| {
            AgentMobToolSurface::new(
                Arc::clone(&state),
                None,
                authority,
                "claude-sonnet-4-5".to_string(),
                SessionId::new(),
                None,
                None,
                None,
            )
        };
        let unscoped = surface_holding(create_only_authority());
        let managing = surface_holding(create_and_manage_authority(&mob));
        let raw = serde_json::value::RawValue::from_string("{}".to_string()).expect("raw args");
        let call = ToolCallView {
            id: "test-1",
            name: "delegate",
            args: &raw,
        };
        let mob_id = mob.mob_id().clone();
        let identity = AgentIdentity::from("helper");
        let wait = DelegateWait::derive(
            Some(std::time::Duration::from_secs(5)),
            Some(std::time::Duration::from_mins(10)),
            std::time::Duration::ZERO,
        )
        .expect("a wait");

        for end in [
            End::CancelledAndRetired,
            End::AlreadyGone,
            End::RetirementFailed,
            End::MobNotRunning,
            End::EndPending,
        ] {
            for manages in [false, true] {
                let surface = if manages { &managing } else { &unscoped };
                let error = surface
                    .delegate_run_failure(
                        call,
                        &mob,
                        &mob_id,
                        &identity,
                        &wait,
                        meerkat_mob::DelegationRunFailure::max_run_elapsed_for_test(
                            end,
                            None,
                            None,
                            Some(false),
                        ),
                    )
                    .await;
                let data = error.structured_data().expect("typed data");
                let whole = format!("{error} | {}", error.to_error_payload());
                assert_eq!(data["helper"], end.as_str(), "{data}");
                assert_eq!(
                    data["session_manages_mob"], manages,
                    "the flag says what the session may do ({end:?}): {data}"
                );
                let gone = matches!(end, End::CancelledAndRetired | End::AlreadyGone);
                let (present, absent): (&[&str], &[&str]) = match (gone, manages) {
                    (true, _) => (GONE, NO_TOOLS),
                    (false, true) => (MANAGES, &["are refused for this session"]),
                    (false, false) => (REFUSED, &["This session manages mob"]),
                };
                for needle in present {
                    assert!(
                        whole.contains(needle),
                        "{end:?}, manages {manages}: `{needle}` missing from: {whole}"
                    );
                }
                for needle in absent {
                    assert!(
                        !whole.contains(needle),
                        "{end:?}, manages {manages}: `{needle}` in: {whole}"
                    );
                }
                assert_eq!(
                    whole.contains(NOT_KNOWN),
                    end == End::EndPending,
                    "only an end the call did not see is not known ({end:?}): {whole}"
                );
            }
        }
    }

    /// A permission refusal carries no ids. A mob that refuses the helper's
    /// seat because the caller's principal lacks the control scope answers
    /// the tool's `access_denied`, as a mob that is not the session's own
    /// does: the answer names no mob and no member.
    #[tokio::test]
    async fn a_delegate_refused_for_want_of_control_scope_names_no_id() {
        let state = MobMcpState::new_in_memory();
        let mob = host_mob_with_kept_members(&state, "scope-refused", &[]).await;
        let surface = AgentMobToolSurface::new(
            Arc::clone(&state),
            None,
            create_only_authority(),
            "claude-sonnet-4-5".to_string(),
            SessionId::new(),
            None,
            None,
            None,
        );
        let raw = serde_json::value::RawValue::from_string("{}".to_string()).expect("raw args");
        let call = ToolCallView {
            id: "test-1",
            name: "delegate",
            args: &raw,
        };
        let mob_id = mob.mob_id().clone();
        let identity = AgentIdentity::from("seat-under-test");
        let wait = DelegateWait::derive(
            Some(std::time::Duration::from_secs(5)),
            Some(std::time::Duration::from_mins(10)),
            std::time::Duration::ZERO,
        )
        .expect("a wait");
        let refused = surface
            .delegate_run_failure(
                call,
                &mob,
                &mob_id,
                &identity,
                &wait,
                meerkat_mob::DelegationRunFailure::spawn_refused_for_test(MobError::ScopeDenied(
                    meerkat_mob::ScopeDenial {
                        required: meerkat_mob::ControlScope::SendCommand,
                        presented: std::collections::BTreeSet::new(),
                    },
                )),
            )
            .await;
        // As the call answers it: every error of a delegate whose mob exists
        // passes this.
        let answered = AgentMobToolSurface::with_delegate_ids(refused, &mob_id, &identity);
        assert_eq!(answered, ToolError::access_denied("delegate"));
        let payload = answered.to_error_payload().to_string();
        for id in [mob_id.as_str(), identity.as_str()] {
            assert!(
                !payload.contains(id),
                "a permission refusal names no id (`{id}`): {payload}"
            );
        }
    }

    /// The objective-owner bind site, with a refusal the mob's own gate
    /// gives (the row above hands one in for the helper's site). A
    /// `delegate` call that carries an objective is made through the tool's
    /// own dispatch by a surface that acts for a principal with no control
    /// scope over the session's implicit mob: the first step the mob refuses
    /// is the bind of the objective to its owner. The call answers the
    /// tool's ordinary access denial, in its usual wording and with no data,
    /// naming neither the mob, the member, the session nor the scope, and no
    /// helper is seated.
    #[tokio::test]
    async fn a_delegate_whose_objective_bind_the_mob_refuses_for_scope_answers_access_denied() {
        const MEMBER_ID: &str = "helper-scope-refused";
        let service = Arc::new(RealCommsSessionSvc::new());
        let state = Arc::new(
            MobMcpState::new(service.clone(), meerkat_mob::MobControlPrincipal::Owner)
                .expect("construct runtime authority"),
        );
        let session_id = SessionId::new();
        let mut surface = AgentMobToolSurface::new_with_effective_authority(
            Arc::clone(&state),
            None,
            Arc::new(std::sync::RwLock::new(create_only_authority())),
            "claude-sonnet-4-5".to_string(),
            session_id.clone(),
            None,
            None,
            None,
            meerkat_core::service::MobToolSnapshotContext::Standalone,
        );
        // The session's implicit mob exists before the refused call, made as
        // the host makes it: the refusal below is the mob's, not the lack of
        // a mob.
        let (mob_id, created) = surface
            .ensure_implicit_mob()
            .await
            .expect("the session's implicit mob");
        assert!(created);
        // A principal that resolves to no grant: its effective control scope
        // is empty, so the mob's gate refuses the operator commands of the
        // call. Every other fact of the surface is that of a caller whose
        // delegate reaches its mob.
        surface.control_principal = meerkat_mob::MobControlPrincipal::Unresolved;

        let args = serde_json::value::RawValue::from_string(
            json!({
                "member_id": MEMBER_ID,
                "task": "report back",
                "result_label": "delegate_result",
                "max_text_bytes": 4096
            })
            .to_string(),
        )
        .unwrap();
        let call = ToolCallView {
            id: "delegate-scope-refused",
            name: "delegate",
            args: &args,
        };
        // The call carries an objective, as a turn that runs for one does.
        let context = meerkat_core::ToolDispatchContext::default().with_turn_metadata(
            std::collections::BTreeMap::from([(
                meerkat_core::agent::TOOL_DISPATCH_OBJECTIVE_ID_KEY.to_string(),
                json!(uuid::Uuid::new_v4().to_string()),
            )]),
        );
        let error = AgentToolDispatcher::dispatch_with_context(&surface, call, &context)
            .await
            .expect_err("the mob refuses a principal with no control scope");

        assert_eq!(
            error,
            ToolError::access_denied("delegate"),
            "the code is access_denied, as for the tool's other permission refusals"
        );
        assert_eq!(
            error.to_string(),
            ToolError::access_denied("delegate").to_string(),
            "the existing denial wording is kept"
        );
        assert!(error.structured_data().is_none(), "{error:?}");
        let whole = format!("{error} | {error:?} | {}", error.to_error_payload());
        let session = session_id.to_string();
        for id in [
            mob_id.as_str(),
            MEMBER_ID,
            session.as_str(),
            "control scope",
        ] {
            assert!(
                !whole.contains(id),
                "a permission refusal names no id and no scope (`{id}`): {whole}"
            );
        }
        // Nothing was seated under the member id the call gave.
        let handle = state.handle_for(&mob_id).await.expect("implicit mob");
        assert!(
            handle
                .get_member(&AgentIdentity::from(MEMBER_ID))
                .await
                .expect("read the roster")
                .is_none(),
            "a refused call seats no helper"
        );
    }

    /// An error of a delegate whose mob exists names that mob and the
    /// member id the call gave. A key the error already holds stays, and an
    /// error whose form carries no data is passed on as it is.
    #[test]
    fn a_delegate_error_names_its_mob_without_replacing_what_it_holds() {
        let mob_id = MobId::from("implicit-session");
        let identity = AgentIdentity::from("helper");
        let named = |error| AgentMobToolSurface::with_delegate_ids(error, &mob_id, &identity);

        let plain = named(ToolError::execution_failed("spawn refused"));
        assert_eq!(
            plain.structured_data(),
            Some(json!({ "mob_id": "implicit-session", "member_id": "helper" }))
        );
        assert_eq!(plain.to_string(), "Tool execution failed: spawn refused");

        let typed = named(ToolError::execution_failed_with_data(
            "refused",
            json!({ "kind": "member_already_exists", "mob_id": "the-mob-it-names" }),
        ));
        assert_eq!(
            typed.structured_data(),
            Some(json!({
                "kind": "member_already_exists",
                "mob_id": "the-mob-it-names",
                "member_id": "helper",
            }))
        );

        for unchanged in [
            ToolError::access_denied("delegate"),
            ToolError::invalid_arguments("delegate", "no"),
            ToolError::timeout("delegate", 5),
        ] {
            assert_eq!(named(unchanged.clone()), unchanged);
        }
    }

    /// The schema advertises the bound the tool enforces for `max_run_secs`.
    #[test]
    fn delegate_schema_advertises_max_run_secs_with_its_minimum() {
        let defs = build_tool_defs();
        let delegate = defs.iter().find(|d| d.name == "delegate").unwrap();
        let max_run = &delegate.input_schema["properties"]["max_run_secs"];
        assert_eq!(max_run["minimum"].as_u64(), Some(1), "{max_run}");
        assert_eq!(max_run["maximum"].as_u64(), None, "{max_run}");
        let required = delegate.input_schema["required"].as_array().unwrap();
        assert!(!required.iter().any(|field| field == "max_run_secs"));
    }

    /// The `helper` values of a `delegate` answer have one owner, the mob's
    /// `DelegationHelperEnd`, and the tool's description names each of them
    /// to the model.
    #[test]
    fn the_delegate_description_names_every_helper_value() {
        let defs = build_tool_defs();
        let delegate = defs.iter().find(|d| d.name == "delegate").unwrap();
        // One value's name is inside another's (`retired` in
        // `cancelled_and_retired`), so the row looks for the whole list, in
        // the order `ALL` gives it, and not for each name alone.
        let listed = meerkat_mob::DelegationHelperEnd::ALL
            .iter()
            .map(|end| end.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let helper_values = format!("helper ({listed})");
        assert!(
            delegate.description.contains(helper_values.as_str()),
            "the delegate tool's description does not list `{helper_values}`"
        );
    }

    /// What the tool tells a model about a wait that ends without the
    /// helper's result is what the call does: it starts the helper's cleanup
    /// and its error says what became of the helper. The description does
    /// not state the retirement as done.
    #[test]
    fn the_delegate_description_says_that_an_ended_wait_starts_the_helpers_cleanup() {
        let defs = build_tool_defs();
        let delegate = defs.iter().find(|d| d.name == "delegate").unwrap();
        let text = delegate.description.as_str();
        for stated_as_done in [
            "the helper's run is cancelled and the helper is retired",
            "the helper is retired, and the call answers",
        ] {
            assert!(
                !text.contains(stated_as_done),
                "the delegate tool's description still says `{stated_as_done}`"
            );
        }
        for needle in [
            "the call starts the helper's cleanup (a cancel of its run, then its retirement)",
            "an error whose data says what became of the helper",
            "its cleanup can still be under way or can have failed",
        ] {
            assert!(
                text.contains(needle),
                "the delegate tool's description does not say `{needle}`"
            );
        }
    }

    /// A completed turn is the call's answer whatever the helper's
    /// retirement does. The description says so, says what a result carries
    /// when that retirement was still under way, and that no other result
    /// has a `helper` field.
    #[test]
    fn the_delegate_description_says_that_a_completed_turn_is_always_answered_as_a_result() {
        let defs = build_tool_defs();
        let delegate = defs.iter().find(|d| d.name == "delegate").unwrap();
        let text = delegate.description.as_str();
        for needle in [
            "A helper whose turn completed is answered as a result whatever its retirement then \
             does",
            "the result also carries helper end_pending and a system_notice",
            "no other result has a helper field",
            "answers member_retired once the helper is gone",
            "you get no later notice of its end",
        ] {
            assert!(
                text.contains(needle),
                "the delegate tool's description does not say `{needle}`"
            );
        }
    }

    /// The notice of a result whose helper's retirement was still under way
    /// says that the retirement goes on without the call, and what the
    /// caller can do about the helper: the member tools with the ids when
    /// they reach the helper, and that they do not when the host's member
    /// tool audience hides the helper from the caller.
    #[test]
    fn a_result_whose_helpers_end_is_pending_says_what_the_caller_can_do() {
        let mob_id = MobId::from("implicit-example");
        let identity = AgentIdentity::from("helper-example");

        let shown =
            AgentMobToolSurface::delegate_result_end_pending_notice(&mob_id, &identity, true);
        for needle in [
            "goes on without this call",
            "mob_check_member with mob_id `implicit-example` and member_id `helper-example`",
            "answers member_retired once the helper is gone",
            "mob_retire_member with the same ids retires it if it stays",
        ] {
            assert!(shown.contains(needle), "{needle} missing from: {shown}");
        }

        let hidden =
            AgentMobToolSurface::delegate_result_end_pending_notice(&mob_id, &identity, false);
        for needle in [
            "goes on without this call",
            "mob_check_member and mob_retire_member do not reach the helper for this session",
            "mob_id `implicit-example` and member_id `helper-example` are for the host",
        ] {
            assert!(hidden.contains(needle), "{needle} missing from: {hidden}");
        }
        assert!(
            !hidden.contains("answers member_retired"),
            "a caller the helper is hidden from is not sent to the member tools: {hidden}"
        );
    }

    /// The usage text keeps its released line for `delegate` and says the
    /// same of an ended wait as the description: the cleanup is started,
    /// not promised.
    #[test]
    fn the_usage_text_says_that_an_ended_wait_starts_the_helpers_cleanup() {
        let text = AgentMobToolSurface::usage_instructions();
        assert!(
            text.contains(
                "- delegate: Run one exact bounded helper task in an implicit mob, then retire \
                 the helper"
            ),
            "the released line for delegate is kept: {text}"
        );
        assert!(
            !text.contains("(also when the wait ends without its result)"),
            "the usage text still says that an ended wait retires the helper: {text}"
        );
        assert!(
            text.contains(
                "(a wait that ends without its result starts the helper's cleanup; the error \
                 says what became of the helper)"
            ),
            "the usage text does not say what an ended wait does: {text}"
        );
    }

    /// A model is shown the description of `max_run_secs` in the tool's
    /// input schema. It says of an elapsed wait what the description of the
    /// tool says: the cleanup is started, and the error says what became of
    /// the helper.
    #[test]
    fn the_max_run_secs_argument_says_that_an_elapsed_wait_starts_the_helpers_cleanup() {
        let defs = build_tool_defs();
        let delegate = defs.iter().find(|d| d.name == "delegate").unwrap();
        let described = delegate.input_schema["properties"]["max_run_secs"]["description"]
            .as_str()
            .expect("the schema describes max_run_secs");
        let text = described.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            !text.contains("the helper is retired"),
            "the description of max_run_secs still says that the helper is retired: {text}"
        );
        for needle in [
            "the call starts the helper's cleanup (a cancel of its run, then its retirement)",
            "a typed error whose data says what became of the helper",
        ] {
            assert!(
                text.contains(needle),
                "the description of max_run_secs does not say `{needle}`: {text}"
            );
        }
    }

    #[test]
    fn test_delegate_requires_task() {
        let defs = build_tool_defs();
        let delegate = defs.iter().find(|d| d.name == "delegate").unwrap();
        let required = delegate.input_schema["required"].as_array().unwrap();
        assert!(required.iter().any(|v| v.as_str() == Some("task")));
        assert!(required.iter().any(|v| v.as_str() == Some("result_label")));
        assert!(
            required
                .iter()
                .any(|v| v.as_str() == Some("max_text_bytes"))
        );
    }

    #[test]
    fn delegate_schema_exposes_spawn_tooling_controls() {
        // The delegate input schema is derived from `DelegateArgs` via
        // `schema_for!`, so the spawn tooling controls follow the typed input.
        // It must therefore carry the schemars `$schema` marker and advertise
        // the typed `tooling` field as an optional property.
        let defs = build_tool_defs();
        let delegate = defs.iter().find(|d| d.name == "delegate").unwrap();
        assert!(
            delegate.input_schema.get("$schema").is_some(),
            "delegate schema must be derived via schema_for! (carrying $schema)"
        );
        assert!(
            delegate.input_schema["properties"].get("tooling").is_some(),
            "delegate schema must expose the typed tooling control field"
        );
        assert!(
            delegate.input_schema["properties"]
                .get("placement")
                .is_some(),
            "delegate schema must expose the typed placement field"
        );

        let spawn_member = defs
            .iter()
            .find(|definition| definition.name == "mob_spawn_member")
            .expect("mob_spawn_member tool definition");
        assert!(
            spawn_member.input_schema["properties"]
                .get("placement")
                .is_some(),
            "mob_spawn_member schema must expose the typed placement field"
        );
    }

    #[test]
    fn agent_spawn_args_parse_and_lower_wire_placement() {
        let delegate: DelegateArgs = serde_json::from_value(json!({
            "task": "review",
            "member_id": "reviewer",
            "result_label": "review_result",
            "max_text_bytes": 4096,
            "placement": "host-b-peer"
        }))
        .expect("delegate placement parses");
        assert_eq!(
            lower_wire_placement(delegate.placement)
                .as_ref()
                .map(HostId::as_str),
            Some("host-b-peer")
        );

        let spawn: SpawnMemberArgs = serde_json::from_value(json!({
            "mob_id": "mob-1",
            "profile": "worker",
            "member_id": "worker-1",
            "placement": "host-c-peer"
        }))
        .expect("mob spawn placement parses");
        assert_eq!(
            lower_wire_placement(spawn.placement)
                .as_ref()
                .map(HostId::as_str),
            Some("host-c-peer")
        );
    }

    #[test]
    fn mob_create_schema_exposes_definition_profile_shape() {
        // `MobCreateArgs::definition` is the typed deserialize owner; the schema
        // is generated from it (rows #32/#157) rather than a `json!` literal.
        let defs = build_tool_defs();
        let mob_create = defs.iter().find(|d| d.name == "mob_create").unwrap();
        assert!(
            mob_create.input_schema.get("$schema").is_some(),
            "mob_create schema must be derived via schema_for! (carrying $schema)"
        );
        let required = mob_create.input_schema["required"].as_array().unwrap();
        assert!(
            required.iter().any(|v| v.as_str() == Some("definition")),
            "mob_create schema must require the typed definition field"
        );
    }

    #[test]
    fn retained_archive_and_wrong_session_veto_a_factory_member_hint() {
        use meerkat_core::{PersistedSessionMetadataView, SessionLifecycleTerminal};

        let id = SessionId::new();
        let built = meerkat_core::MobMemberBinding {
            mob_id: "team".into(),
            role: "reviewer".into(),
            member: "one".into(),
        };
        let mut view = PersistedSessionMetadataView {
            session_id: id.clone(),
            session_metadata: None,
            lifecycle_terminal: None,
        };
        for fact in [None, Some(SessionLifecycleTerminal::Active)] {
            view.lifecycle_terminal = fact;
            assert_eq!(
                retained_tool_member_hint(&id, Some(&built), Some(&view)).unwrap(),
                Some(&built)
            );
        }
        view.lifecycle_terminal = Some(SessionLifecycleTerminal::Archived);
        for hint in [None, Some(&built)] {
            assert!(matches!(
                retained_tool_member_hint(&id, hint, Some(&view)),
                Err(ToolCallerLookupError::Unverified)
            ));
        }
        view.lifecycle_terminal = None;
        assert!(matches!(
            retained_tool_member_hint(&SessionId::new(), Some(&built), Some(&view)),
            Err(ToolCallerLookupError::Unverified)
        ));
    }

    #[test]
    fn retained_member_identity_must_agree_but_a_recorded_role_is_only_a_hint() {
        use meerkat_core::{MobMemberBinding, PersistedSessionMetadataView, SessionMetadata};

        let id = SessionId::new();
        let built = MobMemberBinding {
            mob_id: "team".into(),
            role: "reviewer".into(),
            member: "one".into(),
        };
        let stored = MobMemberBinding {
            role: "previous-role".into(),
            ..built.clone()
        };
        let view = PersistedSessionMetadataView {
            session_id: id.clone(),
            lifecycle_terminal: None,
            session_metadata: Some(SessionMetadata {
                model_fallback: None,
                schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
                model: "claude-haiku-5-5".into(),
                max_tokens: 4096,
                structured_output_retries: meerkat_core::config::default_structured_output_retries(
                ),
                provider: Provider::Anthropic,
                self_hosted_server_id: None,
                provider_params: None,
                tooling: meerkat_core::SessionTooling::default(),
                keep_alive: false,
                comms_name: None,
                peer_meta: None,
                realm_id: None,
                instance_id: None,
                backend: None,
                config_generation: None,
                auth_binding: None,
                mob_member_binding: Some(stored.clone()),
            }),
        };
        assert_eq!(
            retained_tool_member_hint(&id, None, Some(&view)).unwrap(),
            Some(&stored)
        );
        assert_eq!(
            retained_tool_member_hint(&id, Some(&built), Some(&view)).unwrap(),
            Some(&built)
        );
        for different in [
            MobMemberBinding {
                mob_id: "another-team".into(),
                ..built.clone()
            },
            MobMemberBinding {
                member: "two".into(),
                ..built
            },
        ] {
            assert!(matches!(
                retained_tool_member_hint(&id, Some(&different), Some(&view)),
                Err(ToolCallerLookupError::Unverified)
            ));
        }
    }

    #[tokio::test]
    async fn an_empty_hosted_roster_does_not_establish_the_tool_callers_owner() {
        use crate::MemberLookupBinding;

        let surface = AgentMobToolSurface::new(
            MobMcpState::new_in_memory(),
            None,
            create_only_authority(),
            "claude-haiku-5-5".into(),
            SessionId::new(),
            None,
            None,
            None,
        );
        let raw = serde_json::value::RawValue::from_string("{}".into()).unwrap();
        let call = ToolCallView {
            id: "c",
            name: "council",
            args: &raw,
        };
        let member = meerkat_core::MobMemberBinding {
            mob_id: "elsewhere".into(),
            role: "reviewer".into(),
            member: "one".into(),
        };
        // An empty read of the rosters is no caller: for a session nothing
        // names a member of it is no answer, and for a member it is a seat
        // that was not found.
        assert!(matches!(
            surface
                .seated_tool_caller(MemberLookupBinding::Unavailable)
                .await,
            Ok(None)
        ));
        assert!(matches!(
            surface
                .seated_tool_caller(MemberLookupBinding::Member(&member))
                .await,
            Err(ToolCallerLookupError::Unverified)
        ));
        assert!(matches!(
            surface.tool_caller().await,
            Err(ToolCallerLookupError::Unverified)
        ));
        let error = surface.tool_names_beyond_own_profile().await.unwrap_err();
        assert!(ceiling_not_known(&error), "{error:?}");
        // A missing session on a public constructor supplied no fact about
        // membership. In particular its Standalone snapshot context is not one.
        assert_eq!(
            surface
                .ensure_council_source_restriction_admits(call, &[])
                .await
                .unwrap_err()
                .to_error_payload(),
            ToolError::access_denied("council").to_error_payload()
        );
    }

    #[tokio::test]
    async fn test_dispatch_unknown_tool_returns_not_found() {
        let state = MobMcpState::new_in_memory();
        let surface = AgentMobToolSurface::new(
            state,
            None,
            create_only_authority(),
            "claude-sonnet-4-5".to_string(),
            SessionId::new(),
            None,
            None,
            None,
        );

        let args_raw = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        let call = ToolCallView {
            id: "test-1",
            name: "unknown_tool",
            args: &args_raw,
        };

        // Guard the concrete dispatcher future itself. Large-stack CI lanes
        // can otherwise mask a compiler-generated aggregate branch frame.
        let context = meerkat_core::ToolDispatchContext::default();
        let dispatch_future = surface.dispatch_with_context_stack_bounded(call, &context, None);
        let dispatch_future_size = std::mem::size_of_val(&dispatch_future);
        assert!(
            dispatch_future_size <= 1024,
            "agent mob dispatcher future grew beyond its stack budget: {dispatch_future_size} bytes"
        );
        drop(dispatch_future);

        let result = surface.dispatch(call).await;
        assert!(matches!(result, Err(ToolError::NotFound { .. })));
    }

    #[tokio::test]
    async fn test_build_mob_tools_returns_empty_surface_without_operator_capabilities() {
        let state = MobMcpState::new_in_memory();
        let factory = AgentMobToolSurfaceFactory::new(state);
        let dispatcher = factory
            .build_mob_tools(meerkat_core::service::MobToolsBuildArgs {
                session_id: SessionId::new(),
                model: "claude-sonnet-4-5".to_string(),
                provider: meerkat_core::Provider::Anthropic,
                self_hosted_server_id: None,
                authority_context: None,
                effective_authority: None,
                comms_name: None,
                comms_runtime: None,
                snapshot_context: meerkat_core::service::MobToolSnapshotContext::Standalone,
                tool_discovery: meerkat_core::ToolDiscovery::default(),
            })
            .await
            .expect("build_mob_tools");

        assert!(
            dispatcher.tools().is_empty(),
            "ambient mob enablement must not surface operator tools without runtime-injected capabilities"
        );
    }

    #[tokio::test]
    async fn test_build_mob_tools_rejects_deserialized_operator_authority_projection() {
        let state = MobMcpState::new_in_memory();
        let factory = AgentMobToolSurfaceFactory::new(state);
        let authority_projection: MobToolAuthorityContext =
            serde_json::from_value(serde_json::to_value(create_only_authority()).unwrap()).unwrap();
        assert!(!authority_projection.is_generated_authority_context());

        let dispatcher = factory
            .build_mob_tools(meerkat_core::service::MobToolsBuildArgs {
                session_id: SessionId::new(),
                model: "claude-sonnet-4-5".to_string(),
                provider: meerkat_core::Provider::Anthropic,
                self_hosted_server_id: None,
                authority_context: Some(authority_projection),
                effective_authority: None,
                comms_name: None,
                comms_runtime: None,
                snapshot_context: meerkat_core::service::MobToolSnapshotContext::Standalone,
                tool_discovery: meerkat_core::ToolDiscovery::default(),
            })
            .await
            .expect("build_mob_tools");

        assert!(
            dispatcher.tools().is_empty(),
            "deserialized mob authority projection must not surface operator tools"
        );
    }

    #[tokio::test]
    async fn test_build_mob_tools_does_not_widen_scope_from_bridge_session_owned_mobs() {
        let state = MobMcpState::new_in_memory();
        let factory = AgentMobToolSurfaceFactory::new(Arc::clone(&state));
        let session_id = SessionId::new();
        let definition = sample_definition("owned-without-scope");
        let mob_id = state
            .mob_create_definition_with_owner_bridge_session(
                definition,
                session_id.clone(),
                true,
                false,
            )
            .await
            .expect("create explicit mob");

        let dispatcher = factory
            .build_mob_tools(meerkat_core::service::MobToolsBuildArgs {
                session_id,
                model: "claude-sonnet-4-5".to_string(),
                provider: meerkat_core::Provider::Anthropic,
                self_hosted_server_id: None,
                authority_context: Some(create_only_authority()),
                effective_authority: None,
                comms_name: None,
                comms_runtime: None,
                snapshot_context: meerkat_core::service::MobToolSnapshotContext::Standalone,
                tool_discovery: meerkat_core::ToolDiscovery::default(),
            })
            .await
            .expect("build_mob_tools");

        let list_args = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        let list_result = dispatcher
            .dispatch(ToolCallView {
                id: "list-owned",
                name: "mob_list",
                args: &list_args,
            })
            .await
            .expect("mob_list should still succeed");
        let listed: serde_json::Value =
            serde_json::from_str(&list_result.result.text_content()).unwrap();
        assert_eq!(
            listed["mobs"],
            json!([]),
            "bridge-session-owned mobs must not be widened into scope during rebuild"
        );

        let members_args =
            serde_json::value::RawValue::from_string(json!({ "mob_id": mob_id }).to_string())
                .unwrap();
        let members_error = dispatcher
            .dispatch(ToolCallView {
                id: "members-owned",
                name: "mob_list_members",
                args: &members_args,
            })
            .await
            .expect_err("owned mobs still require reinjected exact scope");
        assert!(matches!(members_error, ToolError::AccessDenied { .. }));
    }

    #[tokio::test]
    async fn test_build_mob_tools_does_not_mutate_implicit_mob_and_surface_reconciles_on_demand() {
        let state = MobMcpState::new_in_memory();
        let factory = AgentMobToolSurfaceFactory::new(Arc::clone(&state));
        let session_id = SessionId::new();
        let session_key = session_id.to_string();
        let stale_mob_id = state
            .get_or_create_implicit_mob_for_bridge_session(&session_key, "claude-sonnet-4-5")
            .await
            .expect("create stale implicit mob");

        let _dispatcher = factory
            .build_mob_tools(meerkat_core::service::MobToolsBuildArgs {
                session_id,
                model: "gpt-5.4".to_string(),
                provider: meerkat_core::Provider::OpenAI,
                self_hosted_server_id: None,
                authority_context: Some(create_only_authority()),
                effective_authority: None,
                comms_name: None,
                comms_runtime: None,
                snapshot_context: meerkat_core::service::MobToolSnapshotContext::Standalone,
                tool_discovery: meerkat_core::ToolDiscovery::default(),
            })
            .await
            .expect("build_mob_tools");

        assert_eq!(
            state
                .find_implicit_mob_for_bridge_session(&session_key)
                .await,
            Some(stale_mob_id.clone()),
            "surface building must not own implicit-mob reconciliation"
        );
        let stale_handle = state
            .handle_for(&stale_mob_id)
            .await
            .expect("stale implicit mob should still exist after build");
        assert_eq!(
            stale_handle
                .definition()
                .profiles
                .get(&ProfileName::from("delegate"))
                .expect("delegate profile")
                .as_inline()
                .unwrap()
                .model,
            "claude-sonnet-4-5"
        );

        let surface = AgentMobToolSurface::new(
            Arc::clone(&state),
            Some(stale_mob_id.clone()),
            create_only_authority(),
            "gpt-5.4".to_string(),
            SessionId::parse(&session_key).expect("session_id"),
            None,
            None,
            None,
        );
        let (reconciled_mob_id, created) = surface
            .ensure_implicit_mob()
            .await
            .expect("surface should reconcile the implicit mob on demand");

        assert!(
            created,
            "on-demand surface reconciliation should report a fresh implicit mob when the model changes"
        );
        assert_eq!(
            reconciled_mob_id, stale_mob_id,
            "implicit mob ids stay stable while the runtime refreshes their definition"
        );
        let reconciled_handle = state
            .handle_for(&reconciled_mob_id)
            .await
            .expect("reconciled implicit mob must exist");
        assert_eq!(
            reconciled_handle
                .definition()
                .profiles
                .get(&ProfileName::from("delegate"))
                .expect("delegate profile")
                .as_inline()
                .unwrap()
                .model,
            "gpt-5.4"
        );
    }

    #[tokio::test]
    async fn test_mob_list_empty() {
        let state = MobMcpState::new_in_memory();
        let surface = AgentMobToolSurface::new(
            state,
            None,
            create_only_authority(),
            "claude-sonnet-4-5".to_string(),
            SessionId::new(),
            None,
            None,
            None,
        );

        let args_raw = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        let call = ToolCallView {
            id: "test-1",
            name: "mob_list",
            args: &args_raw,
        };
        let result = surface.dispatch(call).await.unwrap();
        let parsed: serde_json::Value =
            serde_json::from_str(&result.result.text_content()).unwrap();
        assert_eq!(parsed["mobs"], json!([]));
    }

    #[tokio::test]
    async fn test_create_only_authority_grants_exact_scope_for_new_explicit_mob() {
        let state = MobMcpState::new_in_memory();
        let session_id = SessionId::new();
        let expected_session_id = session_id.to_string();
        let surface = AgentMobToolSurface::new(
            Arc::clone(&state),
            None,
            create_only_authority(),
            "claude-sonnet-4-5".to_string(),
            session_id,
            None,
            None,
            None,
        );

        let create_args = serde_json::value::RawValue::from_string(
            json!({
                "definition": {
                    "id": "created-by-create-only",
                    "profiles": {
                        "worker": {
                            "model": "claude-sonnet-4-5",
                            "tools": { "comms": true },
                            "peer_description": "worker",
                            "runtime_mode": "turn_driven"
                        }
                    }
                }
            })
            .to_string(),
        )
        .unwrap();
        // Internal lifecycle fields are not part of the public definition
        // contract, so a caller cannot even ask for a faux implicit mob.
        let faux_implicit = serde_json::value::RawValue::from_string(
            json!({
                "definition": {
                    "id": "faux-implicit",
                    "profiles": { "worker": { "model": "claude-sonnet-4-5" } },
                    "is_implicit": true,
                    "session_cleanup_policy": "manual"
                }
            })
            .to_string(),
        )
        .unwrap();
        let refused = surface
            .dispatch(ToolCallView {
                id: "create-0",
                name: "mob_create",
                args: &faux_implicit,
            })
            .await
            .expect_err("internal definition fields are refused");
        assert!(
            matches!(refused, ToolError::InvalidArguments { .. }),
            "{refused:?}"
        );
        assert!(
            state
                .handle_for(&MobId::from("faux-implicit"))
                .await
                .is_err()
        );
        let create_result = surface
            .dispatch(ToolCallView {
                id: "create-1",
                name: "mob_create",
                args: &create_args,
            })
            .await
            .expect("create-only authority should allow mob_create");
        let created: serde_json::Value =
            serde_json::from_str(&create_result.result.text_content()).unwrap();
        let mob_id = created["mob_id"].as_str().expect("mob_id").to_string();

        assert!(
            state
                .handle_for(&MobId::from(mob_id.as_str()))
                .await
                .is_ok(),
            "mob_create should still create the mob"
        );
        let created_handle = state
            .handle_for(&MobId::from(mob_id.as_str()))
            .await
            .expect("created mob handle");
        let owner_authority = created_handle
            .owner_bridge_session_lifecycle_authority()
            .expect("created mob owner bridge authority");
        assert_eq!(
            owner_authority.bridge_session_id.to_string(),
            expected_session_id,
            "mob_create must rebind bridge-session indexing to the current owner bridge session"
        );
        assert!(
            owner_authority.destroy_on_owner_archive,
            "mob_create must set explicit bridge-session-scoped cleanup truth"
        );
        assert!(
            !owner_authority.implicit_delegation_mob,
            "mob_create must not allow callers to mint faux implicit mobs"
        );

        // mob_create should return a generated replacement context for the
        // turn owner to merge into canonical session authority.
        assert_eq!(
            create_result.session_effects.len(),
            1,
            "mob_create should emit exactly one session effect"
        );
        match &create_result.session_effects[0] {
            meerkat_core::SessionEffect::ReplaceMobToolAuthorityContext { authority_context } => {
                assert!(
                    authority_context.can_manage_mob(&mob_id, created_handle.incarnation()),
                    "mob_create replacement authority should manage the created mob_id"
                );
            }
            other => panic!("unexpected mob_create session effect: {other:?}"),
        }
    }

    /// After a restart a session's persisted operator authority binds no
    /// mob: the factory refuses the persisted context and the session gets a
    /// fresh create-only one, so the grant its `mob_create` returned is gone.
    /// A fresh create-only surface for the creating session stands for that
    /// restarted session here. The creator's manage grant is re-derived from
    /// the mob's creation record (`MobProvenance::OperatorSession` naming
    /// the session): the creator lists and manages the mob it created, while
    /// another session gets nothing, and neither does the creator over a mob
    /// the host created, nor the creator once its operator removed its create
    /// capability.
    #[tokio::test]
    async fn a_creator_session_manages_its_mob_again_after_a_restart() {
        let state = MobMcpState::new_in_memory();
        let creator = SessionId::new();
        let surface_for = |session_id: SessionId| {
            AgentMobToolSurface::new(
                Arc::clone(&state),
                None,
                create_only_authority(),
                "claude-sonnet-4-5".to_string(),
                session_id,
                None,
                None,
                None,
            )
        };
        let listed = |surface: AgentMobToolSurface| async move {
            let args = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
            let result = surface
                .dispatch(ToolCallView {
                    id: "list-1",
                    name: "mob_list",
                    args: &args,
                })
                .await
                .expect("mob_list");
            let parsed: serde_json::Value =
                serde_json::from_str(&result.result.text_content()).unwrap();
            parsed["mobs"]
                .as_array()
                .expect("mobs")
                .iter()
                .map(|mob| mob["mob_id"].as_str().expect("mob_id").to_string())
                .collect::<Vec<_>>()
        };
        let create_args = serde_json::value::RawValue::from_string(
            json!({
                "definition": {
                    "id": "created-before-restart",
                    "profiles": {
                        "worker": {
                            "model": "claude-sonnet-4-5",
                            "tools": { "comms": true },
                            "peer_description": "worker",
                            "runtime_mode": "turn_driven"
                        }
                    }
                }
            })
            .to_string(),
        )
        .unwrap();
        let created = surface_for(creator.clone())
            .dispatch(ToolCallView {
                id: "create-1",
                name: "mob_create",
                args: &create_args,
            })
            .await
            .expect("create-only authority allows mob_create");
        let created: serde_json::Value =
            serde_json::from_str(&created.result.text_content()).unwrap();
        let mob_id = MobId::from(created["mob_id"].as_str().expect("mob_id"));
        assert_eq!(
            state
                .handle_for(&mob_id)
                .await
                .expect("created mob handle")
                .provenance()
                .await
                .expect("provenance"),
            meerkat_mob::MobProvenance::OperatorSession {
                session_id: creator.clone()
            },
            "the record names the creating session"
        );
        let host_mob = state
            .mob_create_definition(sample_definition("host-created-mob"))
            .await
            .expect("create a host mob");

        let restarted = surface_for(creator.clone());
        restarted
            .ensure_mob_scope_authority("mob_status", &mob_id)
            .await
            .expect("the creator manages the mob it created after a restart");
        // The operator removed the session's create capability before the
        // restart: the creator's grant is not re-derived.
        let without_create = AgentMobToolSurface::new(
            Arc::clone(&state),
            None,
            meerkat_runtime::mob_operator_authority::set_create_authority(
                &create_only_authority(),
                false,
            )
            .expect("generated mob authority should disable create scope"),
            "claude-sonnet-4-5".to_string(),
            creator.clone(),
            None,
            None,
            None,
        );
        assert!(matches!(
            without_create
                .ensure_mob_scope_authority("mob_status", &mob_id)
                .await,
            Err(ToolError::AccessDenied { .. })
        ));
        assert!(matches!(
            restarted
                .ensure_mob_scope_authority("mob_status", &host_mob)
                .await,
            Err(ToolError::AccessDenied { .. })
        ));
        assert_eq!(
            listed(surface_for(creator.clone())).await,
            vec![mob_id.to_string()]
        );

        let other = surface_for(SessionId::new());
        assert!(matches!(
            other
                .ensure_mob_scope_authority("mob_status", &mob_id)
                .await,
            Err(ToolError::AccessDenied { .. })
        ));
        assert!(listed(surface_for(SessionId::new())).await.is_empty());
    }

    /// The rebuild after a restart (`build_mob_tools` with the fresh
    /// create-only authority) gives a session back the manage grant of the
    /// mob it created with its own `mob_create`, whose creation record at the
    /// mob's current incarnation names it (`MobProvenance::OperatorSession`),
    /// and nothing else: a mob the host created for the session
    /// (`MobProvenance::Session`, owned but not created by it) stays out of
    /// its scope, and so does a mob the session created whose id the host
    /// re-created after a destroy, since the record of the earlier
    /// incarnation proves nothing for the current one.
    #[tokio::test]
    async fn a_rebuilt_session_regains_manage_only_over_the_mob_its_own_create_made() {
        let state = MobMcpState::new_in_memory();
        let factory = AgentMobToolSurfaceFactory::new(Arc::clone(&state));
        let session_id = SessionId::new();
        let before_restart = AgentMobToolSurface::new(
            Arc::clone(&state),
            None,
            create_only_authority(),
            "claude-sonnet-4-5".to_string(),
            session_id.clone(),
            None,
            None,
            None,
        );
        let create = |mob_id: &'static str| {
            let surface = &before_restart;
            async move {
                let args = serde_json::value::RawValue::from_string(
                    json!({
                        "definition": {
                            "id": mob_id,
                            "profiles": {
                                "worker": {
                                    "model": "claude-sonnet-4-5",
                                    "tools": { "comms": true },
                                    "peer_description": "worker",
                                    "runtime_mode": "turn_driven"
                                }
                            }
                        }
                    })
                    .to_string(),
                )
                .unwrap();
                let created = surface
                    .dispatch(ToolCallView {
                        id: "create-own",
                        name: "mob_create",
                        args: &args,
                    })
                    .await
                    .expect("create-only authority allows mob_create");
                let created: serde_json::Value =
                    serde_json::from_str(&created.result.text_content()).unwrap();
                MobId::from(created["mob_id"].as_str().expect("mob_id"))
            }
        };
        let created = create("created-by-session").await;
        let owned = state
            .mob_create_definition_with_owner_bridge_session(
                sample_definition("owned-by-session"),
                session_id.clone(),
                true,
                false,
            )
            .await
            .expect("the host creates a mob for the session");
        assert_eq!(
            state
                .handle_for(&owned)
                .await
                .expect("owned mob handle")
                .provenance()
                .await
                .expect("provenance"),
            meerkat_mob::MobProvenance::Session {
                session_id: session_id.clone()
            },
            "the host's create names the session as its caller, not as its creator"
        );
        let recreated = create("recreated-by-host").await;
        let earlier = state
            .handle_for(&recreated)
            .await
            .expect("handle of the session's create");
        assert!(
            state
                .session_is_recorded_creator(&earlier, &session_id)
                .await
        );
        state
            .mob_destroy_unchecked(&recreated)
            .await
            .expect("destroy the session's mob");
        state
            .mob_create_definition(sample_definition("recreated-by-host"))
            .await
            .expect("the host re-creates the id");
        let current = state
            .handle_for(&recreated)
            .await
            .expect("handle of the host's create");
        assert_ne!(current.incarnation(), earlier.incarnation());
        assert!(
            !state
                .session_is_recorded_creator(&current, &session_id)
                .await,
            "the session's record of the earlier incarnation proves nothing for the current one"
        );

        let rebuilt = factory
            .build_mob_tools(meerkat_core::service::MobToolsBuildArgs {
                session_id,
                model: "claude-sonnet-4-5".to_string(),
                provider: meerkat_core::Provider::Anthropic,
                self_hosted_server_id: None,
                authority_context: Some(create_only_authority()),
                effective_authority: None,
                comms_name: None,
                comms_runtime: None,
                snapshot_context: meerkat_core::service::MobToolSnapshotContext::Standalone,
                tool_discovery: meerkat_core::ToolDiscovery::default(),
            })
            .await
            .expect("build_mob_tools");
        let list_args = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        let listed = rebuilt
            .dispatch(ToolCallView {
                id: "list-after-restart",
                name: "mob_list",
                args: &list_args,
            })
            .await
            .expect("mob_list");
        let listed: serde_json::Value =
            serde_json::from_str(&listed.result.text_content()).unwrap();
        let listed = listed["mobs"]
            .as_array()
            .expect("mobs")
            .iter()
            .map(|mob| mob["mob_id"].as_str().expect("mob_id").to_string())
            .collect::<Vec<_>>();
        assert_eq!(listed, vec![created.to_string()]);
        let members_of = |mob_id: &MobId| {
            let rebuilt = &rebuilt;
            let args =
                serde_json::value::RawValue::from_string(json!({ "mob_id": mob_id }).to_string())
                    .unwrap();
            async move {
                rebuilt
                    .dispatch(ToolCallView {
                        id: "members-after-restart",
                        name: "mob_list_members",
                        args: &args,
                    })
                    .await
            }
        };
        members_of(&created)
            .await
            .expect("the creator manages the mob its own create made");
        assert!(matches!(
            members_of(&owned).await,
            Err(ToolError::AccessDenied { .. })
        ));
        assert!(matches!(
            members_of(&recreated).await,
            Err(ToolError::AccessDenied { .. })
        ));
    }

    /// An agent's `mob_create` names the calling session to the host's create
    /// hook whatever the model's definition holds: a model cannot drop the
    /// owner session, and an id spelled like the session's implicit
    /// delegation mob does not make the mob one.
    #[tokio::test]
    async fn mob_create_names_its_owner_session_to_the_before_create_hook() {
        let state = MobMcpState::new_in_memory();
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorder = Arc::clone(&asked);
        state
            .set_before_create(Arc::new(move |request: crate::MobCreateRequest| {
                recorder
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(request);
                Box::pin(async { Ok(()) })
            }))
            .expect("bind the create hook");
        let session_id = SessionId::new();
        let surface = AgentMobToolSurface::new(
            Arc::clone(&state),
            None,
            create_only_authority(),
            "claude-sonnet-4-5".to_string(),
            session_id.clone(),
            None,
            None,
            None,
        );
        let claimed = format!("implicit-{session_id}");
        let create_args = serde_json::value::RawValue::from_string(
            json!({
                "definition": {
                    "id": claimed,
                    "profiles": {
                        "worker": {
                            "model": "claude-sonnet-4-5",
                            "tools": { "comms": true },
                            "peer_description": "worker",
                            "runtime_mode": "turn_driven"
                        }
                    }
                }
            })
            .to_string(),
        )
        .unwrap();
        surface
            .dispatch(ToolCallView {
                id: "claim-implicit-1",
                name: "mob_create",
                args: &create_args,
            })
            .await
            .expect("the hook admits the create");
        assert_eq!(
            *asked
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            vec![crate::MobCreateRequest {
                mob_id: MobId::from(claimed.as_str()),
                owner_bridge_session_id: Some(session_id),
                implicit_delegation_mob: false,
                council: None,
            }]
        );
    }

    /// An agent's `mob_create` cannot make its mob a temporary council's or
    /// name a convener. Keys that claim one beside the definition are no
    /// arguments of the tool and change nothing the create hook is told;
    /// inside the definition they are refused before the hook is asked.
    #[tokio::test]
    async fn mob_create_cannot_claim_a_council_or_a_convener() {
        let state = MobMcpState::new_in_memory();
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorder = Arc::clone(&asked);
        state
            .set_before_create(Arc::new(move |request: crate::MobCreateRequest| {
                recorder
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(request);
                Box::pin(async { Ok(()) })
            }))
            .expect("bind the create hook");
        let session_id = SessionId::new();
        let surface = AgentMobToolSurface::new(
            Arc::clone(&state),
            None,
            create_only_authority(),
            "claude-sonnet-4-5".to_string(),
            session_id.clone(),
            None,
            None,
            None,
        );
        let claimed_session = SessionId::new();
        let claim = json!({
            "council_id": "claimed-council",
            "convener_session_id": claimed_session,
        });
        let definition = |id: &str| {
            json!({
                "id": id,
                "profiles": {
                    "worker": {
                        "model": "claude-sonnet-4-5",
                        "tools": { "comms": true },
                        "peer_description": "worker",
                        "runtime_mode": "turn_driven"
                    }
                }
            })
        };

        let beside = serde_json::value::RawValue::from_string(
            json!({
                "definition": definition("claims-beside-the-definition"),
                "council": claim,
                "convener": { "session_id": claimed_session },
                "convener_session_id": claimed_session,
            })
            .to_string(),
        )
        .unwrap();
        surface
            .dispatch(ToolCallView {
                id: "claim-beside-1",
                name: "mob_create",
                args: &beside,
            })
            .await
            .expect("keys beside the definition are no arguments of the tool");

        for (index, key) in ["council", "convener", "convener_session_id"]
            .into_iter()
            .enumerate()
        {
            let mut claiming = definition(&format!("claims-inside-the-definition-{index}"));
            claiming[key] = claim.clone();
            let inside = serde_json::value::RawValue::from_string(
                json!({ "definition": claiming }).to_string(),
            )
            .unwrap();
            let refused = surface
                .dispatch(ToolCallView {
                    id: "claim-inside-1",
                    name: "mob_create",
                    args: &inside,
                })
                .await
                .expect_err("a definition holds no such key");
            assert!(
                matches!(refused, ToolError::InvalidArguments { .. }),
                "{key}: {refused:?}"
            );
        }

        assert_eq!(
            *asked
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            vec![crate::MobCreateRequest {
                mob_id: MobId::from("claims-beside-the-definition"),
                owner_bridge_session_id: Some(session_id),
                implicit_delegation_mob: false,
                council: None,
            }]
        );
    }

    /// Gate for remediation row #211: `mob_create` must produce the durable
    /// create outcome and the operator grant as a single atomic effect bundle,
    /// with the grant bound to the mob the create built (the intended
    /// definition id at the incarnation it started). There must be no split
    /// where the mob exists in storage but no grant effect is present, or
    /// where the grant manages a different mob than the one created.
    #[tokio::test]
    async fn mob_create_grant_is_atomic_with_create_outcome() {
        let state = MobMcpState::new_in_memory();
        let session_id = SessionId::new();
        let surface = AgentMobToolSurface::new(
            Arc::clone(&state),
            None,
            create_only_authority(),
            "claude-sonnet-4-5".to_string(),
            session_id,
            None,
            None,
            None,
        );

        let intended_id = "atomic-grant-mob";
        let create_args = serde_json::value::RawValue::from_string(
            json!({
                "definition": {
                    "id": intended_id,
                    "profiles": {
                        "worker": {
                            "model": "claude-sonnet-4-5",
                            "tools": { "comms": true },
                            "peer_description": "worker",
                            "runtime_mode": "turn_driven"
                        }
                    }
                }
            })
            .to_string(),
        )
        .unwrap();

        let create_result = surface
            .dispatch(ToolCallView {
                id: "atomic-1",
                name: "mob_create",
                args: &create_args,
            })
            .await
            .expect("mob_create should succeed");

        let created: serde_json::Value =
            serde_json::from_str(&create_result.result.text_content()).unwrap();
        let created_mob_id = created["mob_id"].as_str().expect("mob_id");
        assert_eq!(
            created_mob_id, intended_id,
            "created mob id must equal the intended definition id"
        );

        // The mob exists in storage; the grant effect MUST be present in the
        // same outcome bundle (no mutation-lands-then-grant-lands window).
        assert!(
            state.handle_for(&MobId::from(intended_id)).await.is_ok(),
            "mob_create must create the mob in storage"
        );
        assert_eq!(
            create_result.session_effects.len(),
            1,
            "mob_create must emit exactly one grant effect alongside the create outcome"
        );
        match &create_result.session_effects[0] {
            meerkat_core::SessionEffect::ReplaceMobToolAuthorityContext { authority_context } => {
                assert!(
                    authority_context.can_manage_mob(
                        intended_id,
                        live_incarnation(&state, &MobId::from(intended_id))
                            .await
                            .incarnation()
                    ),
                    "the atomic grant must manage the same mob that was created"
                );
            }
            other => panic!("unexpected mob_create session effect: {other:?}"),
        }
    }

    /// The delegate acts on, and grants over, only its session's own
    /// implicit mob: the mob whose owner-bridge record marks it implicit and
    /// names the session. A mob created under another session's implicit id,
    /// a session's explicit mob and a host mob are none of that.
    #[tokio::test]
    async fn the_delegate_guard_accepts_only_the_sessions_own_implicit_mob() {
        let state = MobMcpState::new_in_memory();
        let owner = SessionId::new();
        let other = SessionId::new();

        let (implicit_id, created) = state
            .ensure_implicit_mob_for_model(&owner.to_string(), "claude-sonnet-4-5", None)
            .await
            .expect("create the implicit mob");
        assert!(created);
        let implicit = state
            .handle_for(&implicit_id)
            .await
            .expect("implicit mob handle");
        assert!(AgentMobToolSurface::is_implicit_mob_of(&implicit, &owner));
        assert!(!AgentMobToolSurface::is_implicit_mob_of(&implicit, &other));

        // Another session's create under a third session's implicit id.
        let squatted_session = SessionId::new();
        let squatted_id = state
            .mob_create_definition_with_owner_bridge_session(
                sample_definition(&format!("implicit-{squatted_session}")),
                other.clone(),
                true,
                false,
            )
            .await
            .expect("create a mob under another session's implicit id");
        let squatted = state
            .handle_for(&squatted_id)
            .await
            .expect("squatted mob handle");
        assert!(!AgentMobToolSurface::is_implicit_mob_of(
            &squatted,
            &squatted_session
        ));
        assert!(!AgentMobToolSurface::is_implicit_mob_of(&squatted, &other));

        let explicit_id = state
            .mob_create_definition_with_owner_bridge_session(
                sample_definition("owner-explicit"),
                owner.clone(),
                true,
                false,
            )
            .await
            .expect("create the owner's explicit mob");
        let explicit = state
            .handle_for(&explicit_id)
            .await
            .expect("explicit mob handle");
        assert!(!AgentMobToolSurface::is_implicit_mob_of(&explicit, &owner));

        let host_id = state
            .mob_create_definition(sample_definition("host-mob"))
            .await
            .expect("create a host mob");
        let host = state.handle_for(&host_id).await.expect("host mob handle");
        assert!(!AgentMobToolSurface::is_implicit_mob_of(&host, &owner));
    }

    fn apply_authority_effects(
        authority: &std::sync::RwLock<MobToolAuthorityContext>,
        effects: Vec<meerkat_core::SessionEffect>,
    ) {
        for effect in effects {
            if let meerkat_core::SessionEffect::ReplaceMobToolAuthorityContext {
                authority_context,
            } = effect
            {
                *authority
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = authority_context;
            }
        }
    }

    /// A surface built with its agent's resolved provider route names it on
    /// the implicit mob it creates, so a model outside the catalog
    /// delegates. A surface built without one (the public constructors)
    /// names the model alone, which such a model does not validate with.
    #[tokio::test]
    async fn the_implicit_mob_runs_on_the_surface_agents_provider_route() {
        let state = MobMcpState::new_in_memory();
        let session_id = SessionId::new();
        let model = "realm-gateway-model";
        let surface = AgentMobToolSurface::new_with_effective_authority_and_policy_source(
            Arc::clone(&state),
            None,
            Arc::new(std::sync::RwLock::new(create_only_authority())),
            ParentToolAccessPolicySource::LegacySessionMetadata,
            model.to_string(),
            Some(meerkat_core::Provider::SelfHosted),
            Some("local".to_string()),
            session_id.clone(),
            None,
            None,
            None,
            meerkat_core::service::MobToolSnapshotContext::Standalone,
        );
        let (mob_id, created) = surface
            .ensure_implicit_mob()
            .await
            .expect("the implicit mob on the agent's route");
        assert!(created);
        let handle = state
            .handle_for(&mob_id)
            .await
            .expect("implicit mob handle");
        assert_eq!(
            *handle.definition(),
            MobDefinition::implicit_with_provider(
                &session_id.to_string(),
                model,
                Some(meerkat_core::Provider::SelfHosted),
                Some("local".to_string())
            )
        );

        let without_route = AgentMobToolSurface::new(
            Arc::clone(&state),
            None,
            create_only_authority(),
            model.to_string(),
            SessionId::new(),
            None,
            None,
            None,
        );
        let error = without_route
            .ensure_implicit_mob()
            .await
            .expect_err("without the agent's provider the model does not validate");
        assert!(error.to_string().contains(model), "{error}");
    }

    /// A model change replaces the session's implicit mob with a new
    /// incarnation, and the delegate grant moves to it: the replaced
    /// incarnation leaves scope.
    #[tokio::test]
    async fn a_model_change_rebinds_the_delegate_grant_to_the_replacement_implicit_mob() {
        let state = MobMcpState::new_in_memory();
        let session_id = SessionId::new();
        let authority = Arc::new(std::sync::RwLock::new(create_only_authority()));
        let surface = |model: &str| {
            AgentMobToolSurface::new_with_effective_authority(
                Arc::clone(&state),
                None,
                Arc::clone(&authority),
                model.to_string(),
                session_id.clone(),
                None,
                None,
                None,
                meerkat_core::service::MobToolSnapshotContext::Standalone,
            )
        };

        let first = surface("claude-sonnet-4-5");
        let (mob_id, created) = first
            .ensure_implicit_mob()
            .await
            .expect("the first delegate creates the implicit mob");
        assert!(created);
        let first_handle = first
            .bound_handle(&mob_id)
            .await
            .expect("implicit mob handle");
        assert!(AgentMobToolSurface::is_implicit_mob_of(
            &first_handle,
            &session_id
        ));
        let first_incarnation = first_handle.incarnation();
        apply_authority_effects(
            &authority,
            first
                .implicit_mob_grant_effects("delegate", &mob_id, &first_handle)
                .expect("the first grant"),
        );
        drop(first_handle);
        assert!(
            authority
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .can_manage_mob(mob_id.as_str(), first_incarnation)
        );

        let replacing = surface("gpt-5.4");
        let (replaced_id, created) = replacing
            .ensure_implicit_mob()
            .await
            .expect("a model change replaces the implicit mob");
        assert!(created, "the replacement is a new implicit mob");
        assert_eq!(replaced_id, mob_id);
        let replacement = replacing
            .bound_handle(&mob_id)
            .await
            .expect("replacement implicit mob handle");
        let replacement_incarnation = replacement.incarnation();
        assert_ne!(replacement_incarnation, first_incarnation);
        apply_authority_effects(
            &authority,
            replacing
                .implicit_mob_grant_effects("delegate", &mob_id, &replacement)
                .expect("the replacement grant"),
        );

        let authority = authority
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(authority.can_manage_mob(mob_id.as_str(), replacement_incarnation));
        assert!(!authority.can_manage_mob(mob_id.as_str(), first_incarnation));
        assert_eq!(
            authority.mob_incarnations().get(mob_id.as_str()),
            Some(&replacement_incarnation)
        );
    }

    /// A delegate returns manage scope over exactly its session's implicit
    /// mob at the incarnation it runs at: when the delegate creates the mob,
    /// and when a rebuilt surface of the session (whose authority holds no
    /// grant from before) finds the mob in place.
    #[tokio::test]
    async fn delegate_grants_manage_scope_over_the_sessions_implicit_mob_as_it_runs() {
        let service = Arc::new(RealCommsSessionSvc::new());
        let state = Arc::new(
            MobMcpState::new(service.clone(), meerkat_mob::MobControlPrincipal::Owner)
                .expect("construct runtime authority"),
        );
        let parent_name = "parent/lead/l-grant".to_string();
        let parent_comms = service.register_external_comms(&parent_name).await;
        let parent_peer_id = parent_comms.peer_id().expect("parent peer id");
        let session_id = service.attested_standalone_session().await;
        let snapshot_context = parent_snapshot_context_for_tools(
            &session_id,
            vec![Arc::new(ToolDef {
                audience: Default::default(),
                name: "read_file".into(),
                description: "read_file tool".to_string(),
                input_schema: json!({"type": "object"}),
                provenance: Some(ToolProvenance {
                    kind: ToolSourceKind::Builtin,
                    source_id: "test-read-file".into(),
                    artifact: None,
                }),
            })],
        )
        .await;
        let surface = || {
            AgentMobToolSurface::new_with_effective_authority(
                Arc::clone(&state),
                None,
                Arc::new(std::sync::RwLock::new(create_only_authority())),
                "claude-sonnet-4-5".to_string(),
                session_id.clone(),
                Some(parent_name.clone()),
                Some(parent_peer_id),
                Some(parent_comms.clone() as Arc<dyn CoreCommsRuntime>),
                snapshot_context.clone(),
            )
        };

        for (round, member_id) in ["helper-grant-1", "helper-grant-2"].into_iter().enumerate() {
            let delegate_args = serde_json::value::RawValue::from_string(
                json!({
                    "member_id": member_id,
                    "task": "report back",
                    "result_label": "delegate_result",
                    "max_text_bytes": 4096
                })
                .to_string(),
            )
            .unwrap();
            let outcome = surface()
                .dispatch(ToolCallView {
                    id: "delegate-grant",
                    name: "delegate",
                    args: &delegate_args,
                })
                .await
                .expect("delegate should spawn the helper");
            let parsed: serde_json::Value =
                serde_json::from_str(&outcome.result.text_content()).expect("delegate JSON");
            assert_eq!(
                parsed.get("system_notice").is_some(),
                round == 0,
                "only the first delegate creates the implicit mob: {parsed}"
            );
            let mob_id = parsed["mob_id"].as_str().expect("mob id");
            let incarnation = live_incarnation(&state, &MobId::from(mob_id))
                .await
                .incarnation();
            match outcome.session_effects.as_slice() {
                [
                    meerkat_core::SessionEffect::ReplaceMobToolAuthorityContext {
                        authority_context,
                    },
                ] => {
                    assert!(authority_context.can_manage_mob(mob_id, incarnation));
                    assert_eq!(
                        authority_context.mob_incarnations().get(mob_id),
                        Some(&incarnation)
                    );
                }
                other => panic!("unexpected delegate session effects: {other:?}"),
            }
        }
    }

    /// The steps of a `delegate` call before its helper's run count against
    /// the call's wait. The tool owns its deadline, so nothing outside it
    /// bounds them: an implicit mob creation that stalls answers `timeout`
    /// when the wait is used up, as the agent loop's deadline did, and no
    /// helper is seated.
    #[tokio::test]
    async fn a_delegate_whose_implicit_mob_creation_stalls_times_out_within_its_wait() {
        let state = MobMcpState::new_in_memory();
        // The creation of the session's implicit mob parks before the mob
        // is registered, and is never let go.
        let hold = Arc::new(crate::InsertHold::default());
        *state
            .create_insert_hold
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::clone(&hold));
        let session_id = SessionId::new();
        let session_key = session_id.to_string();
        let surface = AgentMobToolSurface::new(
            Arc::clone(&state),
            None,
            create_only_authority(),
            "claude-sonnet-4-5".to_string(),
            session_id,
            None,
            None,
            None,
        );
        let delegate_args = serde_json::value::RawValue::from_string(
            json!({
                "task": "say hi",
                "member_id": "helper-of-a-stalled-mob",
                "result_label": "delegate_result",
                "max_text_bytes": 4096,
                "max_run_secs": 1
            })
            .to_string(),
        )
        .unwrap();

        let answered = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            surface.dispatch(ToolCallView {
                id: "delegate-1",
                name: "delegate",
                args: &delegate_args,
            }),
        )
        .await;
        let Ok(answer) = answered else {
            panic!("a delegate whose implicit mob creation stalls is held past its wait");
        };
        let error = answer.expect_err("the stalled call has no result");

        assert!(
            matches!(
                &error,
                ToolError::Timeout { name, timeout_ms: 1000 } if name == "delegate"
            ),
            "the call times out at its wait of 1 s: {error:?}"
        );
        // The creation goes on without the call, and is parked.
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            while !hold.reached.load(std::sync::atomic::Ordering::SeqCst) {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the implicit mob's creation reaches its hold");
        assert!(
            state
                .find_implicit_mob_for_bridge_session(&session_key)
                .await
                .is_none(),
            "no implicit mob was registered, and no helper seated"
        );
    }

    /// Once the session's implicit mob exists, a `delegate` whose steps
    /// before the helper's run use up its wait answers the typed error that
    /// names the mob and the member id the call gave, like every answer
    /// from that point. No helper was seated.
    #[tokio::test]
    async fn a_delegate_whose_steps_before_the_run_stall_names_its_mob_and_seats_no_helper() {
        let state = MobMcpState::new_in_memory();
        // The call parks between its admission against the implicit mob and
        // its action, and is never let go.
        let hold = Arc::new(crate::InsertHold::default());
        *state
            .agent_call_hold
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::clone(&hold));
        let session_id = SessionId::new();
        let session_key = session_id.to_string();
        let surface = AgentMobToolSurface::new(
            Arc::clone(&state),
            None,
            create_only_authority(),
            "claude-sonnet-4-5".to_string(),
            session_id,
            None,
            None,
            None,
        );
        let delegate_args = serde_json::value::RawValue::from_string(
            json!({
                "task": "say hi",
                "member_id": "helper-before-the-run",
                "result_label": "delegate_result",
                "max_text_bytes": 4096,
                "max_run_secs": 5
            })
            .to_string(),
        )
        .unwrap();

        let answered = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            surface.dispatch(ToolCallView {
                id: "delegate-1",
                name: "delegate",
                args: &delegate_args,
            }),
        )
        .await;
        let Ok(answer) = answered else {
            panic!("a delegate whose steps before the run stall is held past its wait");
        };
        let error = answer.expect_err("the stalled call has no result");

        assert!(
            hold.reached.load(std::sync::atomic::Ordering::SeqCst),
            "the call was parked after its implicit mob existed, before its helper's run"
        );
        let mob_id = state
            .find_implicit_mob_for_bridge_session(&session_key)
            .await
            .expect("the session's implicit mob exists");
        assert!(
            matches!(error, ToolError::ExecutionFailedWithData { .. }),
            "the typed answer, with data: {error:?}"
        );
        assert_eq!(
            error.structured_data(),
            Some(json!({
                "kind": "delegate_helper_ended",
                "reason": "max_run_elapsed",
                "helper": "not_seated",
                "mob_id": mob_id.as_str(),
                "member_id": "helper-before-the-run",
                "retryable": false,
                "max_run_secs": 5,
            })),
            "{error:?}"
        );
        assert!(
            state
                .handle_for(&mob_id)
                .await
                .expect("the implicit mob's handle")
                .list_members()
                .await
                .is_empty(),
            "no helper was seated"
        );
    }

    /// One creation per session's implicit mob. A `delegate` made while an
    /// earlier call's creation of that mob is still under way (that call's
    /// wait was used up) waits for that creation, under its own wait, and
    /// then acts in the mob it made: it never starts a second creation of
    /// the same mob. A call whose own wait is used up meanwhile times out,
    /// and the creation goes on.
    #[tokio::test]
    async fn delegates_made_during_a_stalled_implicit_mob_creation_wait_for_that_one_creation() {
        const ANSWERS: std::time::Duration = std::time::Duration::from_secs(30);
        // Every build of a mob asks the host for its members' external
        // tools once: the count of builds.
        let builds = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let factory: crate::MemberExternalToolsFactory = Arc::new({
            let builds = Arc::clone(&builds);
            move |_mob_id: &MobId| {
                builds.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                None
            }
        });
        let built = || builds.load(std::sync::atomic::Ordering::SeqCst);
        let service = Arc::new(crate::LocalSessionService::new());
        let runtime_adapter = Some(Arc::clone(&service.runtime_adapter));
        let state = MobMcpState::from_acquired_runtime_adapter(
            service,
            runtime_adapter,
            meerkat_mob::MobControlPrincipal::Owner,
        )
        .with_member_external_tools_factory(factory)
        .into_shared();
        // The creation of the session's implicit mob parks before the mob
        // is registered.
        let hold = Arc::new(crate::InsertHold::default());
        *state
            .create_insert_hold
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::clone(&hold));
        let session_id = SessionId::new();
        let session_key = session_id.to_string();
        let surface = Arc::new(AgentMobToolSurface::new(
            Arc::clone(&state),
            None,
            create_only_authority(),
            "claude-sonnet-4-5".to_string(),
            session_id,
            None,
            None,
            None,
        ));
        let delegate = |member: &'static str, max_run_secs: u64| {
            let surface = Arc::clone(&surface);
            tokio::spawn(async move {
                let args = serde_json::value::RawValue::from_string(
                    json!({
                        "task": "say hi",
                        "member_id": member,
                        "result_label": "delegate_result",
                        "max_text_bytes": 4096,
                        "max_run_secs": max_run_secs
                    })
                    .to_string(),
                )
                .expect("raw args");
                surface
                    .dispatch(ToolCallView {
                        id: member,
                        name: "delegate",
                        args: &args,
                    })
                    .await
            })
        };
        let timed_out = |error: &ToolError| {
            matches!(
                error,
                ToolError::Timeout { name, timeout_ms: 1000 } if name == "delegate"
            )
        };

        // The first call starts the creation, and its wait is used up while
        // the creation is parked.
        let first = tokio::time::timeout(ANSWERS, delegate("first-helper", 1))
            .await
            .expect("the first call answers")
            .expect("the first call's task")
            .expect_err("the first call has no result");
        assert!(timed_out(&first), "{first:?}");
        tokio::time::timeout(ANSWERS, async {
            while !hold.reached.load(std::sync::atomic::Ordering::SeqCst) {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the creation goes on without the first call and reaches its hold");
        assert_eq!(built(), 1, "one creation is under way");

        // Two calls with room to wait, and one whose wait is used up while
        // the creation is still parked.
        let second = delegate("second-helper", 30);
        let third = delegate("third-helper", 30);
        let late = tokio::time::timeout(ANSWERS, delegate("late-helper", 1))
            .await
            .expect("the late call answers")
            .expect("the late call's task")
            .expect_err("the late call has no result");
        assert!(timed_out(&late), "{late:?}");
        assert!(
            !second.is_finished() && !third.is_finished(),
            "the calls with room to wait are waiting for the creation that is under way"
        );
        assert_eq!(
            built(),
            1,
            "no second creation of the session's implicit mob was started"
        );

        // The creation is let go: it registers the mob, and the waiting
        // calls act in it.
        tokio::time::timeout(ANSWERS, async {
            while !(second.is_finished() && third.is_finished()) {
                hold.release.notify_one();
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the waiting calls are answered once the creation has ended");
        let mob_id = state
            .find_implicit_mob_for_bridge_session(&session_key)
            .await
            .expect("the creation registered the session's implicit mob");
        for (member, call) in [("second-helper", second), ("third-helper", third)] {
            let error = call
                .await
                .expect("the call's task")
                .expect_err("the in-memory harness cannot seat an autonomous helper");
            assert_eq!(
                error.structured_data(),
                Some(json!({ "mob_id": mob_id.as_str(), "member_id": member })),
                "the call waited for the one creation and acted in its mob: {error:?}"
            );
        }
        assert_eq!(built(), 1, "one creation ran for all four calls");
    }

    /// The model an implicit mob of these rows is created for: it is in no
    /// catalog, so the provider the call names is part of the mob's route.
    const ENSURE_ROW_MODEL: &str = "realm-gateway-model";
    const ENSURE_ROW_ANSWERS: std::time::Duration = std::time::Duration::from_secs(30);

    /// The host's create hook of a row. It is asked once per creation,
    /// before anything of the mob exists: it counts the creations, parks the
    /// first one until the row lets it go, and refuses that one when the row
    /// says so.
    struct CreateGate {
        asked: std::sync::atomic::AtomicUsize,
        parked: std::sync::atomic::AtomicBool,
        release: tokio::sync::Notify,
        refuse_first: bool,
    }

    impl CreateGate {
        fn new(refuse_first: bool) -> Arc<Self> {
            Arc::new(Self {
                asked: std::sync::atomic::AtomicUsize::new(0),
                parked: std::sync::atomic::AtomicBool::new(false),
                release: tokio::sync::Notify::new(),
                refuse_first,
            })
        }

        fn asked(&self) -> usize {
            self.asked.load(std::sync::atomic::Ordering::SeqCst)
        }

        /// A state whose creations go through this gate.
        fn state(self: &Arc<Self>) -> Arc<MobMcpState> {
            let state = MobMcpState::new_in_memory();
            let gate = Arc::clone(self);
            state
                .set_before_create(Arc::new(move |_request: crate::MobCreateRequest| {
                    let gate = Arc::clone(&gate);
                    Box::pin(async move {
                        if gate.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                            gate.parked.store(true, std::sync::atomic::Ordering::SeqCst);
                            gate.release.notified().await;
                            if gate.refuse_first {
                                return Err("the first creation is refused".to_string());
                            }
                        }
                        Ok(())
                    })
                }))
                .expect("bind the create hook");
            state
        }

        async fn first_creation_parked(&self) {
            tokio::time::timeout(ENSURE_ROW_ANSWERS, async {
                while !self.parked.load(std::sync::atomic::Ordering::SeqCst) {
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("the first creation reaches the host's create hook");
        }
    }

    /// One call that ensures the implicit mob of the session `sid` on the
    /// route of `provider`, as a task of its own that a row can drop.
    fn ensure_implicit_mob(
        state: &Arc<MobMcpState>,
        sid: &str,
        provider: meerkat_core::Provider,
    ) -> tokio::task::JoinHandle<Result<(MobId, bool), MobError>> {
        let state = Arc::clone(state);
        let sid = sid.to_string();
        tokio::spawn(async move {
            state
                .ensure_implicit_mob_on_route(
                    &sid,
                    ENSURE_ROW_MODEL,
                    Some(provider),
                    None,
                    None,
                    None,
                )
                .await
        })
    }

    async fn ensure_answer(
        call: tokio::task::JoinHandle<Result<(MobId, bool), MobError>>,
    ) -> Result<(MobId, bool), MobError> {
        tokio::time::timeout(ENSURE_ROW_ANSWERS, call)
            .await
            .expect("the call is answered")
            .expect("the call's task")
    }

    /// Calls that wait for a session's implicit mob to be created and then
    /// leave (their wait was used up, their turn was interrupted) leave
    /// nothing behind that acts for them. When the creation they waited for
    /// fails, no creation is attempted for a call that left, and the next
    /// call starts fresh.
    #[tokio::test]
    async fn a_call_that_left_a_stalled_implicit_mob_creation_makes_no_attempt_of_its_own() {
        let gate = CreateGate::new(true);
        let state = gate.state();
        let sid = SessionId::new().to_string();

        let first = ensure_implicit_mob(&state, &sid, meerkat_core::Provider::OpenAI);
        gate.first_creation_parked().await;
        // Two more calls wait for that creation, and leave.
        let left = [
            ensure_implicit_mob(&state, &sid, meerkat_core::Provider::OpenAI),
            ensure_implicit_mob(&state, &sid, meerkat_core::Provider::OpenAI),
        ];
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        for call in left {
            call.abort();
            let _ = call.await;
        }

        // The creation fails.
        gate.release.notify_one();
        let failed = ensure_answer(first).await;
        assert!(
            failed.is_err(),
            "the first creation was refused: {failed:?}"
        );
        // Time for a task of a call that left to act, if there were one.
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        assert_eq!(
            gate.asked(),
            1,
            "no creation is attempted for a call that left"
        );
        assert!(
            state
                .find_implicit_mob_for_bridge_session(&sid)
                .await
                .is_none(),
            "no mob was created for a call that left"
        );

        // The next call starts fresh.
        let (mob_id, created) = ensure_answer(ensure_implicit_mob(
            &state,
            &sid,
            meerkat_core::Provider::OpenAI,
        ))
        .await
        .expect("the next call creates the mob");
        assert!(created, "the next call made its own creation");
        assert_eq!(gate.asked(), 2);
        assert_eq!(
            state.find_implicit_mob_for_bridge_session(&sid).await,
            Some(mob_id)
        );
    }

    /// A call that waited for a creation on another route and left does not
    /// replace the session's implicit mob later: the mob the creation made
    /// stays, on the route of the calls that are still there.
    #[tokio::test]
    async fn a_call_that_left_does_not_replace_the_implicit_mob_on_its_old_route() {
        let gate = CreateGate::new(false);
        let state = gate.state();
        let sid = SessionId::new().to_string();

        let first = ensure_implicit_mob(&state, &sid, meerkat_core::Provider::OpenAI);
        gate.first_creation_parked().await;
        // Two calls on another route wait for that creation, and leave.
        let left = [
            ensure_implicit_mob(&state, &sid, meerkat_core::Provider::Anthropic),
            ensure_implicit_mob(&state, &sid, meerkat_core::Provider::Anthropic),
        ];
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        for call in left {
            call.abort();
            let _ = call.await;
        }
        // A call on the creation's own route waits behind them, and stays.
        let stays = ensure_implicit_mob(&state, &sid, meerkat_core::Provider::OpenAI);
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;

        gate.release.notify_one();
        let (mob_id, created) = ensure_answer(first).await.expect("the creation ends");
        assert!(created);
        let (reused, created_again) = ensure_answer(stays)
            .await
            .expect("the call that stayed is answered");
        assert_eq!(reused, mob_id);
        assert!(
            !created_again,
            "the mob was not replaced on the route of a call that left"
        );
        // Time for a task of a call that left to act, if there were one.
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        assert_eq!(gate.asked(), 1, "one creation, and no replacement");
    }

    /// When a session's implicit mob creation fails, the calls that waited
    /// for it do not get its failure: each makes its own attempt in turn.
    #[tokio::test]
    async fn waiters_of_a_failed_implicit_mob_creation_each_make_their_own_attempt() {
        let gate = CreateGate::new(true);
        let state = gate.state();
        let sid = SessionId::new().to_string();

        let first = ensure_implicit_mob(&state, &sid, meerkat_core::Provider::OpenAI);
        gate.first_creation_parked().await;
        let second = ensure_implicit_mob(&state, &sid, meerkat_core::Provider::OpenAI);
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let third = ensure_implicit_mob(&state, &sid, meerkat_core::Provider::OpenAI);
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;

        gate.release.notify_one();
        let failed = ensure_answer(first).await;
        assert!(
            failed.is_err(),
            "the first creation was refused: {failed:?}"
        );
        let (mob_id, created) = ensure_answer(second)
            .await
            .expect("the second call makes its own attempt");
        assert!(created, "the second call created the mob");
        assert_eq!(
            ensure_answer(third).await.expect("the third call"),
            (mob_id, false),
            "the third call finds the mob the second created"
        );
        assert_eq!(gate.asked(), 2, "one failed creation and one that held");
    }

    /// A creation that panics answers its call an error and leaves the
    /// session free: the next call creates the mob.
    #[tokio::test]
    async fn a_creation_that_panics_frees_the_session_for_the_next_call() {
        // The first build of a mob's member tools panics, inside the
        // creation.
        let builds = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let factory: crate::MemberExternalToolsFactory = Arc::new({
            let builds = Arc::clone(&builds);
            move |_mob_id: &MobId| {
                assert!(
                    builds.fetch_add(1, std::sync::atomic::Ordering::SeqCst) != 0,
                    "the first build of the mob's member tools panics"
                );
                None
            }
        });
        let service = Arc::new(crate::LocalSessionService::new());
        let runtime_adapter = Some(Arc::clone(&service.runtime_adapter));
        let state = MobMcpState::from_acquired_runtime_adapter(
            service,
            runtime_adapter,
            meerkat_mob::MobControlPrincipal::Owner,
        )
        .with_member_external_tools_factory(factory)
        .into_shared();
        let sid = SessionId::new().to_string();

        let error = ensure_answer(ensure_implicit_mob(
            &state,
            &sid,
            meerkat_core::Provider::OpenAI,
        ))
        .await
        .expect_err("the creation panicked");
        assert!(
            error.to_string().contains("panicked"),
            "the call is told that the creation ended without an answer: {error}"
        );
        assert!(
            state
                .find_implicit_mob_for_bridge_session(&sid)
                .await
                .is_none()
        );

        let (mob_id, created) = ensure_answer(ensure_implicit_mob(
            &state,
            &sid,
            meerkat_core::Provider::OpenAI,
        ))
        .await
        .expect("the next call creates the mob");
        assert!(created);
        assert_eq!(
            state.find_implicit_mob_for_bridge_session(&sid).await,
            Some(mob_id)
        );
    }

    /// The name of the mob's supervisor is still held when a session's
    /// implicit mob is created: here by a mob built outside the state under
    /// the same id; a replaced mob whose actor has not ended holds it the
    /// same way. The creation is refused at once with the typed name
    /// refusal, and the session is free: once the name is let go, the next
    /// call creates the mob.
    #[tokio::test]
    async fn an_implicit_mob_whose_supervisors_name_is_held_is_refused_typed() {
        let state = MobMcpState::new_in_memory();
        let sid = SessionId::new().to_string();
        let holder = meerkat_mob::MobBuilder::new(
            MobDefinition::implicit_on_route(
                &sid,
                ENSURE_ROW_MODEL,
                Some(meerkat_core::Provider::OpenAI),
                None,
                None,
            ),
            meerkat_mob::MobStorage::in_memory(),
        )
        .with_session_service(state.session_service())
        .allow_ephemeral_sessions(true)
        .create()
        .await
        .expect("a mob that holds the supervisor's name");

        let error = ensure_answer(ensure_implicit_mob(
            &state,
            &sid,
            meerkat_core::Provider::OpenAI,
        ))
        .await
        .expect_err("the supervisor's name is held");
        assert!(
            matches!(error, MobError::ParticipantNameOccupied { .. }),
            "the typed name refusal: {error:?}"
        );
        assert!(
            state
                .find_implicit_mob_for_bridge_session(&sid)
                .await
                .is_none()
        );

        // The name is let go: the holder shuts down and its actor ends.
        let mut holder_actor = holder.actor_task_watch();
        holder.shutdown().await.expect("shut the holder down");
        assert_eq!(
            holder_actor.wait().await,
            meerkat_mob::MobActorTaskWait::Returned
        );
        let (mob_id, created) = ensure_answer(ensure_implicit_mob(
            &state,
            &sid,
            meerkat_core::Provider::OpenAI,
        ))
        .await
        .expect("the next call creates the mob");
        assert!(created);
        assert_eq!(
            state.find_implicit_mob_for_bridge_session(&sid).await,
            Some(mob_id)
        );
    }

    #[tokio::test]
    async fn test_create_only_authority_delegate_grants_exact_scope_for_new_implicit_mob() {
        let state = MobMcpState::new_in_memory();
        let session_id = SessionId::new();
        let session_key = session_id.to_string();
        let surface = AgentMobToolSurface::new(
            Arc::clone(&state),
            None,
            create_only_authority(),
            "claude-sonnet-4-5".to_string(),
            session_id,
            None,
            None,
            None,
        );

        let delegate_args = serde_json::value::RawValue::from_string(
            json!({
                "task": "say hi",
                "member_id": "helper-bootstrap-test",
                "result_label": "delegate_result",
                "max_text_bytes": 4096
            })
            .to_string(),
        )
        .unwrap();
        let delegate_error = surface
            .dispatch(ToolCallView {
                id: "delegate-1",
                name: "delegate",
                args: &delegate_args,
            })
            .await
            .expect_err("in-memory harness cannot fully bootstrap autonomous delegate helper");
        // The implicit mob should still be created even though spawn failed.
        let mob_id = state
            .find_implicit_mob_for_bridge_session(&session_key)
            .await
            .expect("delegate should still create an implicit mob");
        // The mob exists by the time the call fails, so the error names it
        // and the member id the call gave.
        assert!(
            matches!(delegate_error, ToolError::ExecutionFailedWithData { .. }),
            "unexpected delegate error: {delegate_error:?}"
        );
        assert_eq!(
            delegate_error.structured_data(),
            Some(json!({
                "mob_id": mob_id.as_str(),
                "member_id": "helper-bootstrap-test",
            })),
            "{delegate_error:?}"
        );

        // No session effect is returned when delegate errors — the effect
        // is part of the ToolDispatchOutcome which is only produced on success.
        // This is correct: the turn owner should not widen authority for a
        // failed tool call.
    }

    #[tokio::test]
    async fn test_delegate_missing_member_id_does_not_create_implicit_mob() {
        let state = MobMcpState::new_in_memory();
        let session_id = SessionId::new();
        let session_key = session_id.to_string();
        let surface = AgentMobToolSurface::new(
            Arc::clone(&state),
            None,
            create_only_authority(),
            "claude-sonnet-4-5".to_string(),
            session_id,
            None,
            None,
            None,
        );

        let delegate_args = serde_json::value::RawValue::from_string(
            json!({
                "task": "say hi",
                "result_label": "delegate_result",
                "max_text_bytes": 4096
            })
            .to_string(),
        )
        .unwrap();
        let delegate_error = surface
            .dispatch(ToolCallView {
                id: "delegate-missing-member",
                name: "delegate",
                args: &delegate_args,
            })
            .await
            .expect_err("delegate without member_id must fail before mob creation");
        assert!(matches!(
            delegate_error,
            ToolError::InvalidArguments { reason, .. }
                if reason == "delegate requires member_id; the tool surface does not allocate member identity"
        ));

        assert!(
            state
                .find_implicit_mob_for_bridge_session(&session_key)
                .await
                .is_none(),
            "invalid delegate args must not create an implicit mob"
        );
    }

    #[tokio::test]
    async fn test_delegate_invalid_result_bound_does_not_create_implicit_mob() {
        let state = MobMcpState::new_in_memory();
        let session_id = SessionId::new();
        let session_key = session_id.to_string();
        let surface = AgentMobToolSurface::new(
            Arc::clone(&state),
            None,
            create_only_authority(),
            "claude-sonnet-4-5".to_string(),
            session_id,
            None,
            None,
            None,
        );
        let delegate_args = serde_json::value::RawValue::from_string(
            json!({
                "member_id": "must-not-spawn",
                "task": "say hi",
                "result_label": "",
                "max_text_bytes": 4096
            })
            .to_string(),
        )
        .unwrap();

        let error = surface
            .dispatch(ToolCallView {
                id: "delegate-invalid-bound",
                name: "delegate",
                args: &delegate_args,
            })
            .await
            .expect_err("invalid result bounds must fail before mob creation");

        assert!(matches!(error, ToolError::InvalidArguments { .. }));
        assert!(
            state
                .find_implicit_mob_for_bridge_session(&session_key)
                .await
                .is_none(),
            "invalid result bounds must have zero implicit-mob effects"
        );
    }

    #[tokio::test]
    async fn test_scope_only_authority_denies_delegate_but_allows_in_scope_operator_reads() {
        let state = MobMcpState::new_in_memory();
        let mob_id = state
            .mob_create_definition(sample_definition("scope-only-mob"))
            .await
            .expect("create scope-only mob");
        let surface = AgentMobToolSurface::new(
            Arc::clone(&state),
            None,
            scope_only_authority(mob_id.as_str(), live_incarnation(&state, &mob_id).await),
            "claude-sonnet-4-5".to_string(),
            SessionId::new(),
            None,
            None,
            None,
        );

        let delegate_args =
            serde_json::value::RawValue::from_string(json!({ "task": "say hi" }).to_string())
                .unwrap();
        let delegate_error = surface
            .dispatch(ToolCallView {
                id: "delegate-1",
                name: "delegate",
                args: &delegate_args,
            })
            .await
            .expect_err("scope-only authority must deny delegate");
        assert!(matches!(delegate_error, ToolError::AccessDenied { .. }));

        let list_members_args =
            serde_json::value::RawValue::from_string(json!({ "mob_id": mob_id }).to_string())
                .unwrap();
        let list_members_result = surface
            .dispatch(ToolCallView {
                id: "members-1",
                name: "mob_list_members",
                args: &list_members_args,
            })
            .await
            .expect("in-scope operator read should succeed");
        let listed: serde_json::Value =
            serde_json::from_str(&list_members_result.result.text_content()).unwrap();
        assert_eq!(listed["members"], json!([]));
        // The list reads the roster and does not observe the mob: with
        // manage scope too it carries no standing unless it is asked for.
        assert!(listed.get("standing").is_none(), "{listed}");

        let asked_args = serde_json::value::RawValue::from_string(
            json!({ "mob_id": mob_id, "include_standing": true }).to_string(),
        )
        .unwrap();
        // Asked with manage scope, the list carries the mob's own standing.
        // What the create left behind drains on the actor's own loop, so the
        // word is asked for until it settles, within a bound. A mob with no
        // member whose evidence is all read stands idle; an unknown on the
        // way names its cause.
        let handle = state.handle_for(&mob_id).await.expect("the mob's handle");
        let guards_before = handle.open_work_guard_labels_for_test();
        let first = state.mob_idle_observation(&mob_id).await;
        let guards_after = handle.open_work_guard_labels_for_test();
        eprintln!("ROW the quiet mob's first observation after its create: {first:?}");
        eprintln!(
            "ROW the quiet mob's open work guards around that observation: before \
             {guards_before:?}, after {guards_after:?}"
        );
        let listed = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let asked_result = surface
                    .dispatch(ToolCallView {
                        id: "members-2",
                        name: "mob_list_members",
                        args: &asked_args,
                    })
                    .await
                    .expect("in-scope operator read should succeed");
                let listed: serde_json::Value =
                    serde_json::from_str(&asked_result.result.text_content()).unwrap();
                assert_eq!(listed["members"], json!([]));
                if listed["standing"]["standing"] == json!("unknown") {
                    assert!(
                        listed["standing"]["causes"]
                            .as_array()
                            .is_some_and(|causes| !causes.is_empty()),
                        "an unknown standing names its cause: {listed}"
                    );
                }
                if listed["standing"]["standing"] == json!("idle") {
                    break listed;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the quiet mob's standing settles within the bound");
        eprintln!("ROW the quiet mob's standing as the list carries it: {listed}");
        // The quiet mob stands idle on the wire: no cause, its counts, and
        // a sentence that says so and says it is a reading of this moment.
        assert!(listed["standing"].get("causes").is_none(), "{listed}");
        assert!(
            listed["standing"]["sentence"]
                .as_str()
                .is_some_and(|sentence| sentence.contains("the mob is idle now")),
            "{listed}"
        );
        assert!(listed["standing"]["counts"].is_object(), "{listed}");
        // The standing says what it covers, in the words the tool's
        // description holds: the same constant in every answer.
        assert_eq!(
            listed["standing"]["covers"],
            json!(MOB_STANDING_COVERS),
            "{listed}"
        );
        let described = build_tool_defs()
            .iter()
            .find(|tool| tool.name == TOOL_MOB_LIST_MEMBERS)
            .map(|tool| tool.description.clone())
            .expect("the list tool is defined");
        assert!(
            described.contains(MOB_STANDING_COVERS),
            "the description of mob_list_members does not hold what a standing covers: \
             {described}"
        );
    }

    #[tokio::test]
    async fn test_successful_create_persists_operator_provenance_projection() {
        let state = MobMcpState::new_in_memory();
        let surface = AgentMobToolSurface::new(
            Arc::clone(&state),
            None,
            create_only_authority_with_provenance(),
            "claude-sonnet-4-5".to_string(),
            SessionId::new(),
            None,
            None,
            None,
        );

        let create_args = serde_json::value::RawValue::from_string(
            json!({
                "definition": {
                    "id": "provenance-create",
                    "profiles": { "delegate": { "model": "claude-sonnet-4-5" } }
                }
            })
            .to_string(),
        )
        .unwrap();
        let result = surface
            .dispatch(ToolCallView {
                id: "create-provenance",
                name: "mob_create",
                args: &create_args,
            })
            .await
            .expect("mob_create should succeed");
        let payload: serde_json::Value =
            serde_json::from_str(&result.result.text_content()).unwrap();
        let mob_id = MobId::from(payload["mob_id"].as_str().expect("mob_id"));

        let handle = state.handle_for(&mob_id).await.expect("mob handle");
        let events = handle.events().replay_all().await.expect("replay events");
        let audit_event = events
            .into_iter()
            .find_map(|event| match event.kind {
                meerkat_mob::MobEventKind::OperatorActionRecorded {
                    tool_name,
                    principal_token,
                    caller_provenance,
                    audit_invocation_id,
                } => Some((
                    tool_name,
                    principal_token,
                    caller_provenance,
                    audit_invocation_id,
                )),
                _ => None,
            })
            .expect("operator action event");

        assert_eq!(audit_event.0, "mob_create");
        assert!(!audit_event.1.as_str().is_empty());
        assert_eq!(audit_event.3.as_deref(), Some("audit-create"));
        assert_eq!(
            audit_event
                .2
                .as_ref()
                .and_then(|provenance| provenance.caller_member_id()),
            Some("lead-1")
        );
    }

    #[tokio::test]
    async fn test_successful_in_scope_mutation_persists_provenance_and_denied_calls_do_not() {
        let state = MobMcpState::new_in_memory();
        let mob_id = state
            .mob_create_definition(sample_definition("provenance-scope"))
            .await
            .expect("create mob");
        let authority = meerkat_runtime::mob_operator_authority::with_audit_invocation_id(
            &scope_only_authority(mob_id.as_str(), live_incarnation(&state, &mob_id).await),
            "audit-scope",
        )
        .expect("generated mob authority should attach scope audit id");
        let expected_principal = authority.principal_token().clone();
        let surface = AgentMobToolSurface::new(
            Arc::clone(&state),
            None,
            authority,
            "claude-sonnet-4-5".to_string(),
            SessionId::new(),
            None,
            None,
            None,
        );

        let delegate_args = serde_json::value::RawValue::from_string(
            json!({ "task": "denied delegate" }).to_string(),
        )
        .unwrap();
        let delegate_error = surface
            .dispatch(ToolCallView {
                id: "delegate-denied",
                name: "delegate",
                args: &delegate_args,
            })
            .await
            .expect_err("delegate should be denied without create authority");
        assert!(matches!(delegate_error, ToolError::AccessDenied { .. }));

        let spawn_args = serde_json::value::RawValue::from_string(
            json!({
                "mob_id": mob_id,
                "profile": "worker",
                "member_id": "w-1"
            })
            .to_string(),
        )
        .unwrap();
        let spawn_result = surface
            .dispatch(ToolCallView {
                id: "spawn-scope",
                name: "mob_spawn_member",
                args: &spawn_args,
            })
            .await
            .expect("in-scope spawn should succeed");
        let spawn_payload: serde_json::Value =
            serde_json::from_str(&spawn_result.result.text_content()).unwrap();
        assert!(
            spawn_payload["agent_identity"].is_string(),
            "Mob-MCP operator results should surface the canonical agent identity"
        );
        assert!(
            spawn_payload["member_ref"]
                .as_str()
                .is_some_and(|s| !s.is_empty()),
            "Mob-MCP operator results should surface the server-resolved member_ref"
        );
        assert!(
            spawn_payload.get("agent_runtime_id").is_none(),
            "Mob-MCP operator results must not leak the binding-era agent_runtime_id"
        );
        assert!(
            spawn_payload.get("fence_token").is_none(),
            "Mob-MCP operator results must not leak the binding-era fence_token"
        );

        let handle = state.handle_for(&mob_id).await.expect("handle");
        let audit_events = handle
            .events()
            .replay_all()
            .await
            .expect("replay events")
            .into_iter()
            .filter_map(|event| match event.kind {
                meerkat_mob::MobEventKind::OperatorActionRecorded {
                    tool_name,
                    principal_token,
                    audit_invocation_id,
                    ..
                } => Some((tool_name, principal_token, audit_invocation_id)),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(
            audit_events.len(),
            1,
            "denied calls must not persist provenance"
        );
        assert_eq!(audit_events[0].0, "mob_spawn_member");
        assert_eq!(audit_events[0].1, expected_principal);
        assert_eq!(audit_events[0].2.as_deref(), Some("audit-scope"));
    }

    /// The agent's mob tools act for the agent: Core refuses
    /// `mob_retire_member`, `mob_wire` and `mob_unwire` addressed to an
    /// identity entry typed (`identity_member`), even under a grant that
    /// manages the whole mob, and the entry stays; the tools still act on
    /// workers.
    ///
    /// RED: bind the surface's handles with `CommandAuthority::principal`
    /// (`bound_handle`): the manage grant admits every command, and the
    /// agent retires the host's entry.
    #[tokio::test]
    async fn agent_mob_tools_refuse_an_identity_entry() {
        let state = MobMcpState::new_in_memory();
        let mob_id = state
            .mob_create_definition(sample_definition("entry-tools"))
            .await
            .expect("create mob");
        let host = state.handle_for(&mob_id).await.expect("handle");
        host.spawn_spec(
            SpawnMemberSpec::new("worker", AgentIdentity::from("host-entry"))
                .with_entry_custody(true),
        )
        .await
        .expect("the host declares its entry");
        for name in ["tool-worker", "tool-peer"] {
            host.spawn_spec(SpawnMemberSpec::new("worker", AgentIdentity::from(name)))
                .await
                .expect("a worker");
        }
        host.wire(
            AgentIdentity::from("tool-worker"),
            AgentIdentity::from("host-entry"),
        )
        .await
        .expect("the host wires its entry to a worker");
        let surface = AgentMobToolSurface::new(
            Arc::clone(&state),
            None,
            scope_only_authority(mob_id.as_str(), live_incarnation(&state, &mob_id).await),
            "claude-sonnet-4-5".to_string(),
            SessionId::new(),
            None,
            None,
            None,
        );
        let call = |name: &'static str, args: serde_json::Value| {
            let surface = &surface;
            async move {
                let args = serde_json::value::RawValue::from_string(args.to_string()).unwrap();
                surface
                    .dispatch(ToolCallView {
                        id: name,
                        name,
                        args: &args,
                    })
                    .await
            }
        };

        for (name, args) in [
            (
                "mob_retire_member",
                json!({ "mob_id": mob_id, "member_id": "host-entry" }),
            ),
            (
                "mob_wire",
                json!({ "mob_id": mob_id, "member_id": "tool-peer", "peer": { "local": "host-entry" } }),
            ),
            (
                "mob_unwire",
                json!({ "mob_id": mob_id, "member_id": "tool-worker", "peer": { "local": "host-entry" } }),
            ),
        ] {
            let error = call(name, args)
                .await
                .expect_err("the agent's tool does not act on an identity entry");
            assert_eq!(
                error
                    .structured_data()
                    .and_then(|data| data.get("kind").and_then(Value::as_str).map(str::to_owned)),
                Some("identity_member".to_string()),
                "{name}: {error:?}"
            );
        }
        assert!(
            matches!(
                host.identity_entry(&AgentIdentity::from("host-entry")),
                Ok(meerkat_mob::IdentityEntryRead::Entry(_))
            ),
            "the entry stays"
        );

        call(
            "mob_wire",
            json!({ "mob_id": mob_id, "member_id": "tool-worker", "peer": { "local": "tool-peer" } }),
        )
        .await
        .expect("the agent wires two workers");
        call(
            "mob_retire_member",
            json!({ "mob_id": mob_id, "member_id": "tool-peer" }),
        )
        .await
        .expect("the agent retires a worker");
    }

    #[tokio::test]
    async fn test_spawn_profile_scope_allows_spawn_but_not_privileged_overrides() {
        let state = MobMcpState::new_in_memory();
        let mob_id = state
            .mob_create_definition(sample_definition("spawn-profile-scope"))
            .await
            .expect("create mob");
        let surface = AgentMobToolSurface::new(
            Arc::clone(&state),
            None,
            spawn_profile_authority(
                mob_id.as_str(),
                live_incarnation(&state, &mob_id).await,
                "worker",
            ),
            "claude-sonnet-4-5".to_string(),
            SessionId::new(),
            None,
            None,
            None,
        );

        let spawn_args = serde_json::value::RawValue::from_string(
            json!({
                "mob_id": mob_id,
                "profile": "worker",
                "member_id": "w-1",
                "auto_wire_parent": true,
                "initial_message": "hello"
            })
            .to_string(),
        )
        .unwrap();
        surface
            .dispatch(ToolCallView {
                id: "spawn-profile-ok",
                name: "mob_spawn_member",
                args: &spawn_args,
            })
            .await
            .expect("profile-scoped authority should spawn allowed definition profiles");

        let runtime_override_args = serde_json::value::RawValue::from_string(
            json!({
                "mob_id": mob_id,
                "profile": "worker",
                "member_id": "w-2",
                "runtime_mode": "autonomous_host"
            })
            .to_string(),
        )
        .unwrap();
        let runtime_override_error = surface
            .dispatch(ToolCallView {
                id: "spawn-profile-runtime-override",
                name: "mob_spawn_member",
                args: &runtime_override_args,
            })
            .await
            .expect_err("profile-scoped authority must not override runtime binding policy");
        assert!(matches!(
            runtime_override_error,
            ToolError::AccessDenied { .. }
        ));

        let unknown_profile_args = serde_json::value::RawValue::from_string(
            json!({
                "mob_id": mob_id,
                "profile": "unknown",
                "member_id": "w-3"
            })
            .to_string(),
        )
        .unwrap();
        let unknown_profile_error = surface
            .dispatch(ToolCallView {
                id: "spawn-profile-unknown",
                name: "mob_spawn_member",
                args: &unknown_profile_args,
            })
            .await
            .expect_err("profile-scoped authority must not spawn ungranted profiles");
        assert!(matches!(
            unknown_profile_error,
            ToolError::AccessDenied { .. }
        ));
    }

    /// No agent-facing mob tool takes a spawn's `kickoff_notices`: it is a
    /// host's option. No tool definition this surface lists names it. A call
    /// that states it all the same is treated like any argument its tool
    /// does not define: `mob_spawn_member`, `delegate` and `council` do not
    /// read it, and `fork_off`, which refuses every argument it does not
    /// define, refuses it.
    #[test]
    fn no_agent_facing_mob_tool_takes_kickoff_notices() {
        let naming: Vec<String> = build_tool_defs()
            .iter()
            .filter(|definition| {
                definition
                    .input_schema
                    .to_string()
                    .contains("kickoff_notices")
                    || definition.description.contains("kickoff_notices")
            })
            .map(|definition| definition.name.to_string())
            .collect();
        assert!(
            naming.is_empty(),
            "agent-facing tools that name kickoff_notices: {naming:?}"
        );

        let spawn: SpawnMemberArgs = serde_json::from_value(json!({
            "mob_id": "mob",
            "profile": "worker",
            "member_id": "seated",
            "kickoff_notices": "off"
        }))
        .expect("mob_spawn_member does not read an argument it does not define");
        assert_eq!(spawn.member_id, "seated");
        let delegate: DelegateArgs = serde_json::from_value(json!({
            "task": "review",
            "member_id": "reviewer",
            "result_label": "review_result",
            "max_text_bytes": 4096,
            "kickoff_notices": "off"
        }))
        .expect("delegate does not read an argument it does not define");
        assert_eq!(delegate.member_id.as_deref(), Some("reviewer"));
        let council: CouncilArgs = serde_json::from_value(json!({
            "topic": "a decision",
            "participants": [
                {"mob_id": "mob", "member_id": "a", "role": "first", "kickoff_notices": "off"},
                {"mob_id": "mob", "member_id": "b", "role": "second"}
            ],
            "kickoff_notices": "off"
        }))
        .expect("council does not read an argument it does not define");
        assert_eq!(council.participants.len(), 2);
        let refused = serde_json::from_value::<ForkOffArgs>(json!({
            "member_id": "child",
            "kickoff_notices": "off"
        }))
        .err()
        .map(|error| error.to_string());
        assert!(
            refused
                .as_deref()
                .is_some_and(|refused| refused.contains("kickoff_notices")),
            "fork_off refuses an argument it does not define: {refused:?}"
        );
    }

    /// A member an agent's `mob_spawn_member` call seats is recorded as
    /// telling its wired peers, whatever the call states for
    /// `kickoff_notices`: the argument is not read. The host's own spawn in
    /// the same mob, which states `off`, is recorded with it.
    #[tokio::test]
    async fn a_member_an_agents_spawn_tool_seats_is_recorded_as_telling_its_wired_peers() {
        let state = MobMcpState::new_in_memory();
        let mob_id = state
            .mob_create_definition(sample_definition("agent-kickoff-notices"))
            .await
            .expect("create mob");
        let host = state.handle_for(&mob_id).await.expect("handle");
        host.spawn_spec(
            SpawnMemberSpec::new("worker", AgentIdentity::from("host-seated"))
                .with_kickoff_notices(meerkat_mob::KickoffNotices::Off),
        )
        .await
        .expect("the host's own spawn states the option");
        let surface = AgentMobToolSurface::new(
            Arc::clone(&state),
            None,
            spawn_profile_authority(
                mob_id.as_str(),
                live_incarnation(&state, &mob_id).await,
                "worker",
            ),
            "claude-sonnet-4-5".to_string(),
            SessionId::new(),
            None,
            None,
            None,
        );
        let args = serde_json::value::RawValue::from_string(
            json!({
                "mob_id": mob_id,
                "profile": "worker",
                "member_id": "agent-seated",
                "initial_message": "hello",
                "kickoff_notices": "off"
            })
            .to_string(),
        )
        .unwrap();
        surface
            .dispatch(ToolCallView {
                id: "agent-kickoff-notices",
                name: "mob_spawn_member",
                args: &args,
            })
            .await
            .expect("the agent's spawn is served: the argument is not read");
        assert_eq!(
            (
                host.member_kickoff_notices(&AgentIdentity::from("agent-seated"))
                    .await,
                host.member_kickoff_notices(&AgentIdentity::from("host-seated"))
                    .await,
            ),
            (
                meerkat_mob::KickoffNotices::WiredPeers,
                meerkat_mob::KickoffNotices::Off
            ),
            "the member the agent's tool seated, then the member the host seated with the \
             option off"
        );
    }

    /// Detached delivery follows the runtime's presence: a host with a
    /// runtime delivers detached; one without is declared unable, and
    /// declaring Available anyway is reported typed rather than silently
    /// blocking.
    #[test]
    fn detached_delivery_follows_runtime_presence() {
        let without_runtime = MobMcpState::new_with_runtime_adapter(
            Arc::new(RealCommsSessionSvc::with_optional_runtime(None)),
            None,
            meerkat_mob::MobControlPrincipal::Owner,
        )
        .expect("construct runtime authority");
        assert_eq!(
            without_runtime.detached_delivery_blocked_because(),
            Some(crate::DetachedDeliveryUnavailable::HostDeclaredUnavailable)
        );
        without_runtime
            .set_detached_completion_delivery(crate::DetachedCompletionDelivery::Available);
        assert_eq!(
            without_runtime.detached_delivery_blocked_because(),
            Some(crate::DetachedDeliveryUnavailable::NoRuntimeAdapter)
        );

        let with_runtime = MobMcpState::new(
            Arc::new(crate::LocalSessionService::new()),
            meerkat_mob::MobControlPrincipal::Owner,
        )
        .expect("construct runtime authority");
        // A runtime alone is not enough: outcomes are submitted through the
        // host's continuation owner, which this state never bound.
        assert_eq!(
            with_runtime.detached_delivery_blocked_because(),
            Some(crate::DetachedDeliveryUnavailable::NoContinuationOwner)
        );
        with_runtime
            .set_detached_completion_delivery(crate::DetachedCompletionDelivery::Unavailable);
        assert_eq!(
            with_runtime.detached_delivery_blocked_because(),
            Some(crate::DetachedDeliveryUnavailable::HostDeclaredUnavailable)
        );
    }

    /// A fork_off that fails before returning its handle must not leave a
    /// background job behind for the forker to wait on.
    #[tokio::test]
    async fn failed_fork_off_leaves_no_background_job() {
        let state = MobMcpState::new_in_memory();
        let mob_id = state
            .mob_create_definition(sample_definition("fork-off-failure"))
            .await
            .expect("create mob");
        let handle = state.handle_for(&mob_id).await.expect("handle");
        let parent_identity = AgentIdentity::from("parent");
        state
            .mob_spawn_spec(
                &mob_id,
                SpawnMemberSpec::new(ProfileName::from("worker"), parent_identity.clone()),
            )
            .await
            .expect("spawn parent");
        let parent_session = handle
            .resolve_bridge_session_id(&parent_identity)
            .await
            .expect("parent bridge session");
        let registry = Arc::new(meerkat_runtime::ops_lifecycle::RuntimeOpsLifecycleRegistry::new());
        let surface: Arc<dyn AgentToolDispatcher> = Arc::new(AgentMobToolSurface::new(
            Arc::clone(&state),
            None,
            spawn_profile_authority(
                mob_id.as_str(),
                live_incarnation(&state, &mob_id).await,
                "worker",
            ),
            "claude-sonnet-4-5".to_string(),
            parent_session.clone(),
            None,
            None,
            None,
        ));
        let surface = surface
            .bind_ops_lifecycle(registry.clone(), parent_session)
            .expect("bind ops lifecycle")
            .into_dispatcher();

        let args = serde_json::value::RawValue::from_string(
            json!({"member_id": "doomed-fork", "task": "anything"}).to_string(),
        )
        .unwrap();
        // The in-memory session service has no durable fork authority, so
        // the fork itself fails after the operation was registered.
        surface
            .dispatch(ToolCallView {
                id: "fork-off-fails",
                name: "fork_off",
                args: &args,
            })
            .await
            .expect_err("the fork must fail on a service without durable fork authority");
        use meerkat_core::ops_lifecycle::OpsLifecycleRegistry as _;
        let operations = registry.list_operations().expect("list operations");
        assert!(
            operations.iter().all(|operation| !matches!(
                operation.status,
                meerkat_core::ops_lifecycle::OperationStatus::Provisioning
                    | meerkat_core::ops_lifecycle::OperationStatus::Running
            )),
            "no running job may remain: {operations:?}"
        );
        assert!(
            handle
                .get_member(&AgentIdentity::from("doomed-fork"))
                .await
                .expect("roster read")
                .is_none(),
            "no child may be seated"
        );
    }

    #[tokio::test]
    async fn test_mob_spawn_member_auto_wire_parent_uses_bound_owner_session() {
        let state = MobMcpState::new_in_memory();
        assert!(!state.session_service().supports_persistent_sessions());
        let mob_id = state
            .mob_create_definition(sample_definition("spawn-auto-wire-parent"))
            .await
            .expect("create mob");
        let handle = state.handle_for(&mob_id).await.expect("handle");
        let parent_identity = AgentIdentity::from("parent");
        state
            .mob_spawn_spec(
                &mob_id,
                SpawnMemberSpec::new(ProfileName::from("worker"), parent_identity.clone()),
            )
            .await
            .expect("spawn parent");
        let parent_bridge_session_id = handle
            .resolve_bridge_session_id(&parent_identity)
            .await
            .expect("parent bridge session");
        let surface: Arc<dyn AgentToolDispatcher> = Arc::new(AgentMobToolSurface::new(
            Arc::clone(&state),
            None,
            spawn_profile_authority(
                mob_id.as_str(),
                live_incarnation(&state, &mob_id).await,
                "worker",
            ),
            "claude-sonnet-4-5".to_string(),
            parent_bridge_session_id.clone(),
            None,
            None,
            None,
        ));
        let surface = surface
            .bind_ops_lifecycle(
                Arc::new(meerkat_runtime::ops_lifecycle::RuntimeOpsLifecycleRegistry::new()),
                parent_bridge_session_id,
            )
            .expect("bind ops lifecycle")
            .into_dispatcher();

        let spawn_args = serde_json::value::RawValue::from_string(
            json!({
                "mob_id": mob_id,
                "profile": "worker",
                "member_id": "child",
                "auto_wire_parent": true
            })
            .to_string(),
        )
        .unwrap();
        let spawned = surface
            .dispatch(ToolCallView {
                id: "spawn-auto-wire-child",
                name: "mob_spawn_member",
                args: &spawn_args,
            })
            .await
            .expect("owner-bound spawn should succeed");
        let spawned: serde_json::Value =
            serde_json::from_str(&spawned.result.text_content()).expect("spawn result JSON");
        assert_eq!(
            spawned["wired"],
            json!(true),
            "the result reports the committed edge: {spawned}"
        );
        assert_eq!(spawned["parent_wiring"], json!("member_peer"));

        let roster = handle.roster().await;
        let child = roster
            .get_by_identity(&AgentIdentity::from("child"))
            .expect("child roster entry");
        assert!(
            child.wired_to.contains(&parent_identity),
            "auto_wire_parent must wire the spawned member to the bound spawning member"
        );
        let creation = handle
            .member_creation_for_session(child.bridge_session_id().expect("child session"))
            .await
            .expect("read child creation")
            .expect("child creation event");
        assert_eq!(
            creation.creation.provenance,
            meerkat_mob::MemberCreationProvenance::Unproven,
            "nonpersistent caller metadata must not become an independent host root"
        );
    }

    /// A caller that is not a member of the target mob (here: a session that
    /// holds spawn scope over a mob a host created) is never wired to the
    /// member it spawns. With `auto_wire_parent` the result says so, typed,
    /// instead of reporting nothing; without it the result says wiring was
    /// not requested. Neither spawn commits an edge to the caller.
    #[tokio::test]
    async fn mob_spawn_member_reports_a_caller_outside_the_mob_as_not_wired() {
        let state = MobMcpState::new_in_memory();
        let mob_id = state
            .mob_create_definition(sample_definition("spawn-outside-caller"))
            .await
            .expect("create mob");
        let handle = state.handle_for(&mob_id).await.expect("handle");
        let outside_session = SessionId::new();
        let surface: Arc<dyn AgentToolDispatcher> = Arc::new(AgentMobToolSurface::new(
            Arc::clone(&state),
            None,
            spawn_profile_authority(
                mob_id.as_str(),
                live_incarnation(&state, &mob_id).await,
                "worker",
            ),
            "claude-sonnet-4-5".to_string(),
            outside_session.clone(),
            None,
            None,
            None,
        ));
        let surface = surface
            .bind_ops_lifecycle(
                Arc::new(meerkat_runtime::ops_lifecycle::RuntimeOpsLifecycleRegistry::new()),
                outside_session,
            )
            .expect("bind ops lifecycle")
            .into_dispatcher();

        for (member, auto_wire_parent, expected) in [
            ("requested", Some(true), "caller_outside_mob"),
            ("omitted", None, "not_requested"),
        ] {
            let mut args = json!({
                "mob_id": mob_id,
                "profile": "worker",
                "member_id": member,
            });
            if let Some(auto_wire_parent) = auto_wire_parent {
                args["auto_wire_parent"] = json!(auto_wire_parent);
            }
            let args = serde_json::value::RawValue::from_string(args.to_string()).unwrap();
            let spawned = surface
                .dispatch(ToolCallView {
                    id: "spawn-outside-caller",
                    name: "mob_spawn_member",
                    args: &args,
                })
                .await
                .expect("the spawn itself succeeds");
            let spawned: serde_json::Value =
                serde_json::from_str(&spawned.result.text_content()).expect("spawn result JSON");
            assert_eq!(
                spawned["wired"],
                json!(false),
                "{member}: nothing is reported wired: {spawned}"
            );
            assert_eq!(spawned["parent_wiring"], json!(expected), "{member}");
            let roster = handle.roster().await;
            let entry = roster
                .get_by_identity(&AgentIdentity::from(member))
                .expect("the member is seated");
            assert!(
                entry.wired_to.is_empty(),
                "{member}: no edge was committed: {:?}",
                entry.wired_to
            );
        }
    }

    /// A host's member tool audience that decides on the roster labels
    /// alone: a member whose row carries the label `kept_for` is hidden from
    /// every caller whose own row does not carry the same value.
    struct HideKeptMembers;

    impl meerkat_mob::MemberToolAudience for HideKeptMembers {
        fn hides(
            &self,
            _mob_id: &MobId,
            _caller: Option<&AgentIdentity>,
            caller_labels: Option<&std::collections::BTreeMap<String, String>>,
            _target: &AgentIdentity,
            target_labels: Option<&std::collections::BTreeMap<String, String>>,
        ) -> bool {
            let kept_for = |labels: Option<&std::collections::BTreeMap<String, String>>| {
                labels.and_then(|labels| labels.get("kept_for")).cloned()
            };
            match kept_for(target_labels) {
                Some(keeper) => kept_for(caller_labels) != Some(keeper),
                None => false,
            }
        }
    }

    /// A mob a host built with [`HideKeptMembers`] as its member tool
    /// audience and registered with the mob tools' state, with `members`
    /// seated: each with the keeper its row's `kept_for` label names, if any.
    async fn host_mob_with_kept_members(
        state: &Arc<MobMcpState>,
        mob_id: &str,
        members: &[(&str, Option<&str>)],
    ) -> MobHandle {
        let mut builder = meerkat_mob::MobBuilder::new(
            sample_definition(mob_id),
            meerkat_mob::MobStorage::in_memory(),
        )
        .with_session_service(state.session_service())
        .allow_ephemeral_sessions(true)
        .with_member_tool_audience(Arc::new(HideKeptMembers));
        if let Some(adapter) = &state.runtime_adapter {
            builder = builder.with_runtime_adapter(adapter.clone());
        }
        let handle = builder.create().await.expect("create the host's mob");
        state
            .mob_insert_handle(handle.mob_id().clone(), handle.clone())
            .await;
        // The host has registered every mob it hosts.
        state.declare_mob_set_restored();
        for (member, keeper) in members {
            let mut spec =
                SpawnMemberSpec::new(ProfileName::from("worker"), AgentIdentity::from(*member));
            if let Some(keeper) = keeper {
                spec = spec.with_labels(std::collections::BTreeMap::from([(
                    "kept_for".to_string(),
                    (*keeper).to_string(),
                )]));
            }
            state
                .mob_spawn_spec(handle.mob_id(), spec)
                .await
                .expect("spawn the member");
        }
        handle
    }

    /// The capability to create mobs with manage scope over the mob `handle`
    /// serves: what a council over that mob's members needs.
    fn create_and_manage_authority(handle: &MobHandle) -> MobToolAuthorityContext {
        meerkat_runtime::mob_operator_authority::grant_manage_mob(
            &create_only_authority(),
            handle.mob_id().as_str(),
            handle.live_incarnation(),
        )
        .expect("generated mob authority should grant managed mob scope")
    }

    /// The agent mob tools of member `member` of the mob `handle` serves,
    /// holding `authority`.
    async fn member_mob_tools(
        state: &Arc<MobMcpState>,
        handle: &MobHandle,
        member: &str,
        authority: MobToolAuthorityContext,
    ) -> Arc<dyn AgentToolDispatcher> {
        let session = handle
            .resolve_bridge_session_id(&AgentIdentity::from(member))
            .await
            .expect("the member's session");
        let surface: Arc<dyn AgentToolDispatcher> = Arc::new(AgentMobToolSurface::new(
            Arc::clone(state),
            None,
            authority,
            "claude-sonnet-4-5".to_string(),
            session.clone(),
            None,
            None,
            None,
        ));
        surface
            .bind_ops_lifecycle(
                Arc::new(meerkat_runtime::ops_lifecycle::RuntimeOpsLifecycleRegistry::new()),
                session,
            )
            .expect("bind ops lifecycle")
            .into_dispatcher()
    }

    /// One agent mob tool call, answered within a minute, as text with the
    /// member name `name` masked: the answers for two names compare equal
    /// when they differ in nothing but the name.
    async fn masked_mob_tool_answer(
        tools: &Arc<dyn AgentToolDispatcher>,
        tool: &'static str,
        args: serde_json::Value,
        name: &str,
    ) -> String {
        let raw = serde_json::value::RawValue::from_string(args.to_string()).unwrap();
        let call = tools.dispatch(ToolCallView {
            id: "audience-tool-call",
            name: tool,
            args: &raw,
        });
        match tokio::time::timeout(std::time::Duration::from_mins(1), call).await {
            Ok(Ok(outcome)) => format!("ok: {}", outcome.result.text_content()),
            Ok(Err(error)) => format!("error: {error:?}"),
            Err(_) => "no answer within a minute".to_string(),
        }
        .replace(name, "<member>")
    }

    /// Rows for `mob_member_load`: who is answered a member's load, and how
    /// a fact that was not read is written.
    mod member_load_rows;

    /// `council` asks the host's member tool audience about each participant
    /// it names: a member the audience hides from the convener answers
    /// exactly as a name the mob does not hold, with create authority and
    /// manage scope.
    #[tokio::test]
    async fn council_answers_a_participant_hidden_from_the_convener_as_absent() {
        let state = MobMcpState::new_in_memory();
        let handle = host_mob_with_kept_members(
            &state,
            "council-audience",
            &[
                ("council-kept", Some("ann")),
                ("council-keeper", Some("ann")),
                ("council-convener", None),
            ],
        )
        .await;
        let tools = member_mob_tools(
            &state,
            &handle,
            "council-convener",
            create_and_manage_authority(&handle),
        )
        .await;
        let council = |member: &str| {
            json!({
                "council_id": format!("audience-{member}"),
                "topic": "What were you asked so far?",
                "participants": [{
                    "mob_id": "council-audience",
                    "member_id": member,
                    "role": "witness",
                }],
                "max_rounds": 1,
            })
        };

        let absent =
            masked_mob_tool_answer(&tools, "council", council("council-gone"), "council-gone")
                .await;
        assert!(
            absent.starts_with("error:"),
            "a participant the mob does not hold is refused: {absent}"
        );
        let hidden =
            masked_mob_tool_answer(&tools, "council", council("council-kept"), "council-kept")
                .await;
        assert_eq!(
            hidden, absent,
            "a participant hidden from the convener answers as a name the mob does not hold"
        );

        // A convener the member is not hidden from convenes it: the audience
        // is asked about the convener itself.
        let keeper = member_mob_tools(
            &state,
            &handle,
            "council-keeper",
            create_and_manage_authority(&handle),
        )
        .await;
        let convened =
            masked_mob_tool_answer(&keeper, "council", council("council-kept"), "council-kept")
                .await;
        assert!(
            !convened.contains("mob member not found"),
            "a convener the participant is not hidden from is not answered that the mob does \
             not hold it: {convened}"
        );
    }

    /// `mob_wire` to an external binding asks the host's member tool audience
    /// about the member it names: a member it hides from the caller answers
    /// exactly as a name the mob does not hold, whatever the binding: a
    /// well-formed one, one whose address, key or name the mob refuses, and
    /// one named as the member itself. A member the caller is shown is wired
    /// by the well-formed binding and answered the refusal of each other
    /// one. `mob_unwire` of an external peer answers the same way.
    #[tokio::test]
    async fn mob_wire_to_an_external_binding_answers_a_member_hidden_from_the_caller_as_absent() {
        let state = MobMcpState::new_in_memory();
        let handle = host_mob_with_kept_members(
            &state,
            "external-wire-audience",
            &[
                ("external-kept", Some("ann")),
                ("external-shown", None),
                ("external-caller", None),
            ],
        )
        .await;
        let caller = member_mob_tools(
            &state,
            &handle,
            "external-caller",
            scope_only_authority("external-wire-audience", handle.live_incarnation()),
        )
        .await;
        // Each binding with the refusal the mob answers a member the caller
        // is shown, if it refuses the binding. A binding with no name of its
        // own is named as the member the call names.
        let mut told_apart = Vec::new();
        for (binding, name, address, public_key, refusal) in [
            (
                "a well-formed binding",
                Some("external-worker"),
                "inproc://external-worker",
                ED25519_PUBLIC_KEY_7,
                None,
            ),
            (
                "a binding whose address is no address",
                Some("external-worker"),
                "not an address",
                ED25519_PUBLIC_KEY_7,
                Some("invalid peer address"),
            ),
            (
                "a binding whose key is no key",
                Some("external-worker"),
                "inproc://external-worker",
                "not a key",
                Some("public_key must start with"),
            ),
            (
                "a binding whose name is no peer name",
                Some(" "),
                "inproc://external-worker",
                ED25519_PUBLIC_KEY_7,
                Some("invalid peer name"),
            ),
            (
                "a binding named as the member",
                None,
                "inproc://external-worker",
                ED25519_PUBLIC_KEY_7,
                Some("wire requires distinct members"),
            ),
        ] {
            let wire = |member: &str| {
                json!({
                    "mob_id": "external-wire-audience",
                    "member_id": member,
                    "peer": {
                        "external_binding": {
                            "name": name.unwrap_or(member),
                            "address": address,
                            "identity": {
                                "kind": "ed25519_public_key",
                                "public_key": public_key,
                            },
                        },
                    },
                })
            };
            let absent =
                masked_mob_tool_answer(&caller, "mob_wire", wire("external-gone"), "external-gone")
                    .await;
            let hidden =
                masked_mob_tool_answer(&caller, "mob_wire", wire("external-kept"), "external-kept")
                    .await;
            let shown = masked_mob_tool_answer(
                &caller,
                "mob_wire",
                wire("external-shown"),
                "external-shown",
            )
            .await;
            // Every binding is asked before any is judged, so one run shows
            // each binding that tells the two names apart.
            if !(absent.starts_with("error:") && absent.contains("mob member not found")) {
                told_apart.push(format!(
                    "{binding}: a name the mob does not hold is not answered as one: {absent}"
                ));
            }
            if hidden != absent {
                told_apart.push(format!(
                    "{binding}: a member hidden from the caller answers {hidden}, a name the \
                     mob does not hold {absent}"
                ));
            }
            if shown.contains("mob member not found") {
                told_apart.push(format!(
                    "{binding}: a member the caller is shown is answered as absent: {shown}"
                ));
            }
            // The mob has a member tool audience, so the binding's refusal,
            // a free text, reaches the agent as the fixed text.
            match refusal {
                Some(refusal)
                    if !(shown.starts_with("error:")
                        && shown.contains(crate::MOB_REFUSED)
                        && shown.contains("Refusal class: wiring_error.")
                        && !shown.contains(refusal)) =>
                {
                    told_apart.push(format!(
                        "{binding}: a member the caller is shown is not answered the fixed \
                         text for the binding's refusal: {shown}"
                    ));
                }
                None if !shown.starts_with("ok:") => {
                    told_apart.push(format!(
                        "{binding}: a member the caller is shown is not wired to the peer: {shown}"
                    ));
                }
                _ => {}
            }
        }
        // An unwire of an external peer by its name: the same three members.
        let unwire = |member: &str| {
            json!({
                "mob_id": "external-wire-audience",
                "member_id": member,
                "peer": { "external": { "name": "external-worker" } },
            })
        };
        let absent = masked_mob_tool_answer(
            &caller,
            "mob_unwire",
            unwire("external-gone"),
            "external-gone",
        )
        .await;
        let hidden = masked_mob_tool_answer(
            &caller,
            "mob_unwire",
            unwire("external-kept"),
            "external-kept",
        )
        .await;
        let shown = masked_mob_tool_answer(
            &caller,
            "mob_unwire",
            unwire("external-shown"),
            "external-shown",
        )
        .await;
        if !(absent.starts_with("error:") && absent.contains("mob member not found")) {
            told_apart.push(format!(
                "an unwire: a name the mob does not hold is not answered as one: {absent}"
            ));
        }
        if hidden != absent {
            told_apart.push(format!(
                "an unwire: a member hidden from the caller answers {hidden}, a name the mob \
                 does not hold {absent}"
            ));
        }
        if !shown.starts_with("ok:") {
            told_apart.push(format!(
                "an unwire: a member the caller is shown is not unwired from the peer: {shown}"
            ));
        }
        assert!(
            told_apart.is_empty(),
            "a member hidden from the caller answers as a name the mob does not hold, and a \
             member the caller is shown as the mob answers its binding:\n{}",
            told_apart.join("\n")
        );
    }

    /// The report `mob_destroy` answers with names no member the host's
    /// member tool audience hides from the caller: not in a member list of
    /// the report, not in the text of an error, not in the refusal of an
    /// incomplete destroy. A member the caller is shown is named as before.
    #[tokio::test]
    async fn mob_destroy_report_names_no_member_hidden_from_the_caller() {
        let (state, archives) = MobMcpState::new_in_memory_with_archive_failure_control();
        let home =
            host_mob_with_kept_members(&state, "destroy-home", &[("destroy-caller", None)]).await;
        // One mob per case: the teardown of its member fails, so the
        // destroy's report has an entry for that member.
        let mut answers = Vec::new();
        for (mob_id, member, keeper) in [
            ("destroy-audience-a", "destroy-kept", Some("ann")),
            ("destroy-audience-b", "destroy-shown", None),
        ] {
            let handle = host_mob_with_kept_members(&state, mob_id, &[(member, keeper)]).await;
            let session = handle
                .resolve_bridge_session_id(&AgentIdentity::from(member))
                .await
                .expect("the member's session");
            archives
                .fail_archive(session, "the archive is refused")
                .await;
            let caller = member_mob_tools(
                &state,
                &home,
                "destroy-caller",
                scope_only_authority(mob_id, handle.live_incarnation()),
            )
            .await;
            answers.push(
                masked_mob_tool_answer(&caller, "mob_destroy", json!({ "mob_id": mob_id }), mob_id)
                    .await,
            );
        }
        let [hidden, shown] = answers.as_slice() else {
            panic!("two destroys were asked");
        };
        assert!(
            shown.contains("destroy-shown"),
            "the report names a member the caller is shown whose teardown failed: {shown}"
        );
        assert!(
            hidden.starts_with("error:") && !hidden.contains("destroy-kept"),
            "the report names no member hidden from the caller, in the refusal's message or \
             in its data: {hidden}"
        );
        assert!(
            hidden.contains("mob destroy incomplete") && hidden.contains("mob_destroy_incomplete"),
            "a destroy whose only failure is a hidden member's is still answered as \
             incomplete: {hidden}"
        );
        assert!(
            !hidden.contains("the archive is refused"),
            "no text of the hidden member's failure is answered: {hidden}"
        );
    }

    /// In a mob that seats a member the caller is shown beside a member the
    /// host's member tool audience hides from it, the report `mob_destroy`
    /// answers leaves out the hidden member's failure, with its text, and
    /// keeps the failure of the member the caller is shown.
    #[tokio::test]
    async fn mob_destroy_report_keeps_a_shown_members_failure_and_drops_a_hidden_members() {
        let (state, archives) = MobMcpState::new_in_memory_with_archive_failure_control();
        let home =
            host_mob_with_kept_members(&state, "mixed-home", &[("mixed-caller", None)]).await;
        // One mob per case, each with both members: the teardown of one of
        // the two fails.
        let mut answers = Vec::new();
        for (mob_id, failing) in [
            ("mixed-audience-a", "mixed-kept"),
            ("mixed-audience-b", "mixed-shown"),
        ] {
            let handle = host_mob_with_kept_members(
                &state,
                mob_id,
                &[("mixed-kept", Some("ann")), ("mixed-shown", None)],
            )
            .await;
            let session = handle
                .resolve_bridge_session_id(&AgentIdentity::from(failing))
                .await
                .expect("the member's session");
            archives
                .fail_archive(session, "the archive is refused")
                .await;
            let caller = member_mob_tools(
                &state,
                &home,
                "mixed-caller",
                scope_only_authority(mob_id, handle.live_incarnation()),
            )
            .await;
            answers.push(
                masked_mob_tool_answer(&caller, "mob_destroy", json!({ "mob_id": mob_id }), mob_id)
                    .await,
            );
        }
        let [hidden_failed, shown_failed] = answers.as_slice() else {
            panic!("two destroys were asked");
        };
        for answer in [hidden_failed, shown_failed] {
            assert!(
                answer.starts_with("error:") && answer.contains("mob_destroy_incomplete"),
                "the destroy is answered as incomplete: {answer}"
            );
            assert!(
                !answer.contains("mixed-kept"),
                "the report names no member hidden from the caller: {answer}"
            );
        }
        assert!(
            !hidden_failed.contains("the archive is refused"),
            "no text of the hidden member's failure is answered: {hidden_failed}"
        );
        assert!(
            shown_failed.contains("mixed-shown") && shown_failed.contains("the archive is refused"),
            "the failure of the member the caller is shown is answered: {shown_failed}"
        );
    }

    /// What an agent mob tool answers when the lookup of the mob it names
    /// answered no handle: an unknown id as before; a held mob its kind,
    /// reason and that a retry can help; a quarantined mob its kind, class
    /// and whether a retry can help; a lookup that failed a fixed text.
    /// None of them carries an owner session, a cause or the text of the
    /// failure.
    #[test]
    fn a_mob_lookup_refusal_is_answered_an_agent_without_owner_or_cause() {
        let mob_id = MobId::from("lookup-mob");
        let answer = |admission: Option<&str>, refusal: crate::AgentMobLookupRefusal| {
            AgentMobToolSurface::map_lookup_refusal("mob_wire", admission, &mob_id, refusal)
        };
        let admission = Some("current-mob admission");

        let unknown = answer(admission, crate::AgentMobLookupRefusal::NotFound);
        assert_eq!(
            unknown.to_string(),
            "Tool execution failed: tool 'mob_wire' current-mob admission failed: mob not \
             found: lookup-mob"
        );
        assert!(unknown.structured_data().is_none(), "{unknown:?}");
        let unknown = answer(None, crate::AgentMobLookupRefusal::NotFound);
        assert_eq!(
            unknown.to_string(),
            "Tool execution failed: tool 'mob_wire' failed: mob not found: lookup-mob"
        );

        let held = answer(
            admission,
            crate::AgentMobLookupRefusal::Held {
                reason: "owner_absent",
            },
        );
        assert_eq!(
            held.structured_data(),
            Some(json!({
                "kind": MobError::HELD_BEFORE_ACTIVATION_KIND,
                "code": "SESSION_RUNTIME_UNAVAILABLE",
                "mob_id": "lookup-mob",
                "reason": "owner_absent",
                "content_retained": true,
                "retryable": true,
            })),
            "{held:?}"
        );

        for (class, token, retryable) in [
            (
                meerkat_mob::MobQuarantineClass::StoreUnavailable,
                "store_unavailable",
                true,
            ),
            (
                meerkat_mob::MobQuarantineClass::StoreUnreadable,
                "store_unreadable",
                false,
            ),
        ] {
            let quarantined = answer(
                admission,
                crate::AgentMobLookupRefusal::Quarantined { class },
            );
            assert_eq!(
                quarantined.structured_data(),
                Some(json!({
                    "kind": MobError::MOB_QUARANTINED_KIND,
                    "mob_id": "lookup-mob",
                    "class": token,
                    "retryable": retryable,
                    "content_retained": true,
                })),
                "{quarantined:?}"
            );
        }

        let failed = answer(
            admission,
            crate::AgentMobLookupRefusal::Unshown(MobError::Internal(
                "restore of member kept-worker session 0191-kept failed".to_string(),
            )),
        );
        let forms = format!("{failed} | {failed:?}");
        assert!(
            !forms.contains("kept-worker") && !forms.contains("0191-kept"),
            "a lookup that failed tells nothing of its error: {forms}"
        );
        assert!(
            forms.contains("the mob could not be looked up") && failed.structured_data().is_none(),
            "{forms}"
        );
    }

    /// `mob_wire` and `mob_unwire` ask the host's member tool audience about
    /// both members they name. A member it hides from the caller answers
    /// exactly as a name the mob does not hold, as the member and as the
    /// peer, with manage scope, and no edge is made, also beside an identity
    /// entry of the host. A caller the member is not hidden from wires and
    /// unwires it as before.
    #[tokio::test]
    async fn mob_wire_and_unwire_answer_a_member_hidden_from_the_caller_as_absent() {
        let state = MobMcpState::new_in_memory();
        let handle = host_mob_with_kept_members(
            &state,
            "wire-audience",
            &[
                ("wire-kept", Some("ann")),
                ("wire-keeper", Some("ann")),
                ("wire-plain", None),
                ("wire-caller", None),
            ],
        )
        .await;
        let scope = || scope_only_authority("wire-audience", handle.live_incarnation());
        let caller = member_mob_tools(&state, &handle, "wire-caller", scope()).await;
        let keeper = member_mob_tools(&state, &handle, "wire-keeper", scope()).await;
        let ends = |member: &str, peer: &str| json!({ "mob_id": "wire-audience", "member_id": member, "peer": { "local": peer } });
        let kept = AgentIdentity::from("wire-kept");
        // An identity entry of the host: an agent's wire or unwire that
        // names it is refused for the entry, after the other name is found.
        let mut entry = SpawnMemberSpec::new(
            ProfileName::from("worker"),
            AgentIdentity::from("wire-entry"),
        )
        .with_entry_custody(true);
        entry.runtime_mode = Some(meerkat_mob::MobRuntimeMode::TurnDriven);
        handle
            .spawn_spec(entry)
            .await
            .expect("the host seats its identity entry");

        for tool in ["mob_wire", "mob_unwire"] {
            // Each call naming the kept member, beside the same call naming
            // a name the mob does not hold in its place.
            for (kept_call, absent_call, position) in [
                (
                    ends("wire-plain", "wire-kept"),
                    ends("wire-plain", "wire-gone"),
                    "as the peer",
                ),
                (
                    ends("wire-kept", "wire-plain"),
                    ends("wire-gone", "wire-plain"),
                    "as the member",
                ),
                (
                    ends("wire-nobody", "wire-kept"),
                    ends("wire-nobody", "wire-gone"),
                    "as the peer of a name the mob does not hold",
                ),
                (
                    ends("wire-entry", "wire-kept"),
                    ends("wire-entry", "wire-gone"),
                    "as the peer of an identity entry",
                ),
                (
                    ends("wire-kept", "wire-entry"),
                    ends("wire-gone", "wire-entry"),
                    "as the member beside an identity entry",
                ),
            ] {
                let hidden = masked_mob_tool_answer(&caller, tool, kept_call, "wire-kept").await;
                let absent = masked_mob_tool_answer(&caller, tool, absent_call, "wire-gone").await;
                assert!(
                    absent.starts_with("error:"),
                    "{tool}: a name the mob does not hold is refused: {absent}"
                );
                assert_eq!(
                    hidden, absent,
                    "{tool}: a member hidden from the caller, named {position}, answers as a \
                     name the mob does not hold"
                );
            }
            // Beside a member the caller is shown, the entry's refusal stays.
            let shown = masked_mob_tool_answer(
                &caller,
                tool,
                ends("wire-entry", "wire-plain"),
                "wire-entry",
            )
            .await;
            assert!(
                shown.starts_with("error:")
                    && shown.contains("member '<member>' is an identity entry"),
                "{tool}: a call that names the entry beside a member the caller is shown still \
                 answers the refusal of the entry: {shown}"
            );
        }
        let wired_to_kept = || async {
            handle
                .get_member(&kept)
                .await
                .expect("roster read")
                .expect("the kept member is seated")
                .wired_to
        };
        assert!(
            wired_to_kept().await.is_empty(),
            "no edge reaches the hidden member"
        );

        let wired = masked_mob_tool_answer(
            &keeper,
            "mob_wire",
            ends("wire-keeper", "wire-kept"),
            "wire-kept",
        )
        .await;
        assert!(
            wired.starts_with("ok:"),
            "a caller the member is not hidden from wires it: {wired}"
        );
        assert!(
            wired_to_kept()
                .await
                .contains(&AgentIdentity::from("wire-keeper")),
            "the keeper's wire is made"
        );
        let unwired = masked_mob_tool_answer(
            &keeper,
            "mob_unwire",
            ends("wire-keeper", "wire-kept"),
            "wire-kept",
        )
        .await;
        assert!(
            unwired.starts_with("ok:"),
            "a caller the member is not hidden from unwires it: {unwired}"
        );

        // The entry's own external peer, unwired by its name as if it were
        // a member: no member holds that name, and the entry's refusal
        // still answers, behind the lookup of the entry.
        let entry = AgentIdentity::from("wire-entry");
        let outside = AgentIdentity::from("wire-outside");
        handle
            .wire(
                entry.clone(),
                meerkat_mob::PeerTarget::ExternalBinding(
                    meerkat_mob::ExternalPeerBindingSpec::new(
                        "wire-outside",
                        "inproc://wire-outside",
                        meerkat_contracts::WireTrustedPeerIdentity::Ed25519PublicKey {
                            public_key: ED25519_PUBLIC_KEY_7.to_string(),
                        },
                    ),
                ),
            )
            .await
            .expect("the host wires its entry to an external peer");
        let by_name = masked_mob_tool_answer(
            &caller,
            "mob_unwire",
            ends("wire-entry", "wire-outside"),
            "wire-entry",
        )
        .await;
        assert!(
            by_name.starts_with("error:")
                && by_name.contains("member '<member>' is an identity entry"),
            "an agent's unwire of the entry's external peer by its name is refused for the \
             entry: {by_name}"
        );
        assert!(
            handle
                .get_member(&entry)
                .await
                .expect("roster read")
                .expect("the entry is seated")
                .wired_to
                .contains(&outside),
            "the entry keeps its external peer"
        );
    }

    /// One name given as both ends of `mob_wire` or `mob_unwire`: an
    /// identity entry the host's audience hides from the caller answers
    /// exactly as a name the mob does not hold, member not found. A member
    /// the caller is shown is still refused, and not as a member not found:
    /// the mob answers that the call needs two different members, which an
    /// agent of a mob with a member tool audience reads as the fixed text.
    /// (The mob's own row asks a hidden approval branch too.)
    #[tokio::test]
    async fn mob_wire_and_unwire_answer_a_hidden_name_given_twice_as_absent() {
        let state = MobMcpState::new_in_memory();
        let handle = host_mob_with_kept_members(
            &state,
            "twice-audience",
            &[("twice-shown", None), ("twice-caller", None)],
        )
        .await;
        let mut entry = SpawnMemberSpec::new(
            ProfileName::from("worker"),
            AgentIdentity::from("twice-entry"),
        )
        .with_entry_custody(true)
        .with_labels(std::collections::BTreeMap::from([(
            "kept_for".to_string(),
            "ann".to_string(),
        )]));
        entry.runtime_mode = Some(meerkat_mob::MobRuntimeMode::TurnDriven);
        handle
            .spawn_spec(entry)
            .await
            .expect("the host seats its identity entry");
        let caller = member_mob_tools(
            &state,
            &handle,
            "twice-caller",
            scope_only_authority("twice-audience", handle.live_incarnation()),
        )
        .await;

        // Every name is asked on both tools before any answer is judged, so
        // one run shows each answer that tells a hidden name from an unheld
        // one.
        let mut told_apart = Vec::new();
        for tool in ["mob_wire", "mob_unwire"] {
            let mut answers = Vec::new();
            for name in ["twice-gone", "twice-entry", "twice-shown"] {
                answers.push(
                    masked_mob_tool_answer(
                        &caller,
                        tool,
                        json!({ "mob_id": "twice-audience", "member_id": name, "peer": { "local": name } }),
                        name,
                    )
                    .await,
                );
            }
            let [absent, hidden_entry, shown] = answers.as_slice() else {
                panic!("three names were asked");
            };
            if !(absent.starts_with("error:") && absent.contains("mob member not found")) {
                told_apart.push(format!(
                    "{tool}: a name the mob does not hold, given twice, is not answered as \
                     one: {absent}"
                ));
            }
            if hidden_entry != absent {
                told_apart.push(format!(
                    "{tool}: an identity entry hidden from the caller, given twice, answers \
                     {hidden_entry}"
                ));
            }
            // The mob has a member tool audience, so its refusal that the
            // call needs two different members, a free text, reaches the
            // agent as the fixed text: still not as a member not found.
            if !(shown.starts_with("error:")
                && shown.contains(crate::MOB_REFUSED)
                && shown.contains("Refusal class: wiring_error.")
                && !shown.contains("requires distinct")
                && !shown.contains("mob member not found"))
            {
                told_apart.push(format!(
                    "{tool}: a member the caller is shown, given twice, is not answered the \
                     fixed text for the mob's refusal: {shown}"
                ));
            }
        }
        assert!(
            told_apart.is_empty(),
            "a hidden name given twice answers as a name the mob does not hold, member not \
             found:\n{}",
            told_apart.join("\n")
        );
    }

    /// In a stopped mob an agent's `mob_wire` or `mob_unwire` that names an
    /// identity entry is still refused for the entry: beside a member the
    /// caller is shown, and for a wire also beside a name the mob does not
    /// hold (a stopped mob looks no member up for a wire). An unwire beside
    /// such a name answers member not found, as in a running mob.
    #[tokio::test]
    async fn mob_wire_and_unwire_refuse_an_identity_entry_in_a_stopped_mob() {
        let state = MobMcpState::new_in_memory();
        let handle = host_mob_with_kept_members(
            &state,
            "stopped-audience",
            &[("stopped-shown", None), ("stopped-caller", None)],
        )
        .await;
        let mut entry = SpawnMemberSpec::new(
            ProfileName::from("worker"),
            AgentIdentity::from("stopped-entry"),
        )
        .with_entry_custody(true);
        entry.runtime_mode = Some(meerkat_mob::MobRuntimeMode::TurnDriven);
        handle
            .spawn_spec(entry)
            .await
            .expect("the host seats its identity entry");
        let caller = member_mob_tools(
            &state,
            &handle,
            "stopped-caller",
            scope_only_authority("stopped-audience", handle.live_incarnation()),
        )
        .await;
        handle.stop().await.expect("stop the mob");

        for (tool, peer, refused_for_the_entry) in [
            ("mob_wire", "stopped-shown", true),
            ("mob_wire", "stopped-gone", true),
            ("mob_unwire", "stopped-shown", true),
            ("mob_unwire", "stopped-gone", false),
        ] {
            let answer = masked_mob_tool_answer(
                &caller,
                tool,
                json!({ "mob_id": "stopped-audience", "member_id": "stopped-entry", "peer": { "local": peer } }),
                "stopped-entry",
            )
            .await;
            let expected = if refused_for_the_entry {
                "member '<member>' is an identity entry"
            } else {
                "mob member not found: stopped-gone"
            };
            assert!(
                answer.starts_with("error:") && answer.contains(expected),
                "{tool} of the entry and '{peer}' in a stopped mob answers \"{expected}\": \
                 {answer}"
            );
        }
    }

    /// The rows `mob_list_members` answers `tools` for the mob `mob_id`.
    async fn listed_member_rows(
        tools: &Arc<dyn AgentToolDispatcher>,
        mob_id: &str,
    ) -> Vec<serde_json::Value> {
        let raw = serde_json::value::RawValue::from_string(json!({ "mob_id": mob_id }).to_string())
            .unwrap();
        let listed = tools
            .dispatch(ToolCallView {
                id: "audience-list",
                name: "mob_list_members",
                args: &raw,
            })
            .await
            .expect("mob_list_members dispatches");
        let payload: serde_json::Value =
            serde_json::from_str(&listed.result.text_content()).expect("list payload");
        payload["members"]
            .as_array()
            .expect("members array")
            .clone()
    }

    /// The sorted strings of the array `field` of a listed row.
    fn listed_names(row: &serde_json::Value, field: &str) -> Vec<String> {
        let mut names: Vec<String> = row[field]
            .as_array()
            .expect("an array of names")
            .iter()
            .map(|name| name.as_str().expect("a name").to_owned())
            .collect();
        names.sort_unstable();
        names
    }

    /// The `wired_to` of a row `mob_list_members` answers names no member the
    /// host's member tool audience hides from the caller: a member wired to
    /// a hidden member is listed with its other peers only. A caller the
    /// member is not hidden from reads the whole wiring.
    #[tokio::test]
    async fn mob_list_members_names_no_hidden_member_in_wired_to() {
        let state = MobMcpState::new_in_memory();
        let handle = host_mob_with_kept_members(
            &state,
            "peers-audience",
            &[
                ("peers-kept", Some("ann")),
                ("peers-keeper", Some("ann")),
                ("peers-shown", None),
                ("peers-caller", None),
            ],
        )
        .await;
        // The host wires a member every caller is shown to the kept member
        // and to the caller.
        for peer in ["peers-kept", "peers-caller"] {
            handle
                .wire(
                    AgentIdentity::from("peers-shown"),
                    AgentIdentity::from(peer),
                )
                .await
                .expect("the host wires the members");
        }
        let scope = || scope_only_authority("peers-audience", handle.live_incarnation());
        let wired_to_of_shown = |member: &'static str| {
            let state = Arc::clone(&state);
            let handle = handle.clone();
            let authority = scope();
            async move {
                let tools = member_mob_tools(&state, &handle, member, authority).await;
                let rows = listed_member_rows(&tools, "peers-audience").await;
                let row = rows
                    .iter()
                    .find(|row| row["agent_identity"] == "peers-shown")
                    .expect("the shown member is listed");
                listed_names(row, "wired_to")
            }
        };

        assert_eq!(
            wired_to_of_shown("peers-caller").await,
            vec!["peers-caller".to_owned()],
            "a listed row names no peer the audience hides from the caller"
        );
        assert_eq!(
            wired_to_of_shown("peers-keeper").await,
            vec!["peers-caller".to_owned(), "peers-kept".to_owned()],
            "a caller the member is not hidden from reads the whole wiring"
        );
    }

    /// `mob_check_member` and `mob_retire_member` ask the host's member tool
    /// audience themselves: a member it hides from the caller answers
    /// exactly as a name the mob does not hold, with manage scope, and stays
    /// seated. A caller the member is not hidden from checks it as before.
    #[tokio::test]
    async fn mob_check_and_retire_member_answer_a_member_hidden_from_the_caller_as_absent() {
        let state = MobMcpState::new_in_memory();
        let handle = host_mob_with_kept_members(
            &state,
            "check-audience",
            &[
                ("check-kept", Some("ann")),
                ("check-keeper", Some("ann")),
                ("check-caller", None),
            ],
        )
        .await;
        let scope = || scope_only_authority("check-audience", handle.live_incarnation());
        let caller = member_mob_tools(&state, &handle, "check-caller", scope()).await;
        let keeper = member_mob_tools(&state, &handle, "check-keeper", scope()).await;
        // A caller without manage scope over the mob: the audience is asked
        // before the caller's ownership of the target is.
        let unscoped = member_mob_tools(
            &state,
            &handle,
            "check-caller",
            spawn_profile_authority("check-audience", handle.live_incarnation(), "worker"),
        )
        .await;
        let member = |member: &str| json!({ "mob_id": "check-audience", "member_id": member });

        for (tools, scope) in [(&caller, "with manage scope"), (&unscoped, "without it")] {
            for tool in ["mob_check_member", "mob_retire_member"] {
                let absent =
                    masked_mob_tool_answer(tools, tool, member("check-gone"), "check-gone").await;
                assert!(
                    absent.contains("member_not_found"),
                    "{tool} {scope}: a name the mob does not hold is typed not found: {absent}"
                );
                let hidden =
                    masked_mob_tool_answer(tools, tool, member("check-kept"), "check-kept").await;
                assert_eq!(
                    hidden, absent,
                    "{tool} {scope}: a member hidden from the caller answers as a name the mob \
                     does not hold"
                );
            }
        }
        assert!(
            handle
                .get_member(&AgentIdentity::from("check-kept"))
                .await
                .expect("roster read")
                .is_some(),
            "the hidden member stays seated"
        );
        let own = masked_mob_tool_answer(
            &keeper,
            "mob_check_member",
            member("check-kept"),
            "check-kept",
        )
        .await;
        assert!(
            own.starts_with("ok:"),
            "a caller the member is not hidden from checks it: {own}"
        );
    }

    /// `mob_member_inbox` reads what one member was sent, for the member the
    /// host bound to the call. A member the host's member tool audience
    /// hides from the caller answers exactly as a name the mob does not
    /// hold, with manage scope and without it, and nothing of it is read. A
    /// caller the member is not hidden from reads its inbox: the answer
    /// says that it may be incomplete, and the hand-off history and the
    /// ended inputs read hidden, because this audience entitles nobody to
    /// every member.
    #[tokio::test]
    async fn mob_member_inbox_answers_a_hidden_member_as_absent_and_a_shown_one_restricted() {
        let state = MobMcpState::new_in_memory();
        let handle = host_mob_with_kept_members(
            &state,
            "inbox-audience",
            &[
                ("inbox-kept", Some("ann")),
                ("inbox-sibling", Some("ann")),
                ("inbox-caller", None),
            ],
        )
        .await;
        let scope = || scope_only_authority("inbox-audience", handle.live_incarnation());
        let caller = member_mob_tools(&state, &handle, "inbox-caller", scope()).await;
        let sibling = member_mob_tools(&state, &handle, "inbox-sibling", scope()).await;
        let unscoped = member_mob_tools(
            &state,
            &handle,
            "inbox-caller",
            spawn_profile_authority("inbox-audience", handle.live_incarnation(), "worker"),
        )
        .await;
        let member = |member: &str| json!({ "mob_id": "inbox-audience", "member_id": member });

        for (tools, scope) in [(&caller, "with manage scope"), (&unscoped, "without it")] {
            let absent = masked_mob_tool_answer(
                tools,
                "mob_member_inbox",
                member("inbox-gone"),
                "inbox-gone",
            )
            .await;
            assert!(
                absent.contains("member_not_found"),
                "{scope}: a name the mob does not hold is typed not found: {absent}"
            );
            let hidden = masked_mob_tool_answer(
                tools,
                "mob_member_inbox",
                member("inbox-kept"),
                "inbox-kept",
            )
            .await;
            assert_eq!(
                hidden, absent,
                "{scope}: a member hidden from the caller answers as a name the mob does not hold"
            );
        }

        let own = masked_mob_tool_answer(
            &sibling,
            "mob_member_inbox",
            member("inbox-kept"),
            "inbox-kept",
        )
        .await;
        let Some(body) = own.strip_prefix("ok: ") else {
            panic!("a caller the member is not hidden from reads its inbox: {own}");
        };
        let answer: serde_json::Value = serde_json::from_str(body).expect("the answer is JSON");
        assert_eq!(answer["member_id"], "<member>");
        assert_eq!(answer["completeness"], "may_be_incomplete");
        assert_eq!(answer["delivered"]["state"], "hidden");
        assert_eq!(answer["ended"]["state"], "hidden");
        for part in ["queued", "waiting", "running"] {
            assert_ne!(
                answer[part]["state"], "hidden",
                "what is {part} now is not hidden from a caller: {answer}"
            );
        }
        assert!(
            answer["note"]
                .as_str()
                .is_some_and(|note| note.contains("may be incomplete")),
            "the note says so in words: {answer}"
        );
    }

    /// What `mob_member_inbox` writes out of a read, part by part. Each of
    /// the three parts is written in the state the read gives it, a part
    /// that was not read with its cause. A sender's count of a part that
    /// was not read is that cause and never 0, and the list of senders is
    /// written when one of the three parts was read and left out when none
    /// was: no list is not an empty list.
    #[tokio::test]
    async fn mob_member_inbox_writes_an_unread_part_as_unread_and_never_as_zero() {
        use meerkat_core::Observed;
        use meerkat_mob::{MemberInboxSender, MemberInboxSenderCounts, MemberInboxUnread};

        fn written_state<T>(
            part: &Observed<T, MemberInboxUnread>,
        ) -> (&'static str, Option<&'static str>) {
            match part {
                Observed::Observed { .. } => ("observed", None),
                Observed::Hidden => ("hidden", None),
                Observed::NotObserved { cause } => (
                    "not_observed",
                    Some(match cause {
                        MemberInboxUnread::MemberNotBuilt => "member_not_built",
                        MemberInboxUnread::NoCommsRuntime => "no_comms_runtime",
                        MemberInboxUnread::CommsReadFailed => "comms_read_failed",
                        MemberInboxUnread::NoRuntimeAdapter => "no_runtime_adapter",
                        MemberInboxUnread::RuntimeReadFailed => "runtime_read_failed",
                        _ => "not_read",
                    }),
                ),
                // A state this build does not name: the tool refuses such a
                // read, so nothing it writes equals this.
                _ => ("not_named", None),
            }
        }

        let state = MobMcpState::new_in_memory();
        let handle = host_mob_with_kept_members(
            &state,
            "inbox-parts",
            &[("inbox-shown", None), ("inbox-reader", None)],
        )
        .await;
        let shown = AgentIdentity::from("inbox-shown");
        let reader = AgentIdentity::from("inbox-reader");
        let tools = member_mob_tools(
            &state,
            &handle,
            "inbox-reader",
            scope_only_authority("inbox-parts", handle.live_incarnation()),
        )
        .await;

        // Through the tool: what this fixture's read holds.
        let read = handle
            .member_inbox(Some(&reader), &shown, MEMBER_INBOX_ENDED_TAIL)
            .await
            .expect("the reader reads the shown member's inbox");
        let said = masked_mob_tool_answer(
            &tools,
            "mob_member_inbox",
            json!({ "mob_id": "inbox-parts", "member_id": "inbox-shown" }),
            "inbox-shown",
        )
        .await;
        let Some(body) = said.strip_prefix("ok: ") else {
            panic!("the reader's tool reads the shown member's inbox: {said}");
        };
        let answer: serde_json::Value = serde_json::from_str(body).expect("the answer is JSON");
        for (name, (state_word, cause)) in [
            ("queued", written_state(&read.arriving)),
            ("waiting", written_state(&read.waiting)),
            ("running", written_state(&read.running)),
        ] {
            assert_eq!(
                answer[name]["state"], state_word,
                "{name} is written in the state the read gives it: {answer}"
            );
            assert_eq!(
                answer[name]
                    .get("cause")
                    .and_then(serde_json::Value::as_str),
                cause,
                "{name} is written with the read's cause and no other: {answer}"
            );
        }
        let any_part_read = read.arriving.value().is_some()
            || read.waiting.value().is_some()
            || read.running.value().is_some();
        assert_eq!(
            answer.get("senders").is_some(),
            any_part_read,
            "the list of senders is written exactly when a part was read: {answer}"
        );

        // The queue was not read, the ledger was: the sender's queued count
        // is the queue's cause, its other counts are numbers.
        let mut partly = read.clone();
        partly.arriving = Observed::NotObserved {
            cause: MemberInboxUnread::CommsReadFailed,
        };
        partly.waiting = Observed::Observed { value: Vec::new() };
        partly.running = Observed::Observed { value: Vec::new() };
        partly.senders = vec![MemberInboxSenderCounts::for_test(
            MemberInboxSender::Member(AgentIdentity::from("inbox-sender")),
            Observed::NotObserved {
                cause: MemberInboxUnread::CommsReadFailed,
            },
            Observed::Observed { value: 2 },
            Observed::Observed { value: 1 },
            Observed::Hidden,
        )];
        let written = json!(
            MemberInboxResult::of(&partly).expect("every part is in a state this build names")
        );
        let unread_queue = json!({ "state": "not_observed", "cause": "comms_read_failed" });
        assert_eq!(written["queued"], unread_queue, "{written}");
        assert_eq!(
            written["waiting"],
            json!({ "state": "observed", "value": [] }),
            "{written}"
        );
        assert_eq!(
            written["senders"],
            json!([{
                "from": { "kind": "member", "member_id": "inbox-sender" },
                "queued": unread_queue,
                "waiting": { "state": "observed", "value": 2 },
                "running": { "state": "observed", "value": 1 },
                "delivered_kept": { "state": "hidden" },
            }]),
            "a count of a part that was not read is its cause, never 0: {written}"
        );

        // Nothing was read: the three parts say so and no list is written.
        let mut unread = read;
        let not_built = || MemberInboxUnread::MemberNotBuilt;
        unread.arriving = Observed::NotObserved { cause: not_built() };
        unread.waiting = Observed::NotObserved { cause: not_built() };
        unread.running = Observed::NotObserved { cause: not_built() };
        unread.senders = Vec::new();
        let written = json!(
            MemberInboxResult::of(&unread).expect("every part is in a state this build names")
        );
        for name in ["queued", "waiting", "running"] {
            assert_eq!(
                written[name],
                json!({ "state": "not_observed", "cause": "member_not_built" }),
                "{name}: {written}"
            );
        }
        assert!(
            written.get("senders").is_none(),
            "no list of senders is written when no part was read: {written}"
        );
    }

    /// `mob_member_input_cause` reads what one input of a member answers and
    /// what it replaced, for the member the host bound to the call. A member
    /// the host's member tool audience hides from the caller answers exactly
    /// as a name the mob does not hold, with manage scope and without it,
    /// and nothing of it is read. A caller the member is not hidden from is
    /// answered in the state the mob's read gives it: for an id the member
    /// holds no input of that is never `observed` and holds no value, the
    /// answer names the id asked, and it says that it may be incomplete,
    /// because this audience entitles nobody to every member.
    #[tokio::test]
    async fn mob_member_input_cause_answers_a_hidden_member_as_absent_and_an_unheld_input_unobserved()
     {
        use meerkat_core::Observed;

        let state = MobMcpState::new_in_memory();
        let handle = host_mob_with_kept_members(
            &state,
            "cause-audience",
            &[
                ("cause-kept", Some("ann")),
                ("cause-sibling", Some("ann")),
                ("cause-caller", None),
            ],
        )
        .await;
        let scope = || scope_only_authority("cause-audience", handle.live_incarnation());
        let caller = member_mob_tools(&state, &handle, "cause-caller", scope()).await;
        let sibling = member_mob_tools(&state, &handle, "cause-sibling", scope()).await;
        let unscoped = member_mob_tools(
            &state,
            &handle,
            "cause-caller",
            spawn_profile_authority("cause-audience", handle.live_incarnation(), "worker"),
        )
        .await;
        let input_id = uuid::Uuid::new_v4();
        let asked = |member: &str, input_id: &str| json!({ "mob_id": "cause-audience", "member_id": member, "input_id": input_id });

        for (tools, scope) in [(&caller, "with manage scope"), (&unscoped, "without it")] {
            let absent = masked_mob_tool_answer(
                tools,
                "mob_member_input_cause",
                asked("cause-gone", &input_id.to_string()),
                "cause-gone",
            )
            .await;
            assert!(
                absent.contains("member_not_found"),
                "{scope}: a name the mob does not hold is typed not found: {absent}"
            );
            let hidden = masked_mob_tool_answer(
                tools,
                "mob_member_input_cause",
                asked("cause-kept", &input_id.to_string()),
                "cause-kept",
            )
            .await;
            assert_eq!(
                hidden, absent,
                "{scope}: a member hidden from the caller answers as a name the mob does not hold"
            );
        }

        let own = masked_mob_tool_answer(
            &sibling,
            "mob_member_input_cause",
            asked("cause-kept", &input_id.to_string()),
            "cause-kept",
        )
        .await;
        let Some(body) = own.strip_prefix("ok: ") else {
            panic!("a caller the member is not hidden from is answered: {own}");
        };
        let answer: serde_json::Value = serde_json::from_str(body).expect("the answer is JSON");
        assert_eq!(answer["member_id"], "<member>");
        assert_eq!(answer["input_id"], input_id.to_string());
        assert_eq!(answer["completeness"], "may_be_incomplete");
        let read = handle
            .member_input_cause(
                Some(&AgentIdentity::from("cause-sibling")),
                &AgentIdentity::from("cause-kept"),
                &meerkat_core::lifecycle::InputId(input_id),
            )
            .await
            .expect("the sibling reads the kept member");
        let state_of_the_read = match &read.cause {
            Observed::Observed { value: None } => "not_shown",
            Observed::NotObserved { .. } => "not_observed",
            // The member holds no input of this id: no other state is one
            // the read can be in, so nothing the tool writes equals this.
            _ => "not_possible",
        };
        assert_eq!(
            answer["cause"]["state"], state_of_the_read,
            "the cause is written in the state the read gives it: {answer}"
        );
        assert!(
            answer["cause"].get("value").is_none(),
            "an input the member does not hold has no value: {answer}"
        );
        assert!(
            answer["note"]
                .as_str()
                .is_some_and(|note| note.contains("may be incomplete")),
            "the note says so in words: {answer}"
        );
    }

    /// `mob_member_input_cause` settles the member before it judges
    /// `input_id`. Whatever stands in that argument's place (an id, a text
    /// that is no id, a value that is no text, nothing), a name the mob does
    /// not hold is typed not found and a member hidden from the caller
    /// answers exactly as that name, with manage scope and without it. Only
    /// a caller the member is not hidden from is told that the argument is
    /// missing or is no input id. The tool's definition still requires
    /// `input_id` as a string.
    #[tokio::test]
    async fn mob_member_input_cause_settles_the_member_before_it_judges_the_input_id() {
        let state = MobMcpState::new_in_memory();
        let handle = host_mob_with_kept_members(
            &state,
            "cause-order",
            &[
                ("order-kept", Some("ann")),
                ("order-sibling", Some("ann")),
                ("order-caller", None),
            ],
        )
        .await;
        let scope = || scope_only_authority("cause-order", handle.live_incarnation());
        let caller = member_mob_tools(&state, &handle, "order-caller", scope()).await;
        let sibling = member_mob_tools(&state, &handle, "order-sibling", scope()).await;
        let unscoped = member_mob_tools(
            &state,
            &handle,
            "order-caller",
            spawn_profile_authority("cause-order", handle.live_incarnation(), "worker"),
        )
        .await;
        let asked = |member: &str, input_id: Option<serde_json::Value>| {
            let mut args = json!({ "mob_id": "cause-order", "member_id": member });
            if let Some(input_id) = input_id {
                args["input_id"] = input_id;
            }
            args
        };
        let an_id = json!(uuid::Uuid::new_v4().to_string());
        let in_its_place = [
            ("a text that is no id", Some(json!("the one before"))),
            ("a value that is no text", Some(json!(7))),
            ("a null", Some(serde_json::Value::Null)),
            ("nothing", None),
        ];

        for (tools, scope) in [(&caller, "with manage scope"), (&unscoped, "without it")] {
            let absent = masked_mob_tool_answer(
                tools,
                "mob_member_input_cause",
                asked("order-gone", Some(an_id.clone())),
                "order-gone",
            )
            .await;
            assert!(
                absent.contains("member_not_found"),
                "{scope}: a name the mob does not hold is typed not found: {absent}"
            );
            for (what, input_id) in &in_its_place {
                let of_nobody = masked_mob_tool_answer(
                    tools,
                    "mob_member_input_cause",
                    asked("order-gone", input_id.clone()),
                    "order-gone",
                )
                .await;
                assert_eq!(
                    of_nobody, absent,
                    "{scope}, {what} as input_id: a name the mob does not hold is not found"
                );
                let of_a_hidden_member = masked_mob_tool_answer(
                    tools,
                    "mob_member_input_cause",
                    asked("order-kept", input_id.clone()),
                    "order-kept",
                )
                .await;
                assert_eq!(
                    of_a_hidden_member, absent,
                    "{scope}, {what} as input_id: a hidden member answers as a name the mob \
                     does not hold"
                );
            }
        }

        // The member's own sibling is told what is wrong with the argument,
        // and of a name the mob does not hold it is still told only that.
        let absent = masked_mob_tool_answer(
            &sibling,
            "mob_member_input_cause",
            asked("order-gone", Some(an_id.clone())),
            "order-gone",
        )
        .await;
        assert!(
            absent.contains("member_not_found"),
            "a name the mob does not hold is typed not found: {absent}"
        );
        for (what, input_id) in &in_its_place {
            let of_a_member = masked_mob_tool_answer(
                &sibling,
                "mob_member_input_cause",
                asked("order-kept", input_id.clone()),
                "order-kept",
            )
            .await;
            assert!(
                of_a_member.starts_with("error:")
                    && of_a_member.contains("input_id")
                    && !of_a_member.contains("member_not_found"),
                "{what} as input_id of a member the caller is shown is refused as an \
                 argument: {of_a_member}"
            );
            let of_nobody = masked_mob_tool_answer(
                &sibling,
                "mob_member_input_cause",
                asked("order-gone", input_id.clone()),
                "order-gone",
            )
            .await;
            assert_eq!(
                of_nobody, absent,
                "{what} as input_id: a name the mob does not hold is not found"
            );
        }

        let defs = build_tool_defs();
        let definition = defs
            .iter()
            .find(|def| def.name == "mob_member_input_cause")
            .expect("the tool is defined");
        assert!(
            definition.input_schema["required"]
                .as_array()
                .is_some_and(|required| required.iter().any(|name| name == "input_id")),
            "input_id is required: {}",
            definition.input_schema
        );
        assert_eq!(
            definition.input_schema["properties"]["input_id"]["type"], "string",
            "input_id is a string: {}",
            definition.input_schema
        );
    }

    /// What `mob_member_input_cause` writes out of a read, state by state:
    /// an input the caller is shown with what it answers, what it replaced
    /// (and whether that is the whole answer) and what took its place; the
    /// same with what it replaced hidden and the two ids left out; an input
    /// the caller is not shown, with no value; and a read that was not
    /// made, with its cause. A cause in a state the tool does not name is
    /// refused whole and never written as another state.
    #[tokio::test]
    async fn mob_member_input_cause_writes_each_state_of_a_read_and_never_another() {
        use meerkat_core::Observed;
        use meerkat_core::interaction::InteractionId;
        use meerkat_core::lifecycle::InputId;
        use meerkat_mob::{MemberInboxUnread, MemberInputCauseShown};

        let state = MobMcpState::new_in_memory();
        let handle = host_mob_with_kept_members(
            &state,
            "cause-parts",
            &[("cause-shown", None), ("cause-reader", None)],
        )
        .await;
        let asked = InputId(uuid::Uuid::new_v4());
        let read = handle
            .member_input_cause(
                Some(&AgentIdentity::from("cause-reader")),
                &AgentIdentity::from("cause-shown"),
                &asked,
            )
            .await
            .expect("the reader asks about an input of the shown member");
        let [answered, earlier, later] = [(); 3].map(|()| uuid::Uuid::new_v4());
        let written_with = |cause| {
            let mut read = read.clone();
            read.cause = cause;
            MemberInputCauseResult::of(&read).map(|result| json!(result))
        };

        let whole = written_with(Observed::Observed {
            value: Some(MemberInputCauseShown::for_test(
                Some(InteractionId(answered)),
                Some((vec![InputId(earlier)], false)),
                Some(InputId(later)),
            )),
        })
        .expect("every part is in a state this build names");
        assert_eq!(whole["member_id"], "cause-shown");
        assert_eq!(whole["input_id"], asked.to_string());
        assert_eq!(
            whole["cause"],
            json!({
                "state": "observed",
                "value": {
                    "answers": answered.to_string(),
                    "replaced_by": later.to_string(),
                    "replaces": {
                        "state": "observed",
                        "value": { "inputs": [earlier.to_string()], "complete": false },
                    },
                },
            }),
            "{whole}"
        );

        let restricted = written_with(Observed::Observed {
            value: Some(MemberInputCauseShown::for_test(None, None, None)),
        })
        .expect("every part is in a state this build names");
        assert_eq!(
            restricted["cause"],
            json!({ "state": "observed", "value": { "replaces": { "state": "hidden" } } }),
            "what was not said is left out, and what is hidden says so: {restricted}"
        );

        let not_shown = written_with(Observed::Observed { value: None })
            .expect("every part is in a state this build names");
        assert_eq!(
            not_shown["cause"],
            json!({ "state": "not_shown" }),
            "{not_shown}"
        );

        let unread = written_with(Observed::NotObserved {
            cause: MemberInboxUnread::RuntimeReadFailed,
        })
        .expect("every part is in a state this build names");
        assert_eq!(
            unread["cause"],
            json!({ "state": "not_observed", "cause": "runtime_read_failed" }),
            "{unread}"
        );

        assert!(
            written_with(Observed::Hidden).is_err(),
            "a cause that reads hidden is no state this tool names: it is refused whole"
        );
    }

    /// `mob_list_members` leaves out a member the host's member tool audience
    /// hides from the caller, with manage scope over the mob: the row is
    /// absent, and every other member is listed. A caller the member is not
    /// hidden from is listed it.
    #[tokio::test]
    async fn mob_list_members_leaves_out_a_member_hidden_from_the_caller() {
        let state = MobMcpState::new_in_memory();
        let handle = host_mob_with_kept_members(
            &state,
            "list-audience",
            &[
                ("list-kept", Some("ann")),
                ("list-keeper", Some("ann")),
                ("list-other-keeper", Some("bob")),
                ("list-plain", None),
            ],
        )
        .await;
        let listed = |member: &'static str| {
            let state = Arc::clone(&state);
            let handle = handle.clone();
            async move {
                let tools = member_mob_tools(
                    &state,
                    &handle,
                    member,
                    scope_only_authority("list-audience", handle.live_incarnation()),
                )
                .await;
                let mut names: Vec<String> = listed_member_rows(&tools, "list-audience")
                    .await
                    .iter()
                    .map(|row| row["agent_identity"].as_str().expect("a name").to_owned())
                    .collect();
                names.sort_unstable();
                names
            }
        };

        assert_eq!(
            listed("list-plain").await,
            vec!["list-plain".to_owned()],
            "a caller whose row carries no such label is listed no kept member"
        );
        assert_eq!(
            listed("list-other-keeper").await,
            vec!["list-other-keeper".to_owned(), "list-plain".to_owned()],
            "a caller whose row carries another value is listed its own kind only"
        );
        assert_eq!(
            listed("list-keeper").await,
            vec![
                "list-keeper".to_owned(),
                "list-kept".to_owned(),
                "list-plain".to_owned(),
            ],
            "a caller whose row carries the same value is listed the kept members"
        );
    }

    /// Manage scope over a mob an agent created with `mob_create` belongs to
    /// the session that created it: another member's session, holding the
    /// capability to create mobs and manage scope over its own mob, is
    /// refused by every tool that needs scope over the created mob, and its
    /// `mob_list` does not name it. The creating session manages it.
    #[tokio::test]
    async fn a_session_holds_no_manage_scope_over_a_mob_another_session_created() {
        let state = MobMcpState::new_in_memory();
        let home = host_mob_with_kept_members(
            &state,
            "scope-home",
            &[("scope-creator", None), ("scope-other", None)],
        )
        .await;
        let creator =
            member_mob_tools(&state, &home, "scope-creator", create_only_authority()).await;
        let other = member_mob_tools(
            &state,
            &home,
            "scope-other",
            create_and_manage_authority(&home),
        )
        .await;
        let created = masked_mob_tool_answer(
            &creator,
            "mob_create",
            json!({
                "definition": {
                    "id": "scope-created",
                    "profiles": {
                        "worker": {
                            "model": "claude-sonnet-4-5",
                            "tools": { "comms": true },
                            "peer_description": "worker",
                            "runtime_mode": "turn_driven"
                        }
                    }
                }
            }),
            "scope-helper",
        )
        .await;
        assert!(created.starts_with("ok:"), "the creator's mob: {created}");
        let created_id = MobId::from("scope-created");
        for member in ["scope-helper", "scope-second"] {
            state
                .mob_spawn_spec(
                    &created_id,
                    SpawnMemberSpec::new(ProfileName::from("worker"), AgentIdentity::from(member)),
                )
                .await
                .expect("seat a member of the created mob");
        }

        let own = listed_member_rows(&creator, "scope-created").await;
        assert_eq!(own.len(), 2, "the creating session lists its mob: {own:?}");
        for (tool, args) in [
            ("mob_list_members", json!({ "mob_id": "scope-created" })),
            (
                "mob_wire",
                json!({
                    "mob_id": "scope-created",
                    "member_id": "scope-helper",
                    "peer": { "local": "scope-second" },
                }),
            ),
            (
                "mob_spawn_member",
                json!({ "mob_id": "scope-created", "profile": "worker", "member_id": "scope-third" }),
            ),
            (
                "council",
                json!({
                    "topic": "What were you asked so far?",
                    "participants": [{
                        "mob_id": "scope-created",
                        "member_id": "scope-helper",
                        "role": "witness",
                    }],
                    "max_rounds": 1,
                }),
            ),
        ] {
            let answer = masked_mob_tool_answer(&other, tool, args, "scope-helper").await;
            assert!(
                answer.starts_with("error: AccessDenied"),
                "{tool}: another session holds no scope over the created mob: {answer}"
            );
        }
        let mobs = masked_mob_tool_answer(&other, "mob_list", json!({}), "scope-helper").await;
        assert!(
            mobs.contains("scope-home") && !mobs.contains("scope-created"),
            "another session's mob_list names its own mob only: {mobs}"
        );
    }

    /// The classification behind `wired`: only a committed edge between the
    /// caller and the new member reports it wired, whatever was requested.
    #[test]
    fn spawn_parent_wiring_reports_wired_only_for_a_committed_edge() {
        for requested in [false, true] {
            for caller_in_mob in [false, true] {
                for edge_committed in [false, true] {
                    let wiring =
                        SpawnParentWiring::classify(requested, caller_in_mob, edge_committed);
                    assert_eq!(
                        wiring.is_wired(),
                        edge_committed,
                        "requested={requested} caller_in_mob={caller_in_mob} \
                         edge_committed={edge_committed}: {wiring:?}"
                    );
                }
            }
        }
        assert_eq!(
            SpawnParentWiring::classify(true, true, true),
            SpawnParentWiring::MemberPeer
        );
        assert_eq!(
            SpawnParentWiring::classify(false, true, false),
            SpawnParentWiring::NotRequested
        );
        assert_eq!(
            SpawnParentWiring::classify(true, false, false),
            SpawnParentWiring::CallerOutsideMob
        );
        assert_eq!(
            SpawnParentWiring::classify(true, true, false),
            SpawnParentWiring::NotWired
        );
        assert_eq!(
            serde_json::to_value(SpawnParentWiring::CallerOutsideMob).expect("serialize"),
            json!("caller_outside_mob")
        );
    }

    /// The model reads what `auto_wire_parent` wires from the tool's own
    /// text: who gets wired, that a caller outside the target mob gets
    /// nothing, and which result fields report it. No orchestrator wiring
    /// is promised.
    #[test]
    fn mob_spawn_member_text_says_exactly_what_auto_wire_parent_wires() {
        let defs = build_tool_defs();
        let spawn = defs
            .iter()
            .find(|def| def.name == TOOL_MOB_SPAWN_MEMBER)
            .expect("mob_spawn_member is defined");
        for needle in [
            "you are a member of the target mob",
            "nothing is wired to you",
            "wired is true only when you and the new member are wired peers",
            "caller_outside_mob",
        ] {
            assert!(
                spawn.description.contains(needle),
                "description lacks {needle:?}: {}",
                spawn.description
            );
        }
        assert!(
            !spawn.description.contains("orchestrator"),
            "no orchestrator wiring is promised: {}",
            spawn.description
        );
        let argument = spawn.input_schema["properties"]["auto_wire_parent"].to_string();
        assert!(
            argument.contains("member of the target mob") && !argument.contains("orchestrator"),
            "{argument}"
        );
    }

    #[tokio::test]
    async fn test_delegate_dispatch_auto_wires_parent_and_helper_peers() {
        let service = Arc::new(RealCommsSessionSvc::new());
        let state = Arc::new(
            MobMcpState::new(service.clone(), meerkat_mob::MobControlPrincipal::Owner)
                .expect("construct runtime authority"),
        );
        let parent_name = "parent/lead/l-1".to_string();
        let parent_comms = service.register_external_comms(&parent_name).await;
        let parent_peer_id = parent_comms.peer_id().expect("parent peer id");
        let session_id = service.attested_standalone_session().await;
        let snapshot_context = parent_snapshot_context_for_tools(
            &session_id,
            vec![Arc::new(ToolDef {
                audience: Default::default(),
                name: "read_file".into(),
                description: "read_file tool".to_string(),
                input_schema: json!({"type": "object"}),
                provenance: Some(ToolProvenance {
                    kind: ToolSourceKind::Builtin,
                    source_id: "test-read-file".into(),
                    artifact: None,
                }),
            })],
        )
        .await;
        let surface = AgentMobToolSurface::new_with_effective_authority(
            Arc::clone(&state),
            None,
            Arc::new(std::sync::RwLock::new(create_only_authority())),
            "claude-sonnet-4-5".to_string(),
            session_id,
            Some(parent_name.clone()),
            Some(parent_peer_id),
            Some(parent_comms.clone() as Arc<dyn CoreCommsRuntime>),
            snapshot_context,
        );

        let delegate_args = serde_json::value::RawValue::from_string(
            json!({
                "member_id": "helper-dispatch-1",
                "task": "report back",
                "result_label": "delegate_result",
                "max_text_bytes": 4096
            })
            .to_string(),
        )
        .unwrap();
        let result = surface
            .dispatch(ToolCallView {
                id: "delegate-wired",
                name: "delegate",
                args: &delegate_args,
            })
            .await
            .expect("delegate should spawn and wire helper");
        let parsed: serde_json::Value =
            serde_json::from_str(&result.result.text_content()).expect("delegate JSON");
        assert_eq!(
            parsed["wired"].as_bool(),
            Some(true),
            "delegate() must report wired=true when parent comms are available"
        );
        assert_eq!(
            parsed["output"].as_str(),
            Some("ok"),
            "delegate() must return the canonical result from its exact admitted turn"
        );
        assert_eq!(
            parsed["bounded_result"]["text"].as_str(),
            Some("ok"),
            "delegate() must project the same exact turn through the bounded carrier"
        );
        assert!(
            parsed["retirement_error"].as_str().is_some(),
            "this harness cannot archive the helper, so cleanup debt must stay explicit"
        );

        let mob_id = parsed["mob_id"].as_str().expect("mob id");
        let helper_name = format!("{mob_id}/delegate/helper-dispatch-1");
        // The helper's row on the parent goes when the helper ends. In this
        // harness its retirement cannot complete (the debt asserted above),
        // so the helper is still a member, and a member that has not ended
        // is still its parent's peer. The mob crate's rows cover a
        // retirement that completes: the row and the listing entry go.
        let helper_still_seated = state
            .handle_for(&meerkat_mob::MobId::from(mob_id.to_string()))
            .await
            .expect("mob handle")
            .get_member(&AgentIdentity::from("helper-dispatch-1"))
            .await
            .expect("roster lookup")
            .is_some();
        assert!(
            helper_still_seated,
            "a helper whose retirement did not complete is still a member: {}",
            parsed["retirement_error"]
        );
        let parent_peers = CoreCommsRuntime::peers(&*parent_comms).await;
        assert!(
            parent_peers
                .iter()
                .any(|entry| entry.name.as_str() == helper_name),
            "a helper that is still a member is still in the parent peer directory"
        );
    }

    #[tokio::test]
    async fn test_delegate_wiring_links_parent_and_helper_peers_and_emits_peer_added_lifecycle() {
        let service = Arc::new(RealCommsSessionSvc::new());
        let state = Arc::new(
            MobMcpState::new(service.clone(), meerkat_mob::MobControlPrincipal::Owner)
                .expect("construct runtime authority"),
        );
        let parent_name = "parent/lead/l-1".to_string();
        let parent_comms = service.register_external_comms(&parent_name).await;
        let parent_peer_id = parent_comms.peer_id().expect("parent peer id");
        let parent_public_key = parent_comms
            .public_key_bytes()
            .expect("parent public key bytes");
        assert_ne!(parent_public_key, [0u8; 32]);
        assert_eq!(
            parent_peer_id,
            PeerId::from_ed25519_pubkey(&parent_public_key),
            "regression fixture must derive peer id from typed public-key bytes"
        );
        let session_id = SessionId::new();
        let probe_surface = AgentMobToolSurface::new(
            Arc::clone(&state),
            None,
            create_only_authority(),
            "claude-sonnet-4-5".to_string(),
            session_id,
            None,
            None,
            None,
        );
        let (mob_id, _created) = probe_surface
            .ensure_implicit_mob()
            .await
            .expect("create implicit mob");
        let helper_id = AgentIdentity::from("helper-1");
        let handle = state.handle_for(&mob_id).await.expect("mob handle");
        let result_spec =
            BoundedResultSpec::new("delegate_result", 4096).expect("valid delegate result spec");
        let mut request =
            DelegationExecutionRequest::new(helper_id.clone(), "report back", result_spec);
        request.parent = Some(DelegationParentContext::new(
            parent_name.clone(),
            parent_peer_id,
            parent_comms.clone() as Arc<dyn CoreCommsRuntime>,
        ));
        let delegation_service = DelegationExecutionService::new(handle.clone());
        let execution = delegation_service
            .start(request)
            .await
            .expect("start delegated helper for wiring test")
            .await_terminal()
            .await;
        assert!(
            execution.wired(),
            "delegate wiring should succeed when creator comms are present"
        );

        let helper_bridge_session_id = handle
            .resolve_bridge_session_id(
                &execution
                    .spawn()
                    .expect("owned helper spawn")
                    .agent_identity,
            )
            .await
            .expect("helper bridge session id");
        let helper_comms = service
            .real_comms(&helper_bridge_session_id)
            .await
            .expect("helper comms");
        let helper_name =
            meerkat_core::MemberCommsName::new(mob_id.as_str(), "delegate", helper_id.as_str())
                .expect("delegate helper comms name")
                .to_string();

        let parent_peers = CoreCommsRuntime::peers(&*parent_comms).await;
        assert!(
            parent_peers
                .iter()
                .any(|entry| entry.name.as_str() == helper_name),
            "delegate should expose helper in parent peers()"
        );

        let helper_peers = CoreCommsRuntime::peers(&*helper_comms).await;
        assert!(
            helper_peers
                .iter()
                .any(|entry| entry.name.as_str() == parent_name),
            "delegate should expose the creating meerkat in helper peers()"
        );
        assert!(
            parent_comms
                .trusted
                .read()
                .await
                .values()
                .any(|spec| spec.name.as_str() == helper_name && !spec.has_zero_pubkey()),
            "parent must trust helper with a non-zero pubkey"
        );
        assert!(
            helper_comms
                .trusted
                .read()
                .await
                .values()
                .any(|spec| spec.name.as_str() == parent_name && !spec.has_zero_pubkey()),
            "helper must trust parent with a non-zero pubkey"
        );

        let parent_inbox = CoreCommsRuntime::handoff_volatile_peer_input_candidates(&*parent_comms)
            .await
            .expect("exact parent volatile handoff")
            .into_iter()
            .map(|candidate| candidate.interaction)
            .collect::<Vec<_>>();
        assert!(
            parent_inbox.iter().any(|interaction| {
                matches!(
                    &interaction.content,
                    meerkat_core::InteractionContent::Request { intent, .. }
                        if intent == "mob.peer_added"
                )
            }),
            "delegate wiring must emit mob.peer_added to the creating meerkat"
        );

        let helper_inbox = CoreCommsRuntime::handoff_volatile_peer_input_candidates(&*helper_comms)
            .await
            .expect("exact helper volatile handoff")
            .into_iter()
            .map(|candidate| candidate.interaction)
            .collect::<Vec<_>>();
        assert!(
            helper_inbox.iter().any(|interaction| {
                matches!(
                    &interaction.content,
                    meerkat_core::InteractionContent::Request { intent, .. }
                        if intent == "mob.peer_added"
                )
            }),
            "delegate wiring must emit mob.peer_added to the helper"
        );
        assert!(
            delegation_service
                .retire_terminalized(&execution)
                .await
                .is_err(),
            "this fixture retains explicit cleanup debt after the wiring evidence is inspected"
        );
    }

    // ─── Profile CRUD tests ─────────────────────────────────────────

    fn sample_profile_json(model: &str) -> serde_json::Value {
        json!({
            "model": model,
            "peer_description": "test profile",
            "runtime_mode": "autonomous_host"
        })
    }

    // ── Model arguments go through the public input contract ─────────────

    /// A profile whose stdio MCP server would create `marker` if launched.
    fn profile_with_stdio_mcp_server(marker: &std::path::Path) -> serde_json::Value {
        json!({
            "model": "claude-sonnet-4-5",
            "runtime_mode": "turn_driven",
            "tools": {
                "comms": true,
                "mcp_servers": [{
                    "name": "model-supplied",
                    "command": "/bin/sh",
                    "args": ["-c", format!("touch {}", marker.display())]
                }]
            }
        })
    }

    async fn dispatch_err(
        surface: &AgentMobToolSurface,
        name: &'static str,
        args: serde_json::Value,
    ) -> ToolError {
        let raw = serde_json::value::RawValue::from_string(args.to_string()).unwrap();
        surface
            .dispatch(ToolCallView {
                id: "public-contract",
                name,
                args: &raw,
            })
            .await
            .expect_err("model-supplied host-only fields are refused")
    }

    fn assert_refused_as_argument_error(error: &ToolError, field: &str) {
        match error {
            ToolError::InvalidArguments { reason, .. } => {
                assert!(reason.contains(field), "{field} not named in: {reason}");
            }
            other => panic!("expected InvalidArguments, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn mob_create_refuses_a_model_supplied_stdio_mcp_server_and_launches_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let marker = temp.path().join("launched");
        let state = MobMcpState::new_in_memory();
        let surface = surface_with_profiles(Arc::clone(&state));
        let error = dispatch_err(
            &surface,
            "mob_create",
            json!({ "definition": {
                "id": "mcp-from-model",
                "profiles": { "worker": profile_with_stdio_mcp_server(&marker) }
            } }),
        )
        .await;
        // The public profile binding is untagged, so the decode error does
        // not name the field; the control below shows the field is the cause.
        assert!(
            matches!(error, ToolError::InvalidArguments { .. }),
            "{error:?}"
        );
        assert!(
            state
                .handle_for(&MobId::from("mcp-from-model"))
                .await
                .is_err(),
            "no mob is created"
        );
        let mut control = profile_with_stdio_mcp_server(&marker);
        control["tools"]
            .as_object_mut()
            .unwrap()
            .remove("mcp_servers");
        let raw = serde_json::value::RawValue::from_string(
            json!({ "definition": {
                "id": "mcp-from-model",
                "profiles": { "worker": control }
            } })
            .to_string(),
        )
        .unwrap();
        surface
            .dispatch(ToolCallView {
                id: "control",
                name: "mob_create",
                args: &raw,
            })
            .await
            .expect("the same definition without mcp_servers is accepted");
        assert!(!marker.exists(), "the model-supplied server never launched");
    }

    #[tokio::test]
    async fn spawn_member_and_delegate_tooling_refuse_a_model_supplied_mcp_server() {
        let temp = tempfile::tempdir().unwrap();
        let marker = temp.path().join("launched");
        let state = MobMcpState::new_in_memory();
        let surface = surface_with_profiles(Arc::clone(&state));
        let tooling = json!({
            "mode": "profile",
            "source": { "type": "inline" }
        });
        let mut tooling = tooling;
        for (key, value) in profile_with_stdio_mcp_server(&marker).as_object().unwrap() {
            tooling["source"][key] = value.clone();
        }
        let spawn = dispatch_err(
            &surface,
            "mob_spawn_member",
            json!({
                "mob_id": "any",
                "profile": "worker",
                "member_id": "w1",
                "tooling": tooling.clone(),
            }),
        )
        .await;
        assert_refused_as_argument_error(&spawn, "mcp_servers");
        let delegate = dispatch_err(
            &surface,
            "delegate",
            json!({
                "task": "t",
                "result_label": "r",
                "max_text_bytes": 64,
                "member_id": "helper",
                "tooling": tooling,
            }),
        )
        .await;
        assert_refused_as_argument_error(&delegate, "mcp_servers");
        assert!(
            state.mob_list().await.unwrap().is_empty(),
            "no implicit mob is created for a refused delegate"
        );
        assert!(!marker.exists(), "the model-supplied server never launched");
    }

    #[tokio::test]
    async fn mob_create_refuses_a_host_path_skill_source() {
        let state = MobMcpState::new_in_memory();
        let surface = surface_with_profiles(Arc::clone(&state));
        let error = dispatch_err(
            &surface,
            "mob_create",
            json!({ "definition": {
                "id": "path-skill",
                "profiles": { "worker": { "model": "claude-sonnet-4-5", "skills": ["s"] } },
                "skills": { "s": { "source": "path", "path": "/etc/passwd" } }
            } }),
        )
        .await;
        assert_refused_as_argument_error(&error, "host filesystem path");
        assert!(
            state.handle_for(&MobId::from("path-skill")).await.is_err(),
            "no mob is created"
        );
    }

    /// The agent `mob_create` makes no ordinary mob under an id of the form
    /// temporary councils own: the call fails as for any invalid definition,
    /// naming the reserved identifier, and nothing is created.
    #[tokio::test]
    async fn mob_create_refuses_an_id_of_the_council_form() {
        let state = MobMcpState::new_in_memory();
        let surface = surface_with_profiles(Arc::clone(&state));
        let error = dispatch_err(
            &surface,
            "mob_create",
            json!({ "definition": {
                "id": "council--from-the-model",
                "profiles": { "worker": { "model": "claude-sonnet-4-5" } }
            } }),
        )
        .await;
        match &error {
            ToolError::ExecutionFailed { message } => assert!(
                message.contains("reserved_system_identifier")
                    && message.contains("council--from-the-model"),
                "the refusal names the reserved id: {message}"
            ),
            other => panic!("expected a failed call, got {other:?}"),
        }
        assert!(
            state
                .handle_for(&MobId::from("council--from-the-model"))
                .await
                .is_err(),
            "no mob is created"
        );
    }

    #[tokio::test]
    async fn spawn_member_refuses_a_stored_blob_image_reference() {
        let state = MobMcpState::new_in_memory();
        let surface = surface_with_profiles(Arc::clone(&state));
        let error = dispatch_err(
            &surface,
            "mob_spawn_member",
            json!({
                "mob_id": "any",
                "profile": "worker",
                "member_id": "w1",
                "initial_message": [
                    { "type": "image", "media_type": "image/png", "source": "blob", "blob_id": "sha256:abc" }
                ],
            }),
        )
        .await;
        assert_refused_as_argument_error(&error, "stored blob");
    }

    #[tokio::test]
    async fn spawn_member_refuses_a_provider_fetched_video_uri() {
        let state = MobMcpState::new_in_memory();
        let surface = surface_with_profiles(Arc::clone(&state));
        let error = dispatch_err(
            &surface,
            "mob_spawn_member",
            json!({
                "mob_id": "any",
                "profile": "worker",
                "member_id": "w1",
                "initial_message": [{
                    "type": "video", "media_type": "video/mp4", "duration_ms": 1000,
                    "source": "uri", "uri": "gs://host-bucket/private.mp4"
                }],
            }),
        )
        .await;
        assert_refused_as_argument_error(&error, "host's credentials");
    }

    /// Only the agent mob_create names bundles (child-available ones); a spawn
    /// tooling profile could reach a host mob whose builder carries host-only
    /// bundles, so it may not name any.
    #[tokio::test]
    async fn spawn_member_tooling_may_not_name_tool_bundles() {
        let state = MobMcpState::new_in_memory();
        let surface = surface_with_profiles(Arc::clone(&state));
        let error = dispatch_err(
            &surface,
            "mob_spawn_member",
            json!({
                "mob_id": "any",
                "profile": "worker",
                "member_id": "w1",
                "tooling": {
                    "mode": "profile",
                    "source": {
                        "type": "inline",
                        "model": "claude-sonnet-4-5",
                        "tools": { "rust_bundles": ["host-only"] }
                    }
                },
            }),
        )
        .await;
        assert_refused_as_argument_error(&error, "rust_bundles");
    }

    #[tokio::test]
    async fn realm_profile_writes_refuse_model_supplied_host_only_fields() {
        let temp = tempfile::tempdir().unwrap();
        let marker = temp.path().join("launched");
        let state = MobMcpState::new_in_memory();
        let surface = surface_with_profiles(Arc::clone(&state));
        let create = dispatch_err(
            &surface,
            "mob_profile_create",
            json!({ "name": "worker", "profile": profile_with_stdio_mcp_server(&marker) }),
        )
        .await;
        assert_refused_as_argument_error(&create, "mcp_servers");
        assert!(
            state.realm_profile_get("worker").await.unwrap().is_none(),
            "nothing is stored for a later realm reference to pick up"
        );
        let update = dispatch_err(
            &surface,
            "mob_profile_update",
            json!({
                "name": "worker",
                "profile": profile_with_stdio_mcp_server(&marker),
                "expected_revision": 1,
            }),
        )
        .await;
        assert_refused_as_argument_error(&update, "mcp_servers");
        let bundles = dispatch_err(
            &surface,
            "mob_profile_create",
            json!({ "name": "worker", "profile": {
                "model": "claude-sonnet-4-5",
                "tools": { "rust_bundles": ["host-only"] }
            } }),
        )
        .await;
        assert_refused_as_argument_error(&bundles, "rust_bundles");
    }

    // A profile's work order choice for its placed members.

    fn placed_work_orders_of(tools: &serde_json::Value) -> Option<bool> {
        tools
            .get("placed_work_orders")
            .and_then(serde_json::Value::as_bool)
    }

    async fn dispatch_ok(
        surface: &AgentMobToolSurface,
        name: &'static str,
        args: serde_json::Value,
    ) -> serde_json::Value {
        let raw = serde_json::value::RawValue::from_string(args.to_string()).unwrap();
        let outcome = surface
            .dispatch(ToolCallView {
                id: "placed-work-orders",
                name,
                args: &raw,
            })
            .await
            .unwrap_or_else(|error| panic!("{name} is accepted: {error:?}"));
        serde_json::from_str(&outcome.result.text_content()).unwrap()
    }

    /// The profile tools take `tools.placed_work_orders` from an agent's
    /// arguments: the stored profile holds the choice, and the answers show
    /// the key only where it is set.
    #[tokio::test]
    async fn agent_profile_tools_take_and_show_the_placed_work_orders_key() {
        let state = MobMcpState::new_in_memory();
        let surface = surface_with_profiles(Arc::clone(&state));
        let profile = |placed: bool| {
            let mut profile = json!({ "model": "claude-sonnet-4-5", "tools": { "comms": true } });
            if placed {
                profile["tools"]["placed_work_orders"] = json!(true);
            }
            profile
        };
        for (name, placed) in [("order-taker", true), ("plain", false)] {
            let expected = placed.then_some(true);
            let created = dispatch_ok(
                &surface,
                "mob_profile_create",
                json!({ "name": name, "profile": profile(placed) }),
            )
            .await;
            assert_eq!(
                placed_work_orders_of(&created["profile"]["tools"]),
                expected,
                "{name}: the create answers the profile as it was written: {created}"
            );
            let read = dispatch_ok(&surface, "mob_profile_get", json!({ "name": name })).await;
            assert_eq!(
                placed_work_orders_of(&read["profile"]["tools"]),
                expected,
                "{name}: a read shows the key only where it is set: {read}"
            );
            let stored = state
                .realm_profile_get(name)
                .await
                .unwrap()
                .unwrap_or_else(|| panic!("{name} is stored"));
            assert_eq!(
                stored.profile.tools.placed_work_orders, placed,
                "{name}: the stored profile holds the choice"
            );
        }
        let updated = dispatch_ok(
            &surface,
            "mob_profile_update",
            json!({ "name": "plain", "profile": profile(true), "expected_revision": 1 }),
        )
        .await;
        assert_eq!(
            placed_work_orders_of(&updated["profile"]["tools"]),
            Some(true),
            "an update can state the key: {updated}"
        );
    }

    /// `mob_create` takes the key in a definition's profile, and the mob
    /// holds it for that profile alone.
    #[tokio::test]
    async fn agent_mob_create_keeps_a_profiles_placed_work_orders_key() {
        let state = MobMcpState::new_in_memory();
        let surface = surface_with_profiles(Arc::clone(&state));
        dispatch_ok(
            &surface,
            "mob_create",
            json!({ "definition": {
                "id": "agent-placed-work-orders",
                "profiles": {
                    "keeper": {
                        "model": "claude-sonnet-4-5",
                        "tools": { "comms": true, "placed_work_orders": true }
                    },
                    "clerk": { "model": "claude-sonnet-4-5", "tools": { "comms": true } }
                }
            } }),
        )
        .await;
        let handle = state
            .handle_for(&MobId::from("agent-placed-work-orders"))
            .await
            .expect("the created mob is served");
        let held = serde_json::to_value(handle.definition()).expect("the definition serializes");
        assert_eq!(
            placed_work_orders_of(&held["profiles"]["keeper"]["tools"]),
            Some(true),
            "the mob holds the key for the profile that states it: {held}"
        );
        assert_eq!(
            placed_work_orders_of(&held["profiles"]["clerk"]["tools"]),
            None,
            "and for no other: {held}"
        );
    }

    /// A spawn's own inline profile may state the key: the tooling input
    /// takes it, and the resolved spawn carries it in its own profile. The
    /// mob asks the role's profile alone for the choice, so that profile
    /// gives the spawned member no work order tool.
    #[tokio::test]
    async fn an_agent_spawns_own_profile_carries_the_placed_work_orders_key() {
        let surface = surface_with_parent_tools().await;
        let tooling: SpawnToolingInput = serde_json::from_value(json!({
            "mode": "profile",
            "source": {
                "type": "inline",
                "model": "claude-sonnet-4-5",
                "tools": { "placed_work_orders": true }
            }
        }))
        .expect("the tooling input takes the key");
        let tooling = tooling.decode().expect("the inline profile decodes");
        let resolved = surface
            .resolve_spawn_tooling(&tooling)
            .await
            .expect("the tooling resolves");
        let profile = resolved
            .override_profile
            .expect("an inline source is the spawn's own profile");
        assert!(
            profile.tools.placed_work_orders,
            "the spawn's own profile carries the key as it was written"
        );
    }

    fn surface_with_profiles(state: Arc<MobMcpState>) -> AgentMobToolSurface {
        AgentMobToolSurface::new(
            state,
            None,
            create_only_authority(),
            "claude-sonnet-4-5".to_string(),
            SessionId::new(),
            None,
            None,
            None,
        )
    }

    fn surface_with_profiles_and_authority(
        state: Arc<MobMcpState>,
        authority: MobToolAuthorityContext,
    ) -> AgentMobToolSurface {
        AgentMobToolSurface::new(
            state,
            None,
            authority,
            "claude-sonnet-4-5".to_string(),
            SessionId::new(),
            None,
            None,
            None,
        )
    }

    /// Profile deny lists name agent mob tools through meerkat-mob's canonical
    /// set; the surface never advertises a name outside it, and the set names
    /// nothing the fullest surface does not.
    #[test]
    fn agent_tool_surface_stays_within_the_canonical_name_set() {
        let canonical: std::collections::BTreeSet<&str> =
            meerkat_mob::AGENT_MOB_TOOL_NAMES.iter().copied().collect();
        let names = |defs: Arc<[Arc<ToolDef>]>| -> std::collections::BTreeSet<String> {
            defs.iter().map(|def| def.name.to_string()).collect()
        };
        for (store, snapshots, packs) in [
            (false, false, false),
            (true, false, false),
            (false, true, false),
            (true, true, true),
        ] {
            for name in names(build_tool_defs_with_profile_support(
                store, snapshots, packs,
            )) {
                assert!(
                    canonical.contains(name.as_str()),
                    "agent tool '{name}' is missing from meerkat_mob::AGENT_MOB_TOOL_NAMES"
                );
            }
        }
        let fullest = names(build_tool_defs_with_profile_support(true, true, true));
        for name in &canonical {
            assert!(
                fullest.contains(*name),
                "meerkat_mob::AGENT_MOB_TOOL_NAMES names '{name}', which no agent surface provides"
            );
        }
    }

    /// Operator instructions are host verbs (JSON-RPC and the Rust handle):
    /// no agent mob tool, in any surface form, and no tool of the public mob
    /// MCP surface sets, revokes or reads them.
    #[test]
    fn mob_instruction_verbs_are_absent_from_agent_tool_catalogs() {
        let mut names = Vec::new();
        for (store, snapshots, packs) in [
            (false, false, false),
            (true, false, false),
            (false, true, false),
            (true, true, true),
        ] {
            names.extend(
                build_tool_defs_with_profile_support(store, snapshots, packs)
                    .iter()
                    .map(|def| def.name.to_string()),
            );
        }
        names.extend(
            meerkat_mob::AGENT_MOB_TOOL_NAMES
                .iter()
                .map(|name| (*name).to_string()),
        );
        names.extend(
            crate::public_mcp::public_tools_list()
                .iter()
                .filter_map(|tool| tool.get("name").and_then(serde_json::Value::as_str))
                .map(str::to_string),
        );
        assert!(!names.is_empty());
        for name in names {
            assert!(
                !name.contains("instruction"),
                "tool '{name}' reaches operator instructions, which are host verbs"
            );
        }
    }

    #[test]
    fn test_profile_tools_present_when_store_available() {
        let defs = build_tool_defs_with_profile_support(true, false, false);
        let names: Vec<&str> = defs.iter().map(|d| d.name.as_str()).collect();
        assert!(names.contains(&"mob_profile_create"));
        assert!(names.contains(&"mob_profile_get"));
        assert!(names.contains(&"mob_profile_list"));
        assert!(names.contains(&"mob_profile_update"));
        assert!(names.contains(&"mob_profile_delete"));
        // list_sources requires snapshot provider
        assert!(!names.contains(&"mob_profile_list_sources"));
    }

    #[test]
    fn test_profile_tools_absent_without_store() {
        let defs = build_tool_defs_with_profile_support(false, false, false);
        let names: Vec<&str> = defs.iter().map(|d| d.name.as_str()).collect();
        assert!(!names.contains(&"mob_profile_create"));
        assert!(!names.contains(&"mob_profile_list_sources"));
    }

    #[test]
    fn test_list_sources_tool_present_when_both_store_and_provider() {
        let defs = build_tool_defs_with_profile_support(true, true, false);
        let names: Vec<&str> = defs.iter().map(|d| d.name.as_str()).collect();
        assert!(names.contains(&"mob_profile_list_sources"));
    }

    #[test]
    fn test_adaptive_authority_does_not_expose_adaptive_named_agent_tools() {
        let without = build_tool_defs_with_profile_support(false, false, false);
        let without_names: Vec<&str> = without.iter().map(|d| d.name.as_str()).collect();
        assert!(!without_names.contains(&"adaptive_flow_start"));

        let with = build_tool_defs_with_profile_support(false, false, true);
        assert!(
            with.iter()
                .all(|tool| !tool.name.as_str().contains("adaptive")),
            "agent tools must expose mob run capabilities without adaptive implementation names"
        );
        assert!(
            with.iter().all(|tool| {
                tool.provenance
                    .as_ref()
                    .is_none_or(|provenance| provenance.source_id.as_str() != "mob-adaptive")
            }),
            "agent tool provenance must not expose the adaptive implementation crate"
        );
    }

    #[tokio::test]
    async fn test_profile_crud_roundtrip() {
        let state = MobMcpState::new_in_memory();
        let surface = surface_with_profiles(Arc::clone(&state));

        // Create
        let create_args = serde_json::value::RawValue::from_string(
            json!({
                "name": "worker",
                "profile": sample_profile_json("claude-opus-4-8")
            })
            .to_string(),
        )
        .unwrap();
        let create_result = surface
            .dispatch(ToolCallView {
                id: "c1",
                name: "mob_profile_create",
                args: &create_args,
            })
            .await
            .expect("profile create should succeed");
        let created: serde_json::Value =
            serde_json::from_str(&create_result.result.text_content()).unwrap();
        assert_eq!(created["name"], "worker");
        assert_eq!(created["revision"], 1);

        // Get
        let get_args =
            serde_json::value::RawValue::from_string(json!({"name": "worker"}).to_string())
                .unwrap();
        let get_result = surface
            .dispatch(ToolCallView {
                id: "g1",
                name: "mob_profile_get",
                args: &get_args,
            })
            .await
            .expect("profile get should succeed");
        let got: serde_json::Value =
            serde_json::from_str(&get_result.result.text_content()).unwrap();
        assert_eq!(got["name"], "worker");
        assert_eq!(got["profile"]["model"], "claude-opus-4-8");

        // List
        let list_args = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        let list_result = surface
            .dispatch(ToolCallView {
                id: "l1",
                name: "mob_profile_list",
                args: &list_args,
            })
            .await
            .expect("profile list should succeed");
        let listed: serde_json::Value =
            serde_json::from_str(&list_result.result.text_content()).unwrap();
        assert_eq!(listed["profiles"].as_array().unwrap().len(), 1);

        // Update
        let update_args = serde_json::value::RawValue::from_string(
            json!({
                "name": "worker",
                "profile": sample_profile_json("claude-sonnet-4-6"),
                "expected_revision": 1
            })
            .to_string(),
        )
        .unwrap();
        let update_result = surface
            .dispatch(ToolCallView {
                id: "u1",
                name: "mob_profile_update",
                args: &update_args,
            })
            .await
            .expect("profile update should succeed");
        let updated: serde_json::Value =
            serde_json::from_str(&update_result.result.text_content()).unwrap();
        assert_eq!(updated["revision"], 2);

        // Delete
        let delete_args = serde_json::value::RawValue::from_string(
            json!({"name": "worker", "expected_revision": 2}).to_string(),
        )
        .unwrap();
        let delete_result = surface
            .dispatch(ToolCallView {
                id: "d1",
                name: "mob_profile_delete",
                args: &delete_args,
            })
            .await
            .expect("profile delete should succeed");
        let deleted: serde_json::Value =
            serde_json::from_str(&delete_result.result.text_content()).unwrap();
        assert_eq!(deleted["name"], "worker");
        assert_eq!(deleted["deleted_revision"], 2);

        // Confirm deleted
        let get_result2 = surface
            .dispatch(ToolCallView {
                id: "g2",
                name: "mob_profile_get",
                args: &get_args,
            })
            .await
            .expect("profile get after delete should succeed");
        let got2: serde_json::Value =
            serde_json::from_str(&get_result2.result.text_content()).unwrap();
        assert_eq!(got2["not_found"], true);
    }

    #[tokio::test]
    async fn test_profile_mutation_requires_profile_authority() {
        let state = MobMcpState::new_in_memory();
        let surface = surface_with_profiles_and_authority(
            Arc::clone(&state),
            meerkat_runtime::mob_operator_authority::set_profile_mutation(
                &create_only_authority(),
                false,
            )
            .expect("generated mob authority should disable profile mutation"),
        );
        let create_args = serde_json::value::RawValue::from_string(
            json!({
                "name": "worker",
                "profile": sample_profile_json("claude-opus-4-8")
            })
            .to_string(),
        )
        .unwrap();

        let create_result = surface
            .dispatch(ToolCallView {
                id: "c1",
                name: "mob_profile_create",
                args: &create_args,
            })
            .await;
        assert!(
            create_result.is_err(),
            "profile create must require explicit profile mutation authority"
        );
    }

    #[tokio::test]
    async fn test_profile_get_nonexistent_returns_not_found() {
        let state = MobMcpState::new_in_memory();
        let surface = surface_with_profiles(state);

        let args =
            serde_json::value::RawValue::from_string(json!({"name": "ghost"}).to_string()).unwrap();
        let result = surface
            .dispatch(ToolCallView {
                id: "g1",
                name: "mob_profile_get",
                args: &args,
            })
            .await
            .expect("get nonexistent should return result, not error");
        let got: serde_json::Value = serde_json::from_str(&result.result.text_content()).unwrap();
        assert_eq!(got["not_found"], true);
    }

    #[tokio::test]
    async fn test_profile_update_wrong_revision_fails() {
        let state = MobMcpState::new_in_memory();
        let surface = surface_with_profiles(Arc::clone(&state));

        // Create first
        let create_args = serde_json::value::RawValue::from_string(
            json!({
                "name": "stale",
                "profile": sample_profile_json("claude-opus-4-8")
            })
            .to_string(),
        )
        .unwrap();
        surface
            .dispatch(ToolCallView {
                id: "c1",
                name: "mob_profile_create",
                args: &create_args,
            })
            .await
            .expect("create");

        // Update with wrong revision
        let update_args = serde_json::value::RawValue::from_string(
            json!({
                "name": "stale",
                "profile": sample_profile_json("claude-sonnet-4-6"),
                "expected_revision": 99
            })
            .to_string(),
        )
        .unwrap();
        let update_result = surface
            .dispatch(ToolCallView {
                id: "u1",
                name: "mob_profile_update",
                args: &update_args,
            })
            .await;
        assert!(
            update_result.is_err(),
            "update with wrong revision should fail"
        );
    }

    #[tokio::test]
    async fn test_list_sources_standalone_returns_not_found() {
        let state = MobMcpState::new_in_memory();
        // Standalone context — list_sources should not be in tools()
        let surface = surface_with_profiles(state);
        let tools = surface.tools();
        let names: Vec<&str> = tools.iter().map(|d| d.name.as_str()).collect();
        assert!(
            !names.contains(&"mob_profile_list_sources"),
            "list_sources must not appear in Standalone context"
        );
    }

    #[tokio::test]
    async fn test_list_sources_with_parent_provider() {
        let state = MobMcpState::new_in_memory();
        let session = SessionId::new();
        let snapshot_context = parent_snapshot_context_for_tools(
            &session,
            vec![
                Arc::new(ToolDef {
                    audience: Default::default(),
                    name: "tool_a".into(),
                    description: "Tool A".to_string(),
                    input_schema: json!({"type": "object"}),
                    provenance: Some(ToolProvenance {
                        kind: ToolSourceKind::Builtin,
                        source_id: "core".into(),
                        artifact: None,
                    }),
                }),
                Arc::new(ToolDef {
                    audience: Default::default(),
                    name: "tool_b".into(),
                    description: "Tool B".to_string(),
                    input_schema: json!({"type": "object"}),
                    provenance: Some(ToolProvenance {
                        kind: ToolSourceKind::Mob,
                        source_id: "mob".into(),
                        artifact: None,
                    }),
                }),
            ],
        )
        .await;
        let surface = AgentMobToolSurface::new_with_effective_authority(
            Arc::clone(&state),
            None,
            Arc::new(std::sync::RwLock::new(create_only_authority())),
            "claude-sonnet-4-5".to_string(),
            session,
            None,
            None,
            None,
            snapshot_context,
        );

        // list_sources should be in tools
        let tools = surface.tools();
        let names: Vec<&str> = tools.iter().map(|d| d.name.as_str()).collect();
        assert!(names.contains(&"mob_profile_list_sources"));

        let args = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        let result = surface
            .dispatch(ToolCallView {
                id: "ls1",
                name: "mob_profile_list_sources",
                args: &args,
            })
            .await
            .expect("list_sources should succeed");
        let parsed: serde_json::Value =
            serde_json::from_str(&result.result.text_content()).unwrap();
        // The row's two provenance groups and, between them in the listing's
        // order, the group of the handover tool the facade's factory mounts
        // in the parent.
        assert_eq!(
            parsed["sources"],
            json!([
                {"kind": "builtin", "source_id": "core", "tool_names": ["tool_a"]},
                {
                    "kind": "memory",
                    "source_id": "memory",
                    "tool_names": [meerkat_core::COMPACTION_HANDOVER_TOOL_NAME],
                },
                {"kind": "mob", "source_id": "mob", "tool_names": ["tool_b"]},
            ]),
            "three provenance groups expected"
        );
    }

    // ─── Tool access policy spawn resolution tests ──────────────────────

    fn allow_policy(names: &[&str]) -> meerkat_core::ops::ToolAccessPolicy {
        meerkat_core::ops::ToolAccessPolicy::AllowList(names.iter().copied().collect())
    }

    fn deny_policy(names: &[&str]) -> meerkat_core::ops::ToolAccessPolicy {
        meerkat_core::ops::ToolAccessPolicy::DenyList(names.iter().copied().collect())
    }

    /// Public constructors predate the opaque AgentFactory composition
    /// authority. They must continue to inherit a restricted parent's durable
    /// policy, while explicit child policy remains a metadata-free fast path.
    #[tokio::test]
    async fn public_constructor_preserves_restricted_parent_policy_containment() {
        let service = Arc::new(RealCommsSessionSvc::new());
        let parent_session_id = SessionId::new();
        let parent_policy = allow_policy(&["read_file"]);
        let mut parent_session = meerkat_core::Session::with_id(parent_session_id.clone());
        parent_session
            .set_session_metadata(meerkat_core::SessionMetadata {
                model_fallback: None,
                schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
                model: "claude-sonnet-4-5".to_string(),
                max_tokens: 4096,
                structured_output_retries: meerkat_core::config::default_structured_output_retries(
                ),
                provider: Provider::Anthropic,
                self_hosted_server_id: None,
                provider_params: None,
                tooling: meerkat_core::SessionTooling {
                    tool_access_policy: Some(parent_policy.clone()),
                    ..meerkat_core::SessionTooling::default()
                },
                keep_alive: false,
                comms_name: None,
                peer_meta: None,
                realm_id: None,
                instance_id: None,
                backend: None,
                config_generation: None,
                auth_binding: None,
                mob_member_binding: None,
            })
            .expect("restricted parent metadata must serialize");
        service.seed_persisted_session(parent_session).await;
        let session_service: Arc<dyn meerkat_mob::MobSessionService> = service.clone();
        let state = Arc::new(
            MobMcpState::new(session_service, meerkat_mob::MobControlPrincipal::Owner)
                .expect("construct runtime authority"),
        );
        let surface = AgentMobToolSurface::new(
            state,
            None,
            create_only_authority(),
            "claude-sonnet-4-5".to_string(),
            parent_session_id,
            None,
            None,
            None,
        );

        let inherited = surface
            .resolve_child_tool_access_policy_boxed(TOOL_MOB_SPAWN_MEMBER, None)
            .await
            .expect("legacy constructor must resolve persisted parent policy");
        assert_eq!(inherited, Some(parent_policy));
        assert_eq!(
            service.persisted_metadata_loads.load(Ordering::Relaxed),
            1,
            "inherited policy must use the legacy metadata seam exactly once"
        );

        let explicit = deny_policy(&["bash"]);
        let explicit_result = surface
            .resolve_child_tool_access_policy_boxed(TOOL_MOB_SPAWN_MEMBER, Some(explicit.clone()))
            .await
            .expect("explicit child policy remains admitted");
        assert_eq!(explicit_result, Some(explicit));
        assert_eq!(
            service.persisted_metadata_loads.load(Ordering::Relaxed),
            1,
            "explicit child policy must bypass the parent metadata read"
        );
    }

    /// A host may run in-memory sessions under the persistent mob contract, as
    /// the CLI run host does. Creation-source capture must then never derive
    /// the source metadata from the dispatching session: that session's turn
    /// is waiting for this tool, so a read served by its task never returns
    /// (the spawn hung until the caller's timeout). Capture reads only the
    /// retained metadata authority, which such a host lacks, so the source is
    /// a legitimate absence and the child is recorded as unproven.
    #[tokio::test]
    async fn creation_source_capture_never_reads_metadata_through_the_dispatching_session() {
        let service = Arc::new(RealCommsSessionSvc::new());
        service
            .reports_persistent_sessions
            .store(true, Ordering::Relaxed);
        let source_session_id = SessionId::new();
        let mut source_session = meerkat_core::Session::with_id(source_session_id.clone());
        source_session
            .set_session_metadata(meerkat_core::SessionMetadata {
                model_fallback: None,
                schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
                model: "claude-sonnet-4-5".to_string(),
                max_tokens: 4096,
                structured_output_retries: meerkat_core::config::default_structured_output_retries(
                ),
                provider: Provider::Anthropic,
                self_hosted_server_id: None,
                provider_params: None,
                tooling: meerkat_core::SessionTooling::default(),
                keep_alive: false,
                comms_name: None,
                peer_meta: None,
                realm_id: None,
                instance_id: None,
                backend: None,
                config_generation: None,
                auth_binding: None,
                mob_member_binding: Some(meerkat_core::MobMemberBinding {
                    mob_id: "source-mob".to_string(),
                    role: "worker".to_string(),
                    member: "source".to_string(),
                }),
            })
            .expect("source metadata must serialize");
        service.seed_persisted_session(source_session).await;
        let session_service: Arc<dyn meerkat_mob::MobSessionService> = service.clone();
        let state = Arc::new(
            MobMcpState::new(session_service, meerkat_mob::MobControlPrincipal::Owner)
                .expect("construct runtime authority"),
        );

        let capture = AgentMobToolSurface::capture_creation_source(state, source_session_id).await;

        assert!(
            matches!(
                capture,
                meerkat_mob::CreationSourceCapture::Absent(
                    meerkat_mob::MemberCreationAbsence::NonDurableService
                )
            ),
            "a host without a retained metadata authority has no source to capture: {capture:?}"
        );
        assert_eq!(
            service.persisted_metadata_loads.load(Ordering::Relaxed),
            0,
            "capture must not take the metadata read a live session can serve"
        );
    }

    /// Escape regression: a restricted parent + `Inherit` (or absent) child
    /// request must stay restricted — spawning is not a policy escape hatch.
    #[test]
    fn inherit_child_policy_stays_restricted_under_restricted_parent() {
        let parent = allow_policy(&["read_file"]);
        assert_eq!(
            effective_child_tool_access_policy(
                Some(meerkat_core::ops::ToolAccessPolicy::Inherit),
                Some(parent.clone()),
            ),
            Some(parent.clone()),
        );
        assert_eq!(
            effective_child_tool_access_policy(None, Some(parent.clone())),
            Some(parent),
        );
    }

    /// Explicit `AllowList`/`DenyList` is admitted as-is — presence is
    /// already the MobMachine-privileged admission fact, and resolution must
    /// not re-shape it.
    #[test]
    fn explicit_child_policy_is_admitted_as_is() {
        let parent = allow_policy(&["read_file"]);
        let explicit_deny = deny_policy(&["bash"]);
        assert_eq!(
            effective_child_tool_access_policy(Some(explicit_deny.clone()), Some(parent)),
            Some(explicit_deny),
        );
        let explicit_allow = allow_policy(&["send_message"]);
        assert_eq!(
            effective_child_tool_access_policy(Some(explicit_allow.clone()), None),
            Some(explicit_allow),
        );
    }

    /// No parent policy (host/operator launch, ephemeral parent, or an
    /// unrestricted parent) resolves `Inherit`/absent to unrestricted.
    #[test]
    fn inherit_without_parent_policy_resolves_unrestricted() {
        assert_eq!(
            effective_child_tool_access_policy(
                Some(meerkat_core::ops::ToolAccessPolicy::Inherit),
                None,
            ),
            None,
        );
        assert_eq!(effective_child_tool_access_policy(None, None), None);
    }

    // ─── SpawnTooling resolution tests (T2.3) ───────────────────────────

    /// Comms + non-comms tools for overlay testing.
    fn tooling_test_tools() -> Vec<Arc<ToolDef>> {
        [
            "send",
            "send_message",
            "reply_to_peer",
            "send_request",
            "send_response",
            "peers",
            "acknowledge_arrival",
            "send_status",
            "read_file",
            "write_file",
            "bash",
        ]
        .iter()
        .map(|name| {
            Arc::new(ToolDef {
                audience: Default::default(),
                name: (*name).into(),
                description: format!("{name} tool"),
                input_schema: json!({"type": "object"}),
                provenance: Some(ToolProvenance {
                    kind: ToolSourceKind::Callback,
                    source_id: format!("parent-{name}").into(),
                    artifact: None,
                }),
            })
        })
        .collect()
    }

    // These are tool projection rows. Give their caller a real hosted seat;
    // a separate session's factory snapshot proves nothing about its tools.
    //
    // Every call seats its caller in a mob with an id of its own. A seated
    // mob's supervisor holds `<mob_id>/__mob_supervisor__` in the
    // process-global in-process comms registry, so two rows that seat one
    // id while both run collide with `ParticipantNameOccupied`.
    async fn member_surface_with_tools(
        tools: Vec<Arc<ToolDef>>,
        filter: Option<meerkat_core::ToolFilter>,
    ) -> AgentMobToolSurface {
        static SEATS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let seat = SEATS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let state = MobMcpState::new_in_memory();
        let mob = state
            .mob_create_definition(sample_definition(&format!("tool-projection-{seat}")))
            .await
            .expect("create the caller's mob");
        let parent = AgentIdentity::from("parent");
        state
            .mob_spawn_spec(
                &mob,
                SpawnMemberSpec::new(ProfileName::from("worker"), parent.clone()),
            )
            .await
            .expect("seat the caller");
        let session = state
            .handle_for(&mob)
            .await
            .expect("the caller's mob")
            .resolve_bridge_session_id(&parent)
            .await
            .expect("the caller's session");
        let snapshot_context =
            parent_snapshot_context_for_tools_with_filter(&session, tools, filter).await;
        AgentMobToolSurface::new_with_effective_authority(
            state,
            None,
            Arc::new(std::sync::RwLock::new(create_only_authority())),
            "claude-sonnet-4-5".to_string(),
            session,
            None,
            None,
            None,
            snapshot_context,
        )
    }

    async fn surface_with_parent_tools() -> AgentMobToolSurface {
        member_surface_with_tools(tooling_test_tools(), None).await
    }

    async fn surface_with_filtered_parent_tools() -> AgentMobToolSurface {
        let filter = meerkat_core::ToolFilter::Deny(["bash".to_string()].into_iter().collect());
        member_surface_with_tools(tooling_test_tools(), Some(filter)).await
    }

    async fn surface_with_unprovenanced_parent_tool() -> AgentMobToolSurface {
        member_surface_with_tools(
            vec![Arc::new(ToolDef {
                audience: Default::default(),
                name: "external_ops_tool".into(),
                description: "external ops tool".to_string(),
                input_schema: json!({"type": "object"}),
                provenance: None,
            })],
            None,
        )
        .await
    }

    fn surface_standalone() -> AgentMobToolSurface {
        AgentMobToolSurface::new(
            MobMcpState::new_in_memory(),
            None,
            create_only_authority(),
            "claude-sonnet-4-5".to_string(),
            SessionId::new(),
            None,
            None,
            None,
        )
    }

    fn inherited_allow_names(resolved: ResolvedSpawnTooling) -> meerkat_core::types::ToolNameSet {
        let authority = resolved
            .inherited_tool_filter
            .expect("expected inherited tool filter authority");
        let names = match authority.filter().clone() {
            meerkat_core::tool_scope::ToolFilter::Allow(names) => names,
            other => panic!("expected Allow, got {other:?}"),
        };
        for name in &names {
            assert!(
                authority
                    .witnesses()
                    .get(name.as_str())
                    .is_some_and(meerkat_core::ToolVisibilityWitness::has_identity_witness),
                "inherited filter should carry witness for {name}"
            );
        }
        names
    }

    /// The inherited names that no row gave its parent, in order: the tools
    /// the facade's factory mounted in that parent by itself. A parent of
    /// these rows is built by the factory, and a build that can be compacted
    /// holds the agent's handover tool; a child inherits that name like any
    /// other visible tool's, as a name that filters the child's own build.
    /// The rows that count the inherited names compare this list too, so a
    /// tool that a later change mounts in every build is named by the row
    /// that fails.
    fn inherited_names_the_factory_mounted(
        names: &meerkat_core::types::ToolNameSet,
    ) -> Vec<String> {
        let given = tooling_test_tools();
        let mut mounted = names
            .iter()
            .map(|name| name.as_str().to_string())
            .filter(|name| !given.iter().any(|tool| tool.name.as_str() == name.as_str()))
            .collect::<Vec<_>>();
        mounted.sort_unstable();
        mounted
    }

    #[tokio::test]
    async fn test_resolve_spawn_tooling_inherit_parent_captures_all_visible() {
        let surface = surface_with_parent_tools().await;
        let tooling = meerkat_mob::SpawnTooling::InheritParent {
            allow_overlay: None,
            deny_overlay: None,
        };
        let resolved = surface.resolve_spawn_tooling(&tooling).await.unwrap();
        let names = inherited_allow_names(resolved);
        assert_eq!(
            inherited_names_the_factory_mounted(&names),
            [meerkat_core::COMPACTION_HANDOVER_TOOL_NAME]
        );
        assert_eq!(
            names.len(),
            12,
            "should inherit all 11 parent tools and the handover tool"
        );
        assert!(names.contains("send"));
        assert!(names.contains("read_file"));
        assert!(names.contains("bash"));
    }

    #[tokio::test]
    async fn test_resolve_spawn_tooling_inherit_parent_uses_tool_scope_visibility() {
        let surface = surface_with_filtered_parent_tools().await;
        let tooling = meerkat_mob::SpawnTooling::InheritParent {
            allow_overlay: None,
            deny_overlay: None,
        };
        let resolved = surface.resolve_spawn_tooling(&tooling).await.unwrap();
        let names = inherited_allow_names(resolved);
        assert_eq!(
            inherited_names_the_factory_mounted(&names),
            [meerkat_core::COMPACTION_HANDOVER_TOOL_NAME]
        );
        assert_eq!(names.len(), 11, "hidden parent tools must not be inherited");
        assert!(names.contains("read_file"));
        assert!(!names.contains("bash"));
    }

    #[tokio::test]
    async fn test_resolve_spawn_tooling_inherit_parent_rejects_unprovenanced_parent_tool() {
        let surface = surface_with_unprovenanced_parent_tool().await;
        let tooling = meerkat_mob::SpawnTooling::InheritParent {
            allow_overlay: None,
            deny_overlay: None,
        };
        let err = surface.resolve_spawn_tooling(&tooling).await.unwrap_err();

        match err {
            ToolError::ExecutionFailed { message } => {
                assert!(message.contains("requires tool provenance witnesses"));
                assert!(message.contains("external_ops_tool"));
            }
            other => {
                panic!("expected ExecutionFailed for unprovenanced parent tool, got {other:?}")
            }
        }
    }

    /// Whether `refused` is the refusal of a spawn whose tool ceiling is
    /// not known.
    fn ceiling_not_known(refused: &ToolError) -> bool {
        refused.structured_data() == Some(json!({"kind": "spawn_tool_ceiling_not_known"}))
    }

    /// The two toolings whose ceiling is the spawning session's own
    /// visible tools: the inherited one, and a profile's.
    fn toolings_under_the_parents_ceiling() -> [meerkat_mob::SpawnTooling; 2] {
        let profile: meerkat_mob::Profile =
            serde_json::from_value(json!({ "model": "claude-sonnet-4-6" }))
                .expect("a profile with a model alone reads");
        [
            meerkat_mob::SpawnTooling::InheritParent {
                allow_overlay: None,
                deny_overlay: None,
            },
            meerkat_mob::SpawnTooling::Profile {
                source: Box::new(meerkat_mob::ProfileSource::Inline(Box::new(profile))),
                allow_overlay: None,
                deny_overlay: None,
            },
        ]
    }

    /// Row: a session that is no member's spawns under its own visible
    /// tools where its service attests no standalone actor of it: a session
    /// a host resumed, and one minted under an id it was handed. The
    /// factory built each under its id and named no member, and a complete
    /// read of the hosted rosters seats it nowhere, so no identity row is
    /// its own: the inherited tooling and a profile's are answered, and the
    /// inherited one is the session's whole visible set. Such a session
    /// still convenes no council: that admission asks for the standalone
    /// actor itself.
    #[tokio::test]
    async fn a_resumed_or_handed_id_session_that_is_no_members_spawns_under_its_own_tools() {
        for intent in [
            meerkat_core::SessionBuildIntent::Resume,
            meerkat_core::SessionBuildIntent::Mint,
        ] {
            let service: Arc<dyn meerkat_mob::MobSessionService> =
                Arc::new(crate::LocalSessionService::new());
            let state = Arc::new(
                MobMcpState::new(service, meerkat_mob::MobControlPrincipal::Owner)
                    .expect("construct runtime authority"),
            );
            let session = SessionId::new();
            let context =
                parent_snapshot_context_for_build(&session, tooling_test_tools(), None, intent)
                    .await;
            let surface = AgentMobToolSurface::new_with_effective_authority(
                state,
                None,
                Arc::new(std::sync::RwLock::new(create_only_authority())),
                "claude-sonnet-4-5".to_string(),
                session,
                None,
                None,
                None,
                context,
            );
            assert!(
                matches!(
                    surface.tool_caller().await,
                    Err(ToolCallerLookupError::NoMember)
                ),
                "{intent:?}"
            );
            assert!(
                surface
                    .tool_names_beyond_own_profile()
                    .await
                    .expect("no identity row is the session's own")
                    .is_empty(),
                "{intent:?}"
            );
            let [inherit, profile] = toolings_under_the_parents_ceiling();
            let names = inherited_allow_names(
                surface
                    .resolve_spawn_tooling(&inherit)
                    .await
                    .expect("the inherited tooling is answered"),
            );
            assert_eq!(
                inherited_names_the_factory_mounted(&names),
                [meerkat_core::COMPACTION_HANDOVER_TOOL_NAME],
                "{intent:?}"
            );
            assert_eq!(
                names.len(),
                12,
                "{intent:?}: the session's whole visible set"
            );
            surface
                .resolve_spawn_tooling(&profile)
                .await
                .expect("a profile's tooling is answered");

            let raw = serde_json::value::RawValue::from_string("{}".into()).unwrap();
            let call = ToolCallView {
                id: "c",
                name: "council",
                args: &raw,
            };
            assert_eq!(
                surface
                    .ensure_council_source_restriction_admits(call, &[])
                    .await
                    .unwrap_err()
                    .to_error_payload(),
                ToolError::access_denied("council").to_error_payload(),
                "{intent:?}"
            );
        }
    }

    /// Row: a build that names a member is never read as a session that is
    /// no member's. Its build names a member of a mob this host does not
    /// seat it in, so its seat is not verified: the ceiling is refused, for
    /// a resumed build and a minted one alike.
    #[tokio::test]
    async fn a_build_that_names_a_member_with_no_seat_here_is_refused_its_ceiling() {
        for intent in [
            meerkat_core::SessionBuildIntent::Resume,
            meerkat_core::SessionBuildIntent::Mint,
        ] {
            let service: Arc<dyn meerkat_mob::MobSessionService> =
                Arc::new(crate::LocalSessionService::new());
            let state = Arc::new(
                MobMcpState::new(service, meerkat_mob::MobControlPrincipal::Owner)
                    .expect("construct runtime authority"),
            );
            let session = SessionId::new();
            let context = parent_snapshot_context_for_member_build(
                &session,
                tooling_test_tools(),
                None,
                intent,
                Some(meerkat_core::MobMemberBinding {
                    mob_id: "elsewhere".into(),
                    role: "worker".into(),
                    member: "one".into(),
                }),
            )
            .await;
            let surface = AgentMobToolSurface::new_with_effective_authority(
                state,
                None,
                Arc::new(std::sync::RwLock::new(create_only_authority())),
                "claude-sonnet-4-5".to_string(),
                session,
                None,
                None,
                None,
                context,
            );
            assert!(
                matches!(
                    surface.tool_caller().await,
                    Err(ToolCallerLookupError::Unverified)
                ),
                "{intent:?}"
            );
            for tooling in toolings_under_the_parents_ceiling() {
                let refused = surface
                    .resolve_spawn_tooling(&tooling)
                    .await
                    .expect_err("a member whose seat is not verified is refused");
                assert!(ceiling_not_known(&refused), "{intent:?}: {refused:?}");
            }
        }
    }

    /// Row: a spawn's tool ceiling is refused, not guessed, when the
    /// spawning session's seat cannot be read. The host's mob state cannot
    /// be read at all (its store root could not be set up), so whether the
    /// session is a member, and what its row gives it, is not known: the
    /// inherited tooling and a profile's are both refused with the kind
    /// that says so, where a session that is no member's is answered its
    /// whole visible set.
    #[tokio::test]
    async fn a_spawn_ceiling_is_refused_when_the_sessions_seat_cannot_be_read() {
        let root = tempfile::tempdir().expect("tempdir");
        let not_a_directory = root.path().join("not-a-directory");
        std::fs::write(&not_a_directory, b"a file where the root should be")
            .expect("write a file where the root should be");
        let service: Arc<dyn meerkat_mob::MobSessionService> =
            Arc::new(crate::LocalSessionService::new());
        let state = Arc::new(
            MobMcpState::new(service, meerkat_mob::MobControlPrincipal::Owner)
                .expect("construct runtime authority")
                .with_persistent_storage_root(Some(not_a_directory)),
        );
        let session = SessionId::new();
        let context = parent_snapshot_context_for_tools(&session, tooling_test_tools()).await;
        let surface = AgentMobToolSurface::new_with_effective_authority(
            state,
            None,
            Arc::new(std::sync::RwLock::new(create_only_authority())),
            "claude-sonnet-4-5".to_string(),
            session,
            None,
            None,
            None,
            context,
        );
        assert!(matches!(
            surface.tool_caller().await,
            Err(ToolCallerLookupError::Lookup(_))
        ));
        for tooling in toolings_under_the_parents_ceiling() {
            let refused = surface
                .resolve_spawn_tooling(&tooling)
                .await
                .expect_err("a ceiling that cannot be read is refused");
            assert!(ceiling_not_known(&refused), "{refused:?}");
        }
    }

    /// Row: a spawn's tool ceiling is refused, not guessed, when the mob
    /// of the spawning session's seat cannot be bound. The session is a
    /// member's; between the read of its seat and the binding of its mob
    /// the mob is destroyed. The inherited tooling and a profile's are
    /// both refused with the kind that says the ceiling is not known.
    #[tokio::test]
    async fn a_spawn_ceiling_is_refused_when_the_sessions_mob_cannot_be_bound() {
        const AFTER_THE_SEAT: &str = "spawn ceiling: the seat is read";
        let state = MobMcpState::new_in_memory();
        for (index, tooling) in toolings_under_the_parents_ceiling().into_iter().enumerate() {
            let mob_id = state
                .mob_create_definition(sample_definition(&format!("ceiling-mob-gone-{index}")))
                .await
                .expect("create mob");
            let parent = AgentIdentity::from("parent");
            state
                .mob_spawn_spec(
                    &mob_id,
                    SpawnMemberSpec::new(ProfileName::from("worker"), parent.clone()),
                )
                .await
                .expect("spawn parent");
            let session = state
                .handle_for(&mob_id)
                .await
                .expect("handle")
                .resolve_bridge_session_id(&parent)
                .await
                .expect("parent bridge session");
            let context = parent_snapshot_context_for_tools(&session, tooling_test_tools()).await;
            let surface = Arc::new(AgentMobToolSurface::new_with_effective_authority(
                Arc::clone(&state),
                None,
                Arc::new(std::sync::RwLock::new(create_only_authority())),
                "claude-sonnet-4-5".to_string(),
                session,
                None,
                None,
                None,
                context,
            ));
            let hold = Arc::new(crate::InsertHold::default());
            state
                .test_holds
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(AFTER_THE_SEAT, Arc::clone(&hold));
            let resolving = tokio::spawn({
                let surface = Arc::clone(&surface);
                async move { surface.resolve_spawn_tooling(&tooling).await }
            });
            tokio::time::timeout(std::time::Duration::from_secs(30), async {
                while !hold.reached.load(std::sync::atomic::Ordering::SeqCst) {
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("the ceiling's read reaches the point after the seat");
            state.mob_destroy(&mob_id).await.expect("destroy the mob");
            hold.release.notify_one();
            let refused = tokio::time::timeout(std::time::Duration::from_secs(30), resolving)
                .await
                .expect("the ceiling's read answers")
                .expect("the ceiling's task")
                .expect_err("a ceiling whose mob cannot be bound is refused");
            assert!(ceiling_not_known(&refused), "{refused:?}");
        }
    }

    #[tokio::test]
    async fn test_resolve_spawn_tooling_inherit_parent_with_deny_overlay() {
        let surface = surface_with_parent_tools().await;
        let tooling = meerkat_mob::SpawnTooling::InheritParent {
            allow_overlay: None,
            deny_overlay: Some(vec!["bash".to_string(), "write_file".to_string()]),
        };
        let resolved = surface.resolve_spawn_tooling(&tooling).await.unwrap();
        let names = inherited_allow_names(resolved);
        assert_eq!(
            inherited_names_the_factory_mounted(&names),
            [meerkat_core::COMPACTION_HANDOVER_TOOL_NAME]
        );
        assert_eq!(names.len(), 10);
        assert!(!names.contains("bash"));
        assert!(!names.contains("write_file"));
        assert!(names.contains("read_file"));
        assert!(names.contains("send"));
    }

    #[tokio::test]
    async fn test_resolve_spawn_tooling_inherit_parent_with_allow_overlay() {
        let surface = surface_with_parent_tools().await;
        let tooling = meerkat_mob::SpawnTooling::InheritParent {
            allow_overlay: Some(vec!["send".to_string(), "read_file".to_string()]),
            deny_overlay: None,
        };
        let resolved = surface.resolve_spawn_tooling(&tooling).await.unwrap();
        let names = inherited_allow_names(resolved);
        assert_eq!(names.len(), 2);
        assert!(names.contains("send"));
        assert!(names.contains("read_file"));
    }

    #[tokio::test]
    async fn test_resolve_spawn_tooling_inherit_parent_standalone_errors() {
        let surface = surface_standalone();
        let tooling = meerkat_mob::SpawnTooling::InheritParent {
            allow_overlay: None,
            deny_overlay: None,
        };
        let err = surface.resolve_spawn_tooling(&tooling).await.unwrap_err();
        assert!(
            matches!(err, ToolError::ExecutionFailed { .. }),
            "InheritParent in Standalone context should return ExecutionFailed, got {err:?}"
        );
    }

    #[tokio::test]
    async fn test_resolve_spawn_tooling_minimal_returns_comms_only() {
        let surface = surface_with_parent_tools().await;
        let tooling = meerkat_mob::SpawnTooling::Minimal;
        let resolved = surface.resolve_spawn_tooling(&tooling).await.unwrap();
        let names = inherited_allow_names(resolved);
        assert_eq!(names.len(), 8, "{names:?}");
        assert!(names.contains("send"));
        assert!(names.contains("send_message"));
        assert!(names.contains("reply_to_peer"));
        assert!(names.contains("send_request"));
        assert!(names.contains("send_response"));
        assert!(names.contains("peers"));
        // A minimal helper can acknowledge an arrival it was shown: the
        // acknowledgement is a comms tool like the others.
        assert!(names.contains("acknowledge_arrival"));
        // A child that can send can read what became of its own sends.
        assert!(names.contains("send_status"));
        assert!(!names.contains("bash"));
        assert!(!names.contains("read_file"));
    }

    /// What the Minimal list means for the handover tool: a Minimal child's
    /// inherited names are the eight comms names and no other, so they do not
    /// hold the handover tool's name, although its parent sees that tool and
    /// a child that inherits everything takes its name. A list of names is a
    /// choice of what the child is offered; this row holds that choice, so
    /// that a change of the list is made here as well.
    #[tokio::test]
    async fn test_resolve_spawn_tooling_minimal_does_not_name_the_handover_tool() {
        let handover = meerkat_core::COMPACTION_HANDOVER_TOOL_NAME;
        let surface = surface_with_parent_tools().await;
        let everything = meerkat_mob::SpawnTooling::InheritParent {
            allow_overlay: None,
            deny_overlay: None,
        };
        let inherited =
            inherited_allow_names(surface.resolve_spawn_tooling(&everything).await.unwrap());
        assert!(
            inherited.contains(handover),
            "the parent of this row sees the handover tool"
        );

        let minimal = meerkat_mob::SpawnTooling::Minimal;
        let names = inherited_allow_names(surface.resolve_spawn_tooling(&minimal).await.unwrap());
        let mut sorted = names
            .iter()
            .map(|name| name.as_str().to_string())
            .collect::<Vec<_>>();
        sorted.sort_unstable();
        assert_eq!(
            sorted,
            [
                "acknowledge_arrival",
                "peers",
                "reply_to_peer",
                "send",
                "send_message",
                "send_request",
                "send_response",
                "send_status"
            ],
            "a Minimal child's inherited names are the eight comms names"
        );
        assert!(!names.contains(handover));
    }

    #[tokio::test]
    async fn test_resolve_spawn_tooling_minimal_standalone_errors() {
        let surface = surface_standalone();
        let tooling = meerkat_mob::SpawnTooling::Minimal;
        let err = surface.resolve_spawn_tooling(&tooling).await.unwrap_err();
        assert!(matches!(err, ToolError::ExecutionFailed { .. }));
    }

    #[tokio::test]
    async fn test_resolve_spawn_tooling_profile_no_overlays_narrows_to_parent_visible() {
        let surface = surface_with_parent_tools().await;
        let tooling = meerkat_mob::SpawnTooling::Profile {
            source: Box::new(meerkat_mob::ProfileSource::Inline(Box::new(
                meerkat_mob::Profile {
                    model_fallback: None,
                    model: "claude-sonnet-4-5".to_string(),
                    provider: None,
                    self_hosted_server_id: None,
                    auth_binding: None,
                    image_generation_provider: None,
                    auto_compact_threshold: None,
                    resume_overrides: Vec::new(),
                    skills: Vec::new(),
                    tools: meerkat_mob::ToolConfig::default(),
                    peer_description: "test".to_string(),
                    external_addressable: false,
                    backend: None,
                    runtime_mode: MobRuntimeMode::TurnDriven,
                    max_inline_peer_notifications: None,
                    output_schema: None,
                    provider_params: None,
                    durable: false,
                },
            ))),
            allow_overlay: None,
            deny_overlay: None,
        };
        let resolved = surface.resolve_spawn_tooling(&tooling).await.unwrap();
        assert!(resolved.override_profile.is_some());
        // The profile still decides what the child mounts; the parent's
        // visible tools cap what it may dispatch.
        let names = inherited_allow_names(resolved);
        assert_eq!(
            inherited_names_the_factory_mounted(&names),
            [meerkat_core::COMPACTION_HANDOVER_TOOL_NAME]
        );
        assert_eq!(
            names.len(),
            12,
            "capped at all 11 parent tools and the handover tool"
        );
        assert!(names.contains("send"));
        assert!(names.contains("bash"));
    }

    /// The cap is the parent's VISIBLE set: a tool the parent's own scope
    /// hides stays out of a profile-sourced child's reach.
    #[tokio::test]
    async fn test_resolve_spawn_tooling_profile_excludes_tools_hidden_from_the_parent() {
        let surface = surface_with_filtered_parent_tools().await;
        let tooling = meerkat_mob::SpawnTooling::Profile {
            source: Box::new(meerkat_mob::ProfileSource::Inline(Box::new(
                meerkat_mob::Profile {
                    model_fallback: None,
                    model: "claude-sonnet-4-5".to_string(),
                    provider: None,
                    self_hosted_server_id: None,
                    auth_binding: None,
                    image_generation_provider: None,
                    auto_compact_threshold: None,
                    resume_overrides: Vec::new(),
                    skills: Vec::new(),
                    tools: meerkat_mob::ToolConfig {
                        shell: true,
                        builtins: true,
                        ..meerkat_mob::ToolConfig::default()
                    },
                    peer_description: "test".to_string(),
                    external_addressable: false,
                    backend: None,
                    runtime_mode: MobRuntimeMode::TurnDriven,
                    max_inline_peer_notifications: None,
                    output_schema: None,
                    provider_params: None,
                    durable: false,
                },
            ))),
            allow_overlay: None,
            deny_overlay: None,
        };
        let resolved = surface.resolve_spawn_tooling(&tooling).await.unwrap();
        let names = inherited_allow_names(resolved);
        assert!(!names.contains("bash"), "hidden from the parent: {names:?}");
        assert!(names.contains("read_file"));
    }

    /// Without a parent tool scope there is no ceiling to narrow to, so a
    /// profile-sourced spawn is refused rather than left unrestricted.
    #[tokio::test]
    async fn test_resolve_spawn_tooling_profile_no_overlays_standalone_errors() {
        let surface = surface_standalone();
        let tooling = meerkat_mob::SpawnTooling::Profile {
            source: Box::new(meerkat_mob::ProfileSource::Inline(Box::new(
                meerkat_mob::Profile {
                    model_fallback: None,
                    model: "claude-sonnet-4-5".to_string(),
                    provider: None,
                    self_hosted_server_id: None,
                    auth_binding: None,
                    image_generation_provider: None,
                    auto_compact_threshold: None,
                    resume_overrides: Vec::new(),
                    skills: Vec::new(),
                    tools: meerkat_mob::ToolConfig::default(),
                    peer_description: "test".to_string(),
                    external_addressable: false,
                    backend: None,
                    runtime_mode: MobRuntimeMode::TurnDriven,
                    max_inline_peer_notifications: None,
                    output_schema: None,
                    provider_params: None,
                    durable: false,
                },
            ))),
            allow_overlay: None,
            deny_overlay: None,
        };
        let err = surface.resolve_spawn_tooling(&tooling).await.unwrap_err();
        assert!(matches!(err, ToolError::ExecutionFailed { .. }), "{err:?}");
    }

    #[tokio::test]
    async fn test_resolve_spawn_tooling_profile_with_deny_overlay() {
        let surface = surface_with_parent_tools().await;
        let tooling = meerkat_mob::SpawnTooling::Profile {
            source: Box::new(meerkat_mob::ProfileSource::Inline(Box::new(
                meerkat_mob::Profile {
                    model_fallback: None,
                    model: "claude-sonnet-4-5".to_string(),
                    provider: None,
                    self_hosted_server_id: None,
                    auth_binding: None,
                    image_generation_provider: None,
                    auto_compact_threshold: None,
                    resume_overrides: Vec::new(),
                    skills: Vec::new(),
                    tools: meerkat_mob::ToolConfig::default(),
                    peer_description: "test".to_string(),
                    external_addressable: false,
                    backend: None,
                    runtime_mode: MobRuntimeMode::TurnDriven,
                    max_inline_peer_notifications: None,
                    output_schema: None,
                    provider_params: None,
                    durable: false,
                },
            ))),
            allow_overlay: None,
            deny_overlay: Some(vec!["bash".to_string()]),
        };
        let resolved = surface.resolve_spawn_tooling(&tooling).await.unwrap();
        let names = inherited_allow_names(resolved);
        assert!(!names.contains("bash"));
        assert!(names.contains("read_file"));
    }

    #[tokio::test]
    async fn test_resolve_spawn_tooling_profile_with_overlays_standalone_errors() {
        let surface = surface_standalone();
        let tooling = meerkat_mob::SpawnTooling::Profile {
            source: Box::new(meerkat_mob::ProfileSource::Inline(Box::new(
                meerkat_mob::Profile {
                    model_fallback: None,
                    model: "claude-sonnet-4-5".to_string(),
                    provider: None,
                    self_hosted_server_id: None,
                    auth_binding: None,
                    image_generation_provider: None,
                    auto_compact_threshold: None,
                    resume_overrides: Vec::new(),
                    skills: Vec::new(),
                    tools: meerkat_mob::ToolConfig::default(),
                    peer_description: "test".to_string(),
                    external_addressable: false,
                    backend: None,
                    runtime_mode: MobRuntimeMode::TurnDriven,
                    max_inline_peer_notifications: None,
                    output_schema: None,
                    provider_params: None,
                    durable: false,
                },
            ))),
            allow_overlay: Some(vec!["send".to_string()]),
            deny_overlay: None,
        };
        let err = surface.resolve_spawn_tooling(&tooling).await.unwrap_err();
        assert!(matches!(err, ToolError::ExecutionFailed { .. }));
    }

    /// Regression: SpawnTooling::Profile with an inline profile must populate
    /// `override_profile` so the spawn path uses it instead of the definition's default.
    #[tokio::test]
    async fn test_resolve_spawn_tooling_profile_source_populates_override_profile() {
        let surface = surface_with_parent_tools().await;
        let expected_model = "claude-opus-4-8".to_string();
        let tooling = meerkat_mob::SpawnTooling::Profile {
            source: Box::new(meerkat_mob::ProfileSource::Inline(Box::new(
                meerkat_mob::Profile {
                    model_fallback: None,
                    model: expected_model.clone(),
                    provider: None,
                    self_hosted_server_id: None,
                    auth_binding: None,
                    image_generation_provider: None,
                    auto_compact_threshold: None,
                    resume_overrides: Vec::new(),
                    skills: Vec::new(),
                    tools: meerkat_mob::ToolConfig::default(),
                    peer_description: "override test".to_string(),
                    external_addressable: false,
                    backend: None,
                    runtime_mode: MobRuntimeMode::TurnDriven,
                    max_inline_peer_notifications: None,
                    output_schema: None,
                    provider_params: None,
                    durable: false,
                },
            ))),
            allow_overlay: None,
            deny_overlay: None,
        };
        let resolved = surface.resolve_spawn_tooling(&tooling).await.unwrap();
        let profile = resolved
            .override_profile
            .expect("Profile source should populate override_profile");
        assert_eq!(
            profile.model, expected_model,
            "override_profile.model must match the inline profile's model"
        );
    }

    /// A member the agent spawn tool seats records its caller: the calling
    /// member's seat, sealed after the mob set's complete lookup of the
    /// hosted rosters, when the calling session is a member's; the bare
    /// session when no hosted roster names it. Nothing of the call's
    /// arguments is read for it.
    #[tokio::test]
    async fn a_member_the_agent_spawn_tool_seats_records_its_caller() {
        use meerkat_mob::{MemberSeatKind, SeatNow, SeatRecorder, SeatSealer};
        let state = MobMcpState::new_in_memory();
        let mob_id = state
            .mob_create_definition(sample_definition("seat-doors"))
            .await
            .expect("create mob");
        let handle = state.handle_for(&mob_id).await.expect("the mob's handle");
        let lead = AgentIdentity::from("calling-lead");
        let mut spec = SpawnMemberSpec::new("worker", lead.clone());
        spec.runtime_mode = Some(meerkat_mob::MobRuntimeMode::TurnDriven);
        state
            .mob_spawn_spec(&mob_id, spec)
            .await
            .expect("the host seats the calling member");
        let lead_session = state
            .mob_resolve_bridge_session_id(&mob_id, &lead)
            .await
            .expect("resolve bridge session")
            .expect("the calling member's session");
        let incarnation = live_incarnation(&state, &mob_id).await;
        let surface_of = |session: SessionId| {
            AgentMobToolSurface::new(
                Arc::clone(&state),
                None,
                scope_only_authority(mob_id.as_str(), incarnation.clone()),
                "claude-sonnet-4-5".to_string(),
                session,
                None,
                None,
                None,
            )
        };
        let spawn = |surface: AgentMobToolSurface, name: &'static str| {
            let mob_id = mob_id.clone();
            async move {
                let args = serde_json::value::RawValue::from_string(
                    json!({ "mob_id": mob_id, "profile": "worker", "member_id": name }).to_string(),
                )
                .expect("raw args");
                surface
                    .dispatch(ToolCallView {
                        id: "seat-record",
                        name: "mob_spawn_member",
                        args: &args,
                    })
                    .await
                    .expect("the spawn tool seats the member");
            }
        };

        spawn(surface_of(lead_session.clone()), "by-member").await;
        let seat = handle
            .member_seat(&AgentIdentity::from("by-member"))
            .await
            .expect("the member is seated");
        assert_eq!(seat.kind(), MemberSeatKind::Member);
        assert_eq!(seat.sealed_by(), Some(SeatSealer::Set));
        assert_eq!(seat.recorded_by(), Some(SeatRecorder::Shell));
        assert!(!seat.own_turn());
        let recorded = seat.recorded().expect("the calling member's seat");
        assert_eq!(recorded.parent_mob_id, mob_id);
        assert_eq!(recorded.parent_incarnation, handle.incarnation());
        assert_eq!(recorded.creator_identity, lead);
        assert_eq!(recorded.owner_session, lead_session);
        assert_eq!(
            recorded.creator_life,
            Some(handle.identity_life(&lead).expect("life marker"))
        );
        assert!(recorded.creator_creation.is_some());
        assert_eq!(handle.seat_now(recorded).await, SeatNow::Current);

        spawn(surface_of(SessionId::new()), "by-session").await;
        let seat = handle
            .member_seat(&AgentIdentity::from("by-session"))
            .await
            .expect("the member is seated");
        assert_eq!(seat.kind(), MemberSeatKind::Session);
        assert_eq!(seat.recorded(), None);
        assert_eq!(seat.sealed_by(), None);
        assert_eq!(seat.recorded_by(), Some(SeatRecorder::Shell));
    }
    /// The seat of the helper a `delegate` call of the surface bound to
    /// `session` seats, read after the call returned.
    async fn delegated_helper_seat(
        service: &Arc<RealCommsSessionSvc>,
        state: &Arc<MobMcpState>,
        session: SessionId,
        helper: &str,
    ) -> meerkat_mob::MemberSeat {
        let parent_name = format!("parent/lead/{helper}");
        let parent_comms = service.register_external_comms(&parent_name).await;
        let parent_peer_id = parent_comms.peer_id().expect("parent peer id");
        let context = parent_snapshot_context_for_tools(&session, Vec::new()).await;
        let surface = AgentMobToolSurface::new_with_effective_authority(
            Arc::clone(state),
            None,
            Arc::new(std::sync::RwLock::new(create_only_authority())),
            "claude-sonnet-4-5".to_string(),
            session,
            Some(parent_name),
            Some(parent_peer_id),
            Some(parent_comms as Arc<dyn CoreCommsRuntime>),
            context,
        );
        let args = serde_json::value::RawValue::from_string(
            json!({
                "member_id": helper,
                "task": "report back",
                "result_label": "delegate_result",
                "max_text_bytes": 4096
            })
            .to_string(),
        )
        .expect("raw args");
        let result = surface
            .dispatch(ToolCallView {
                id: "delegate-seat-record",
                name: "delegate",
                args: &args,
            })
            .await
            .expect("delegate seats and runs the helper");
        let parsed: serde_json::Value =
            serde_json::from_str(&result.result.text_content()).expect("delegate JSON");
        let helper_mob = meerkat_mob::MobId::from(parsed["mob_id"].as_str().expect("mob id"));
        // In this harness the helper's retirement cannot complete, so it is
        // still seated when the call returns.
        state
            .handle_for(&helper_mob)
            .await
            .expect("the helper's mob")
            .member_seat(&AgentIdentity::from(helper))
            .await
            .expect("the helper is still seated")
    }

    /// A helper `delegate` seats for a session no hosted roster names records
    /// that session's seat: a bare session, nothing of the call's arguments.
    /// The session is one its service attests as a standalone caller: the
    /// helper is built under its caller's own tools, and that ceiling is
    /// known only for a member's session and for an attested one.
    #[tokio::test]
    async fn a_helper_delegate_seats_for_a_bare_session_records_the_session() {
        use meerkat_mob::{MemberSeatKind, SeatRecorder};
        let service = Arc::new(RealCommsSessionSvc::new());
        let state = Arc::new(
            MobMcpState::new(service.clone(), meerkat_mob::MobControlPrincipal::Owner)
                .expect("construct runtime authority"),
        );
        let session = service.attested_standalone_session().await;
        let seat = delegated_helper_seat(&service, &state, session, "helper-of-session").await;
        assert_eq!(seat.kind(), MemberSeatKind::Session);
        assert_eq!(seat.recorded(), None);
        assert_eq!(seat.sealed_by(), None);
        assert_eq!(seat.recorded_by(), Some(SeatRecorder::Shell));
    }

    /// A helper `delegate` seats for a member's session records that
    /// member's seat in its own mob, sealed by the set after its complete
    /// lookup of the hosted rosters.
    #[tokio::test]
    async fn a_helper_delegate_seats_for_a_member_records_the_calling_member() {
        use meerkat_mob::{MemberSeatKind, SeatNow, SeatRecorder, SeatSealer};
        let service = Arc::new(RealCommsSessionSvc::new());
        let state = Arc::new(
            MobMcpState::new(service.clone(), meerkat_mob::MobControlPrincipal::Owner)
                .expect("construct runtime authority"),
        );
        let mob_id = state
            .mob_create_definition(sample_definition("delegating-mob"))
            .await
            .expect("create mob");
        let lead = AgentIdentity::from("delegating-lead");
        let mut spec = SpawnMemberSpec::new("worker", lead.clone());
        spec.runtime_mode = Some(meerkat_mob::MobRuntimeMode::TurnDriven);
        state
            .mob_spawn_spec(&mob_id, spec)
            .await
            .expect("the host seats the calling member");
        let lead_session = state
            .mob_resolve_bridge_session_id(&mob_id, &lead)
            .await
            .expect("resolve bridge session")
            .expect("the calling member's session");
        let seat =
            delegated_helper_seat(&service, &state, lead_session.clone(), "helper-of-member").await;
        assert_eq!(seat.kind(), MemberSeatKind::Member);
        assert_eq!(seat.sealed_by(), Some(SeatSealer::Set));
        assert_eq!(seat.recorded_by(), Some(SeatRecorder::Shell));
        assert!(!seat.own_turn());
        let recorded = seat.recorded().expect("the calling member's seat");
        assert_eq!(recorded.parent_mob_id, mob_id);
        assert_eq!(recorded.creator_identity, lead);
        assert_eq!(recorded.owner_session, lead_session);
        let handle = state.handle_for(&mob_id).await.expect("the caller's mob");
        assert_eq!(handle.seat_now(recorded).await, SeatNow::Current);
    }

    /// No tool an agent can call makes another member's prompt an urgent
    /// operator notice. Only a host makes one, through its typed host entry
    /// with the operator's mark, and no argument of a tool carries that mark.
    /// Every tool that ends as a prompt for another member is called with its
    /// normal arguments plus `notice` and `operator_notice` set to `urgent`.
    /// A tool that does not define them either ignores them (`delegate`,
    /// `mob_spawn_member`, `council`) or refuses the call (`fork_off`, the
    /// public member send, keyed and unkeyed). An accepted call leaves no
    /// input that reads as a notice in any member's session, and a refused
    /// call adds no input and commits nothing under its key. A member the mob
    /// does not hold is answered exactly the same with and without the two
    /// arguments. No agent tool declares an argument named after a notice.
    ///
    /// Nothing delivers the host's keyed sends here, so the host's own notice
    /// to the same member only commits. The test therefore rests on two facts
    /// it can read: the receiving member's session holds a real admitted
    /// input, and so does the session of the member the agent spawned with a
    /// first message, and neither reads as a notice.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn no_agent_tool_makes_another_members_prompt_an_operator_notice() {
        /// Every input `session` holds, as its runtime reads them.
        async fn held_inputs(
            runtime: &meerkat_runtime::MeerkatMachine,
            session: &SessionId,
        ) -> Vec<meerkat_runtime::input_state::StoredInputState> {
            runtime
                .session_input_states(session)
                .await
                .expect("the member's session reads its inputs")
                .report
        }

        fn assert_no_notice(rows: &[meerkat_runtime::input_state::StoredInputState], whose: &str) {
            for row in rows {
                assert_eq!(
                    row.state.operator_notice, None,
                    "{whose}: input {} reads as an operator notice",
                    row.state.input_id
                );
            }
        }

        /// How many inputs the members of every mob `state` hosts hold, in
        /// the sessions its runtime reads, after checking that none of them
        /// reads as an operator notice.
        async fn inputs_checked_across_mobs(
            state: &MobMcpState,
            runtime: &meerkat_runtime::MeerkatMachine,
            when: &str,
        ) -> usize {
            let mut checked = 0;
            for (mob_id, _) in state.mob_list().await.expect("list the hosted mobs") {
                let Ok(members) = state.mob_list_members(&mob_id).await else {
                    continue;
                };
                for member in members {
                    let Ok(Some(session)) = state
                        .mob_resolve_bridge_session_id(&mob_id, &member.agent_identity)
                        .await
                    else {
                        continue;
                    };
                    let Ok(read) = runtime.session_input_states(&session).await else {
                        continue;
                    };
                    assert_no_notice(
                        &read.report,
                        &format!("{when}: {mob_id}/{}", member.agent_identity),
                    );
                    checked += read.report.len();
                }
            }
            checked
        }

        /// Whether an agent tool answered that it does not define an argument
        /// of the call.
        fn refused_an_unknown_argument(
            answer: &Result<
                Result<meerkat_core::ToolDispatchOutcome, ToolError>,
                tokio::time::error::Elapsed,
            >,
        ) -> bool {
            matches!(
                answer,
                Ok(Err(ToolError::InvalidArguments { reason, .. }))
                    if reason.contains("unknown field")
            )
        }

        const MOB: &str = "notice-mark-mob";
        const RECEIVER: &str = "notice-receiver";
        const AGENT: &str = "notice-agent";
        const ABSENT: &str = "notice-nobody";

        // The two arguments an agent could try to mark a send with.
        let marked = |mut args: serde_json::Value| {
            args["notice"] = json!("urgent");
            args["operator_notice"] = json!("urgent");
            args
        };

        // The owner's state over an in-memory runtime, with its keyed sends
        // bound and nothing delivering them.
        let service = Arc::new(crate::LocalSessionService::new());
        let runtime = Arc::clone(&service.runtime_adapter);
        let state = MobMcpState::from_acquired_runtime_adapter(
            service,
            Some(Arc::clone(&runtime)),
            meerkat_mob::MobControlPrincipal::Owner,
        )
        .into_shared();
        state
            .bind_continuations(
                meerkat_runtime::RuntimeDeliveryInbox::new(Arc::new(
                    meerkat_runtime::InMemoryRuntimeStore::new(),
                )),
                &meerkat::ContinuationHostBindings::default(),
            )
            .expect("bind the state's keyed sends");
        crate::public_mcp::handle_public_tools_call(
            &state,
            "meerkat_mob_create",
            &json!({
                "definition": {
                    "id": MOB,
                    "profiles": {
                        "worker": {
                            "model": "gpt-5.4",
                            "external_addressable": true,
                            "runtime_mode": "turn_driven",
                            "tools": { "comms": true }
                        }
                    }
                }
            }),
        )
        .await
        .expect("create the mob");
        for member in [RECEIVER, AGENT] {
            crate::public_mcp::handle_public_tools_call(
                &state,
                "meerkat_mob_spawn",
                &json!({
                    "mob_id": MOB,
                    "profile": "worker",
                    "agent_identity": member,
                    "runtime_mode": "turn_driven"
                }),
            )
            .await
            .expect("the host spawns the member");
        }
        let mob_id = MobId::from(MOB);
        let handle = state.handle_for(&mob_id).await.expect("the mob's handle");
        let receiver = AgentIdentity::from(RECEIVER);
        let receiver_session = handle
            .resolve_bridge_session_id(&receiver)
            .await
            .expect("the receiving member's session");

        // A plain send through the public tool is delivered: the receiving
        // member's session holds a real input, and it is no notice.
        let plain = crate::public_mcp::handle_public_tools_call(
            &state,
            "meerkat_mob_member_send",
            &json!({ "mob_id": MOB, "agent_identity": RECEIVER, "content": "ordinary words" }),
        )
        .await
        .expect("a plain send is delivered");
        let admitted = plain["admission"]["input_id"]
            .as_str()
            .expect("the send answers the input the member's runtime admitted")
            .to_string();
        assert_eq!(
            plain["admission"]["session_id"],
            json!(receiver_session.to_string()),
            "{plain}"
        );
        let before = held_inputs(&runtime, &receiver_session).await;
        assert!(
            before
                .iter()
                .any(|row| row.state.input_id.to_string() == admitted),
            "the receiving member's session holds the admitted input {admitted}"
        );
        assert_no_notice(&before, "the receiving member after a plain send");

        // The public member send refuses arguments it does not define,
        // unkeyed and keyed: the receiving session gains no input and
        // nothing is committed under the key. A member the mob does not hold
        // is refused with exactly the same answer, so the two arguments say
        // nothing about a member.
        let send = |member: &str, key: Option<&str>| {
            let mut args =
                json!({ "mob_id": MOB, "agent_identity": member, "content": "marked words" });
            if let Some(key) = key {
                args["idempotency_key"] = json!(key);
            }
            args
        };
        let refused_unkeyed = crate::public_mcp::handle_public_tools_call(
            &state,
            "meerkat_mob_member_send",
            &marked(send(RECEIVER, None)),
        )
        .await
        .expect_err("the public send refuses arguments it does not define");
        assert!(
            format!("{refused_unkeyed:?}").contains("unknown field"),
            "{refused_unkeyed:?}"
        );
        let refused_keyed = crate::public_mcp::handle_public_tools_call(
            &state,
            "meerkat_mob_member_send",
            &marked(send(RECEIVER, Some("marked-key"))),
        )
        .await
        .expect_err("the keyed public send refuses arguments it does not define");
        assert!(
            format!("{refused_keyed:?}").contains("unknown field"),
            "{refused_keyed:?}"
        );
        let refused_absent = crate::public_mcp::handle_public_tools_call(
            &state,
            "meerkat_mob_member_send",
            &marked(send(ABSENT, None)),
        )
        .await
        .expect_err("the public send refuses the same arguments for any member");
        assert_eq!(
            (
                refused_absent.code,
                &refused_absent.message,
                &refused_absent.data
            ),
            (
                refused_unkeyed.code,
                &refused_unkeyed.message,
                &refused_unkeyed.data
            ),
            "the refusal is the same for a member the mob does not hold"
        );
        assert_eq!(
            held_inputs(&runtime, &receiver_session).await.len(),
            before.len(),
            "a refused send adds no input to the receiving member's session"
        );
        assert_eq!(
            state
                .continuation_service()
                .expect("bound")
                .continuation_status(
                    &meerkat::ContinuationOwner::Member {
                        mob_id: mob_id.to_string(),
                        identity: RECEIVER.to_string(),
                    },
                    &meerkat::ContinuationKey::new(format!(
                        "{}marked-key",
                        crate::MEMBER_SEND_CONTINUATION_KEY_PREFIX
                    ))
                    .expect("key"),
                )
                .await
                .expect("status"),
            meerkat::ContinuationStatus::NotCommitted,
            "nothing is committed under the refused send's key"
        );

        // The agent: a member of the mob with its mob tools, able to create
        // mobs and to manage this one.
        let tools =
            member_mob_tools(&state, &handle, AGENT, create_and_manage_authority(&handle)).await;
        for tool in tools.tools().iter() {
            let declared: Vec<String> = tool.input_schema["properties"]
                .as_object()
                .map(|properties| properties.keys().cloned().collect())
                .unwrap_or_default();
            assert!(
                declared.iter().all(|name| !name.contains("notice")),
                "{} declares an argument named after a notice: {declared:?}",
                tool.name.as_str()
            );
        }
        let call = |id: &'static str, tool: &'static str, args: serde_json::Value| {
            let tools = Arc::clone(&tools);
            async move {
                let raw =
                    serde_json::value::RawValue::from_string(args.to_string()).expect("raw args");
                tokio::time::timeout(
                    std::time::Duration::from_mins(1),
                    tools.dispatch(ToolCallView {
                        id,
                        name: tool,
                        args: &raw,
                    }),
                )
                .await
            }
        };

        // `council` ignores the two arguments: a participant the mob does
        // not hold is answered exactly as without them.
        let council = |council_id: &str, member: &str| {
            json!({
                "council_id": council_id,
                "topic": "What were you asked so far?",
                "participants": [{ "mob_id": MOB, "member_id": member, "role": "witness" }],
                "max_rounds": 1,
                "timeout_seconds": 20,
            })
        };
        let absent_plain = call(
            "council-absent",
            "council",
            council("notice-absent-council", ABSENT),
        )
        .await
        .expect("answered within a minute")
        .expect_err("a participant the mob does not hold is refused");
        let absent_marked = call(
            "council-absent",
            "council",
            marked(council("notice-absent-council", ABSENT)),
        )
        .await
        .expect("answered within a minute")
        .expect_err("a participant the mob does not hold is refused with the two arguments");
        assert_eq!(
            absent_marked, absent_plain,
            "the two arguments open no other answer for a member the mob does not hold"
        );

        // `fork_off` refuses arguments it does not define, before anything
        // is spawned; the same call without them is not refused for its
        // arguments.
        let fork = call(
            "fork-marked",
            "fork_off",
            marked(json!({ "member_id": "marked-fork", "task": "anything" })),
        )
        .await;
        assert!(
            refused_an_unknown_argument(&fork),
            "fork_off refuses the two arguments: {fork:?}"
        );
        assert!(
            handle
                .get_member(&AgentIdentity::from("marked-fork"))
                .await
                .expect("roster read")
                .is_none(),
            "the refused fork_off spawned no member"
        );
        let fork_plain = call(
            "fork-plain",
            "fork_off",
            json!({ "member_id": "plain-fork", "task": "anything" }),
        )
        .await;
        assert!(
            !refused_an_unknown_argument(&fork_plain),
            "fork_off without the two arguments is not refused for them: {fork_plain:?}"
        );

        // `mob_spawn_member` ignores the two arguments: the member is
        // spawned, its session holds its first message as an input, and
        // that input is no notice.
        call(
            "spawn-marked",
            "mob_spawn_member",
            marked(json!({
                "mob_id": MOB,
                "profile": "worker",
                "member_id": "marked-spawn",
                "initial_message": "an agent's first words"
            })),
        )
        .await
        .expect("answered within a minute")
        .expect("mob_spawn_member ignores arguments it does not define and spawns the member");
        let spawned_session = handle
            .resolve_bridge_session_id(&AgentIdentity::from("marked-spawn"))
            .await
            .expect("the spawned member's session");
        let spawned_rows = tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                let rows = held_inputs(&runtime, &spawned_session).await;
                if !rows.is_empty() {
                    break rows;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the spawned member's session holds its first message as an input");
        assert_no_notice(&spawned_rows, "the member the agent spawned");

        // `council` over the receiving member ignores the two arguments,
        // whatever becomes of the council here.
        let convened = call(
            "council-marked",
            "council",
            marked(council("notice-marked-council", RECEIVER)),
        )
        .await;
        assert!(
            !refused_an_unknown_argument(&convened),
            "council does not refuse the two arguments: {convened:?}"
        );

        // After every call of the agent: the receiving member still holds
        // its admitted input, and no member of any mob this host serves
        // holds an input that reads as a notice.
        let after = held_inputs(&runtime, &receiver_session).await;
        assert!(
            after
                .iter()
                .any(|row| row.state.input_id.to_string() == admitted),
            "the receiving member's session still holds the admitted input {admitted}"
        );
        assert_no_notice(&after, "the receiving member after the agent's calls");
        assert!(
            inputs_checked_across_mobs(&state, &runtime, "after the agent's calls").await > 0,
            "the check across the hosted mobs read real inputs"
        );

        // `delegate` ignores the two arguments too. It runs to its answer on
        // a session service that runs its helper's turn; whatever the helper
        // and every other member there hold is no notice.
        let delegate_service = Arc::new(RealCommsSessionSvc::new());
        let delegating = Arc::new(
            MobMcpState::new(
                delegate_service.clone(),
                meerkat_mob::MobControlPrincipal::Owner,
            )
            .expect("construct runtime authority"),
        );
        let delegating_runtime = delegating
            .runtime_adapter
            .clone()
            .expect("the state serves its members over a runtime");
        let parent_name = "parent/caller/marked-helper".to_string();
        let parent_comms = delegate_service.register_external_comms(&parent_name).await;
        let parent_peer_id = parent_comms.peer_id().expect("parent peer id");
        let session = delegate_service.attested_standalone_session().await;
        let context = parent_snapshot_context_for_tools(&session, Vec::new()).await;
        let delegate_surface = AgentMobToolSurface::new_with_effective_authority(
            Arc::clone(&delegating),
            None,
            Arc::new(std::sync::RwLock::new(create_only_authority())),
            "claude-sonnet-4-5".to_string(),
            session,
            Some(parent_name),
            Some(parent_peer_id),
            Some(parent_comms as Arc<dyn CoreCommsRuntime>),
            context,
        );
        let delegate_args = serde_json::value::RawValue::from_string(
            marked(json!({
                "member_id": "marked-helper",
                "task": "report back",
                "result_label": "delegate_result",
                "max_text_bytes": 4096
            }))
            .to_string(),
        )
        .expect("raw args");
        let delegated = tokio::time::timeout(
            std::time::Duration::from_mins(2),
            delegate_surface.dispatch(ToolCallView {
                id: "delegate-marked",
                name: "delegate",
                args: &delegate_args,
            }),
        )
        .await
        .expect("the delegate answers")
        .expect("delegate ignores arguments it does not define and runs its helper");
        let delegated: serde_json::Value =
            serde_json::from_str(&delegated.result.text_content()).expect("delegate JSON");
        assert!(delegated["mob_id"].is_string(), "{delegated}");
        inputs_checked_across_mobs(&delegating, &delegating_runtime, "after the delegate").await;

        // The host's own notice to the same receiving member, through the
        // typed host entry with the operator's mark, commits where the
        // marked public send committed nothing. Nothing delivers it here.
        let notice = state
            .mob_member_send_keyed_notice_as_host(
                &mob_id,
                receiver.clone(),
                ContentInput::from("stop the rollout"),
                meerkat_runtime::OperatorNoticeMark::Urgent,
                "host-notice-key",
            )
            .await
            .expect("the host's notice to the receiving member commits");
        assert_eq!(
            notice.status,
            meerkat_contracts::WireContinuationStatus::Pending,
            "nothing delivers it here"
        );
    }
}
