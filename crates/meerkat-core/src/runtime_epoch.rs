//! Runtime epoch identity and session runtime bindings.
//!
//! A runtime epoch identifies a continuous async-ordering domain for a session.
//! `SessionRuntimeBindings` bundles the epoch-local runtime facts that the
//! factory consumes but never creates for runtime-backed surfaces.
//!
//! Design rule: one build consumes bindings, it does not create them.

use std::any::Any;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::completion_feed::CompletionSeq;
use crate::handles::{
    CommsDrainHandle, ExternalToolSurfaceHandle, GeneratedAuthLeaseHandle,
    GeneratedPeerCommsInstallFactory, InteractionStreamHandle, McpServerLifecycleHandle,
    ModelRoutingHandle, PeerCommsHandle, PeerCommsInstallTarget, PeerInteractionHandle,
    SessionAdmissionHandle, SessionClaimHandle, SessionContextHandle, TurnStateHandle,
};
use crate::hooks::PostCommitHookDispatcher;
use crate::ops_lifecycle::CompletionCursorConsumer;
use crate::ops_lifecycle::OpsLifecycleRegistry;
use crate::tool_scope::GeneratedToolVisibilityOwner;
use crate::types::SessionId;

/// Unique identifier for a runtime epoch (UUID v7 for time-ordering).
///
/// A runtime epoch identifies a continuous async-ordering domain. The same
/// session may span multiple epochs (e.g., after reset or process restart
/// without durable recovery). The same identity may span multiple sessions
/// and epochs.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RuntimeEpochId(pub Uuid);

impl RuntimeEpochId {
    /// Create a new epoch ID using UUID v7.
    pub fn new() -> Self {
        Self(crate::time_compat::new_uuid_v7())
    }

    /// Create from an existing UUID.
    pub fn from_uuid(uuid: Uuid) -> Self {
        Self(uuid)
    }
}

impl Default for RuntimeEpochId {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Display for RuntimeEpochId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Projection of generated completion-consumer cursor state for the epoch.
///
/// The generated ops-lifecycle authority owns cursor truth. This struct is a
/// lock-free cache updated only after that authority emits cursor-advanced
/// feedback, then read by consumers that need a local starting watermark.
pub struct EpochCursorState {
    /// Agent's `applied_cursor` — projected after generated authority accepts it.
    agent_applied_cursor: AtomicU64,
    /// Runtime loop's `observed_seq` — projected after generated authority accepts it.
    runtime_observed_seq: AtomicU64,
    /// Runtime loop's `last_injected_seq` — projected after generated authority accepts it.
    runtime_last_injected_seq: AtomicU64,
}

impl EpochCursorState {
    /// Create fresh cursor state (all zeros).
    pub fn new() -> Self {
        Self {
            agent_applied_cursor: AtomicU64::new(0),
            runtime_observed_seq: AtomicU64::new(0),
            runtime_last_injected_seq: AtomicU64::new(0),
        }
    }

    /// Create a projection from generated-recovered cursor values.
    pub fn from_recovered(
        agent_applied_cursor: CompletionSeq,
        runtime_observed_seq: CompletionSeq,
        runtime_last_injected_seq: CompletionSeq,
    ) -> Self {
        Self {
            agent_applied_cursor: AtomicU64::new(agent_applied_cursor),
            runtime_observed_seq: AtomicU64::new(runtime_observed_seq),
            runtime_last_injected_seq: AtomicU64::new(runtime_last_injected_seq),
        }
    }

    /// Project a cursor value accepted by generated machine authority.
    #[doc(hidden)]
    pub fn project_authorized_completion_cursor(
        &self,
        consumer: CompletionCursorConsumer,
        cursor: CompletionSeq,
    ) {
        match consumer {
            CompletionCursorConsumer::AgentApplied => {
                self.agent_applied_cursor.store(cursor, Ordering::Release);
            }
            CompletionCursorConsumer::RuntimeObserved => {
                self.runtime_observed_seq.store(cursor, Ordering::Release);
            }
            CompletionCursorConsumer::RuntimeInjected => {
                self.runtime_last_injected_seq
                    .store(cursor, Ordering::Release);
            }
        }
    }
}

impl Default for EpochCursorState {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for EpochCursorState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EpochCursorState")
            .field(
                "agent_applied_cursor",
                &self.agent_applied_cursor.load(Ordering::Relaxed),
            )
            .field(
                "runtime_observed_seq",
                &self.runtime_observed_seq.load(Ordering::Relaxed),
            )
            .field(
                "runtime_last_injected_seq",
                &self.runtime_last_injected_seq.load(Ordering::Relaxed),
            )
            .finish()
    }
}

/// Serializable snapshot of cursor values, captured for persistence.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EpochCursorSnapshot {
    pub agent_applied_cursor: CompletionSeq,
    pub runtime_observed_seq: CompletionSeq,
    pub runtime_last_injected_seq: CompletionSeq,
}

/// Bundle of epoch-local runtime facts.
///
/// Created by the runtime epoch owner, consumed by the factory. The factory
/// never creates competing registries when it receives this bundle.
///
/// `SessionRuntimeBindings` is opaque so downstream callers cannot assemble a
/// fake machine-owned binding bundle. The factory validates both the session id
/// and the runtime-private authority witness before consuming the handles.
pub struct SessionRuntimeBindings {
    /// Session this binding was prepared for. Factory validates this matches
    /// the session being built.
    session_id: SessionId,
    /// Epoch identity — stable across rebuilds within the same epoch,
    /// rotated on reset/restart-without-recovery.
    epoch_id: RuntimeEpochId,
    /// Canonical ops lifecycle registry for this epoch.
    ops_lifecycle: Arc<dyn OpsLifecycleRegistry>,
    /// Shared consumer cursor state for this epoch.
    cursor_state: Arc<EpochCursorState>,
    /// Canonical durable tool-visibility owner for this session/runtime binding.
    tool_visibility_owner: GeneratedToolVisibilityOwner,
    /// Turn-execution DSL handle (Phase 5F/0 addition).
    turn_state: Arc<dyn TurnStateHandle>,
    /// Comms drain lifecycle DSL handle (Phase 5F/0 addition).
    comms_drain: Arc<dyn CommsDrainHandle>,
    /// External tool surface DSL handle (Phase 5F/0 addition).
    external_tool_surface: Arc<dyn ExternalToolSurfaceHandle>,
    /// Peer comms classification handle plus generated owner token for
    /// peer-projection trust mutations authorized by the same MeerkatMachine
    /// authority.
    peer_comms_install: GeneratedPeerCommsInstallFactory,
    /// Session turn-admission DSL handle (Phase 5F/0 addition).
    session_admission: Arc<dyn SessionAdmissionHandle>,
    /// Session model-routing baseline DSL handle.
    ///
    /// The factory sets this after resolving the concrete LLM identity so
    /// runtime-backed tool resolution observes a machine-owned baseline.
    model_routing: Arc<dyn ModelRoutingHandle>,
    /// Cancellation-safe durable sticky-fallback transaction coordinator.
    sticky_model_fallback_commit_coordinator:
        Arc<dyn crate::handles::StickyModelFallbackCommitCoordinator>,
    /// Auth lease lifecycle DSL handle (Phase 1.5-rev addition).
    auth_lease: GeneratedAuthLeaseHandle,
    /// MCP server lifecycle DSL handle (Phase 5G / T5g addition).
    ///
    /// Routes per-server MCP handshake events into the session's MeerkatMachine
    /// DSL (`mcp_server_states` substate) and exposes the `PendingConnect` set
    /// to the agent loop for the `[MCP_PENDING]` system-notice toggle.
    mcp_server_lifecycle: Arc<dyn McpServerLifecycleHandle>,
    /// Peer interaction lifecycle DSL handle (W1-A / issue #264).
    ///
    /// Any session-owned runtime binding that can emit semantic peer
    /// request/response receipts carries this handle. Standalone/embedded
    /// builds without bindings are transport-only unless they explicitly
    /// prepare an ephemeral machine authority and use `SessionOwned`.
    peer_interaction: Arc<dyn PeerInteractionHandle>,
    /// Session-context advancement DSL handle (W2-E / issue #264).
    ///
    /// Fires `AdvanceSessionContext` at every canonical session-truth
    /// mutation site so the realtime projection consumer can subscribe to
    /// a typed `SessionContextAdvanced` effect instead of polling a watch
    /// channel. Shares the same `HandleDslAuthority` as the other handles.
    session_context: Arc<dyn SessionContextHandle>,
    /// Session-identity claim handle owned by the runtime (dogma #2).
    ///
    /// Comms runtimes built for this session acquire their typed
    /// [`SessionClaim`] through this handle. The canonical owner lives on
    /// `MeerkatMachine` so per-process uniqueness is enforced by the
    /// runtime, not by process-global shell statics.
    ///
    /// [`SessionClaim`]: crate::handles::SessionClaim
    session_claim_handle: Arc<dyn SessionClaimHandle>,
    /// Interaction stream lifecycle DSL handle (U6 / dogma #5).
    ///
    /// Required with session-owned peer request/response semantics so stream
    /// reservations remain a projection of machine state.
    interaction_stream: Arc<dyn InteractionStreamHandle>,
    /// Resultful handoff authorizing durable compaction transcript+memory
    /// pairs for this exact session/runtime epoch.
    compaction_commit_coordinator: Arc<dyn crate::memory::CompactionCommitCoordinator>,
    /// Mechanical observe-only dispatcher shared with the runtime owner.
    post_commit_hooks: Arc<PostCommitHookDispatcher>,
    /// Hand-off of the session's interrupted-run evidence from agent
    /// construction (host process custody) to runtime materialization.
    interrupted_tool_evidence: Arc<crate::tool_process::InterruptedToolEvidenceSlot>,
    /// The slot of the session's outer bound on its tool calls: a host that
    /// runs the session for a bounded caller sets it, the session's agent
    /// loop reads it. Process-local and never persisted.
    tool_call_outer_bound: Arc<crate::ToolCallOuterBoundSlot>,
    /// Present only when the runtime has an installed native work host: the
    /// host's authority for each configured MCP server of this session,
    /// asked before discovery, spawn or first use. A configured row is not
    /// authority. `None` keeps the ungoverned behavior.
    configured_mcp_attachment:
        Option<Arc<dyn crate::mcp_attachment::ConfiguredMcpAttachmentAuthority>>,
    /// The session registration's tool-surface gate slot, when the runtime
    /// has one: a gate its trusted host installed is asked on the agent's
    /// prepared surface before the agent is finished.
    tool_surface_gate: Option<crate::tool_surface::ToolSurfaceGateSlot>,
    /// The session registration's MCP observation slot, when the runtime has
    /// one: the factory installs each finished construction's MCP adapter.
    mcp_observation: Option<crate::mcp_observation::McpObservationSlot>,
    /// The session's scoped tool grants, when the runtime has a grant
    /// service: a build's grant gate reads them at every model-request
    /// boundary and before every gated dispatch. `None` refuses a gated
    /// build.
    tool_grants: Option<Arc<dyn crate::tool_grant::SessionToolGrants>>,
    /// A host's request that the build which consumes these bindings bind the
    /// session's comms listeners with their accept held
    /// ([`Self::request_peer_listener_hold`]). Shared by every clone and
    /// taken once, by that build.
    peer_listener_hold: Arc<std::sync::atomic::AtomicBool>,
    runtime_authority: Arc<dyn Any + Send + Sync>,
}

impl SessionRuntimeBindings {
    /// Construct bindings from the runtime crate after `MeerkatMachine` has
    /// prepared the session epoch and minted its private authority witness.
    ///
    /// Public callers can name this function, but cannot satisfy the factory's
    /// runtime authority check without a witness minted by `meerkat-runtime`.
    #[doc(hidden)]
    #[allow(clippy::too_many_arguments)]
    pub fn __from_runtime_authority(
        session_id: SessionId,
        epoch_id: RuntimeEpochId,
        ops_lifecycle: Arc<dyn OpsLifecycleRegistry>,
        cursor_state: Arc<EpochCursorState>,
        tool_visibility_owner: GeneratedToolVisibilityOwner,
        turn_state: Arc<dyn TurnStateHandle>,
        comms_drain: Arc<dyn CommsDrainHandle>,
        external_tool_surface: Arc<dyn ExternalToolSurfaceHandle>,
        peer_comms_install: GeneratedPeerCommsInstallFactory,
        session_admission: Arc<dyn SessionAdmissionHandle>,
        model_routing: Arc<dyn ModelRoutingHandle>,
        sticky_model_fallback_commit_coordinator: Arc<
            dyn crate::handles::StickyModelFallbackCommitCoordinator,
        >,
        auth_lease: GeneratedAuthLeaseHandle,
        mcp_server_lifecycle: Arc<dyn McpServerLifecycleHandle>,
        peer_interaction: Arc<dyn PeerInteractionHandle>,
        session_context: Arc<dyn SessionContextHandle>,
        session_claim_handle: Arc<dyn SessionClaimHandle>,
        interaction_stream: Arc<dyn InteractionStreamHandle>,
        compaction_commit_coordinator: Arc<dyn crate::memory::CompactionCommitCoordinator>,
        post_commit_hooks: Arc<PostCommitHookDispatcher>,
        runtime_authority: Arc<dyn Any + Send + Sync>,
    ) -> Self {
        Self {
            session_id,
            epoch_id,
            ops_lifecycle,
            cursor_state,
            tool_visibility_owner,
            turn_state,
            comms_drain,
            external_tool_surface,
            peer_comms_install,
            session_admission,
            model_routing,
            sticky_model_fallback_commit_coordinator,
            auth_lease,
            mcp_server_lifecycle,
            peer_interaction,
            session_context,
            session_claim_handle,
            interaction_stream,
            compaction_commit_coordinator,
            post_commit_hooks,
            interrupted_tool_evidence: Arc::default(),
            tool_call_outer_bound: Arc::default(),
            configured_mcp_attachment: None,
            tool_surface_gate: None,
            mcp_observation: None,
            tool_grants: None,
            peer_listener_hold: Arc::default(),
            runtime_authority,
        }
    }

    /// Ask the build that consumes these bindings to bind the session's comms
    /// listeners with their accept held, until the host calls
    /// [`release_held_listeners`](crate::agent::CommsRuntime::release_held_listeners)
    /// on the session's comms runtime.
    ///
    /// For a host that restores the session's trust rows after the session is
    /// built. The request is taken by one build
    /// ([`Self::take_peer_listener_hold_request`]): a later build from a
    /// clone of these bindings accepts at once unless the host asks again. A
    /// host that asks owes the release: until it comes, connections wait in
    /// the listeners' queues. A session that ends first closes its listeners.
    pub fn request_peer_listener_hold(&self) {
        self.peer_listener_hold
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Take the host's request for held comms listeners: `true` once per
    /// request. The factory calls it when it builds the session.
    pub fn take_peer_listener_hold_request(&self) -> bool {
        self.peer_listener_hold
            .swap(false, std::sync::atomic::Ordering::SeqCst)
    }

    /// Carry the session registration's tool-surface gate slot. Set by the
    /// runtime when it prepares bindings for a registration.
    #[doc(hidden)]
    #[must_use]
    pub fn __with_tool_surface_gate(
        mut self,
        slot: crate::tool_surface::ToolSurfaceGateSlot,
    ) -> Self {
        self.tool_surface_gate = Some(slot);
        self
    }

    /// Carry the session registration's MCP observation slot. Set by the
    /// runtime when it prepares bindings for a registration.
    #[doc(hidden)]
    #[must_use]
    pub fn __with_mcp_observation_slot(
        mut self,
        slot: crate::mcp_observation::McpObservationSlot,
    ) -> Self {
        self.mcp_observation = Some(slot);
        self
    }

    /// The session registration's MCP observation slot, if the runtime has
    /// one.
    pub fn mcp_observation_slot(&self) -> Option<&crate::mcp_observation::McpObservationSlot> {
        self.mcp_observation.as_ref()
    }

    /// Carry the session's scoped tool grants. Set by the runtime when it
    /// prepares bindings on a machine with a grant service.
    #[doc(hidden)]
    #[must_use]
    pub fn __with_tool_grants(
        mut self,
        grants: Arc<dyn crate::tool_grant::SessionToolGrants>,
    ) -> Self {
        self.tool_grants = Some(grants);
        self
    }

    /// The session's scoped tool grants, if the runtime has a grant service.
    pub fn tool_grants(&self) -> Option<&Arc<dyn crate::tool_grant::SessionToolGrants>> {
        self.tool_grants.as_ref()
    }

    /// The tool-surface gate installed for this session's registration, if
    /// any.
    pub fn tool_surface_gate(&self) -> Option<Arc<dyn crate::tool_surface::ToolSurfaceGate>> {
        self.tool_surface_gate
            .as_ref()
            .and_then(crate::tool_surface::ToolSurfaceGateSlot::current)
    }

    /// Install the governed runtime's configured-attachment authority. Set
    /// by the runtime when it prepares bindings on a governed machine.
    #[doc(hidden)]
    #[must_use]
    pub fn __with_configured_mcp_attachment(
        mut self,
        authority: Arc<dyn crate::mcp_attachment::ConfiguredMcpAttachmentAuthority>,
    ) -> Self {
        self.configured_mcp_attachment = Some(authority);
        self
    }

    /// The governed runtime's authority for configured MCP servers, if any.
    pub fn configured_mcp_attachment(
        &self,
    ) -> Option<&Arc<dyn crate::mcp_attachment::ConfiguredMcpAttachmentAuthority>> {
        self.configured_mcp_attachment.as_ref()
    }

    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    pub fn epoch_id(&self) -> &RuntimeEpochId {
        &self.epoch_id
    }

    pub fn ops_lifecycle(&self) -> &Arc<dyn OpsLifecycleRegistry> {
        &self.ops_lifecycle
    }

    pub fn cursor_state(&self) -> &Arc<EpochCursorState> {
        &self.cursor_state
    }

    pub fn tool_visibility_owner(&self) -> &GeneratedToolVisibilityOwner {
        &self.tool_visibility_owner
    }

    pub fn turn_state(&self) -> &Arc<dyn TurnStateHandle> {
        &self.turn_state
    }

    pub fn comms_drain(&self) -> &Arc<dyn CommsDrainHandle> {
        &self.comms_drain
    }

    pub fn external_tool_surface(&self) -> &Arc<dyn ExternalToolSurfaceHandle> {
        &self.external_tool_surface
    }

    pub fn peer_comms(&self) -> &Arc<dyn PeerCommsHandle> {
        self.peer_comms_install.peer_comms_handle()
    }

    pub fn install_peer_comms_on(
        &self,
        target: &(dyn PeerCommsInstallTarget + '_),
    ) -> Result<(), String> {
        self.peer_comms_install.install_on_target(target)
    }

    pub fn session_admission(&self) -> &Arc<dyn SessionAdmissionHandle> {
        &self.session_admission
    }

    pub fn model_routing(&self) -> &Arc<dyn ModelRoutingHandle> {
        &self.model_routing
    }

    pub fn sticky_model_fallback_commit_coordinator(
        &self,
    ) -> &Arc<dyn crate::handles::StickyModelFallbackCommitCoordinator> {
        &self.sticky_model_fallback_commit_coordinator
    }

    pub fn auth_lease(&self) -> &GeneratedAuthLeaseHandle {
        &self.auth_lease
    }

    pub fn mcp_server_lifecycle(&self) -> &Arc<dyn McpServerLifecycleHandle> {
        &self.mcp_server_lifecycle
    }

    pub fn peer_interaction(&self) -> &Arc<dyn PeerInteractionHandle> {
        &self.peer_interaction
    }

    pub fn session_context(&self) -> &Arc<dyn SessionContextHandle> {
        &self.session_context
    }

    pub fn session_claim_handle(&self) -> &Arc<dyn SessionClaimHandle> {
        &self.session_claim_handle
    }

    pub fn interaction_stream(&self) -> &Arc<dyn InteractionStreamHandle> {
        &self.interaction_stream
    }

    pub fn compaction_commit_coordinator(
        &self,
    ) -> &Arc<dyn crate::memory::CompactionCommitCoordinator> {
        &self.compaction_commit_coordinator
    }

    pub fn post_commit_hooks(&self) -> &Arc<PostCommitHookDispatcher> {
        &self.post_commit_hooks
    }

    /// Hand-off slot for the session's interrupted-run evidence, shared by
    /// every clone of these bindings. The agent builder installs the host's
    /// evidence store; runtime materialization settles it before serving.
    pub fn interrupted_tool_evidence(
        &self,
    ) -> &Arc<crate::tool_process::InterruptedToolEvidenceSlot> {
        &self.interrupted_tool_evidence
    }

    /// The slot of the session's outer bound on its tool calls, shared by
    /// every clone of these bindings ([`crate::ToolCallOuterBoundSlot`]).
    /// The agent builder hands it to the agent loop; a host that runs the
    /// session for a bounded caller sets the bound through the runtime that
    /// holds the session's bindings.
    pub fn tool_call_outer_bound(&self) -> &Arc<crate::ToolCallOuterBoundSlot> {
        &self.tool_call_outer_bound
    }

    #[doc(hidden)]
    pub fn __runtime_authority(&self) -> &(dyn Any + Send + Sync) {
        self.runtime_authority.as_ref()
    }

    /// Clone the epoch-local mechanical handle bundle while replacing only
    /// the runtime-private materialization authority.
    ///
    /// Runtime owners use this to reconstruct a service actor for the same
    /// exact epoch/attachment without minting competing handle identities.
    /// Public callers still cannot manufacture an authority accepted by the
    /// runtime-backed factory.
    #[doc(hidden)]
    pub fn __clone_with_runtime_authority(
        &self,
        runtime_authority: Arc<dyn Any + Send + Sync>,
    ) -> Self {
        Self {
            session_id: self.session_id.clone(),
            epoch_id: self.epoch_id.clone(),
            ops_lifecycle: Arc::clone(&self.ops_lifecycle),
            cursor_state: Arc::clone(&self.cursor_state),
            tool_visibility_owner: self.tool_visibility_owner.clone(),
            turn_state: Arc::clone(&self.turn_state),
            comms_drain: Arc::clone(&self.comms_drain),
            external_tool_surface: Arc::clone(&self.external_tool_surface),
            peer_comms_install: self.peer_comms_install.clone(),
            session_admission: Arc::clone(&self.session_admission),
            model_routing: Arc::clone(&self.model_routing),
            sticky_model_fallback_commit_coordinator: Arc::clone(
                &self.sticky_model_fallback_commit_coordinator,
            ),
            auth_lease: self.auth_lease.clone(),
            mcp_server_lifecycle: Arc::clone(&self.mcp_server_lifecycle),
            peer_interaction: Arc::clone(&self.peer_interaction),
            session_context: Arc::clone(&self.session_context),
            session_claim_handle: Arc::clone(&self.session_claim_handle),
            interaction_stream: Arc::clone(&self.interaction_stream),
            compaction_commit_coordinator: Arc::clone(&self.compaction_commit_coordinator),
            post_commit_hooks: Arc::clone(&self.post_commit_hooks),
            interrupted_tool_evidence: Arc::clone(&self.interrupted_tool_evidence),
            tool_call_outer_bound: Arc::clone(&self.tool_call_outer_bound),
            configured_mcp_attachment: self.configured_mcp_attachment.clone(),
            tool_surface_gate: self.tool_surface_gate.clone(),
            mcp_observation: self.mcp_observation.clone(),
            tool_grants: self.tool_grants.clone(),
            peer_listener_hold: Arc::clone(&self.peer_listener_hold),
            runtime_authority,
        }
    }
}

impl Clone for SessionRuntimeBindings {
    fn clone(&self) -> Self {
        self.__clone_with_runtime_authority(Arc::clone(&self.runtime_authority))
    }
}

impl std::fmt::Debug for SessionRuntimeBindings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionRuntimeBindings")
            .field("session_id", &self.session_id)
            .field("epoch_id", &self.epoch_id)
            .field("ops_lifecycle", &"<dyn OpsLifecycleRegistry>")
            .field("cursor_state", &self.cursor_state)
            .field("tool_visibility_owner", &"<dyn ToolVisibilityOwner>")
            .field("turn_state", &"<dyn TurnStateHandle>")
            .field("comms_drain", &"<dyn CommsDrainHandle>")
            .field("external_tool_surface", &"<dyn ExternalToolSurfaceHandle>")
            .field("peer_comms", &"<dyn PeerCommsHandle>")
            .field("session_admission", &"<dyn SessionAdmissionHandle>")
            .field("model_routing", &"<dyn ModelRoutingHandle>")
            .field(
                "sticky_model_fallback_commit_coordinator",
                &"<dyn StickyModelFallbackCommitCoordinator>",
            )
            .field("auth_lease", &"<dyn AuthLeaseHandle>")
            .field("mcp_server_lifecycle", &"<dyn McpServerLifecycleHandle>")
            .field("peer_interaction", &"<dyn PeerInteractionHandle>")
            .field("session_context", &"<dyn SessionContextHandle>")
            .field("session_claim_handle", &"<dyn SessionClaimHandle>")
            .field("interaction_stream", &"<dyn InteractionStreamHandle>")
            .field(
                "compaction_commit_coordinator",
                &"<dyn CompactionCommitCoordinator>",
            )
            .field("tool_grants", &self.tool_grants.is_some())
            .finish()
    }
}

/// Discriminant for how the factory should resolve async-operation lifecycle resources.
///
/// - `StandaloneEphemeral`: factory creates local-only ephemeral bindings for
///   non-comms semantics. Comms peer request/response remains transport-only
///   unless the host prepares explicit `SessionOwned` authority.
/// - `SessionOwned`: factory consumes pre-created bindings from the runtime
///   epoch owner. Never creates a competing registry.
///
/// The `SessionOwned` variant is intentionally large — it carries the full
/// bundle of Arc-wrapped DSL handles and registries. Every value passes
/// through the factory exactly once, never lands in a collection, so paying
/// for an extra heap indirection on every construction would regress the hot
/// path. The `StandaloneEphemeral` path only appears in tests and
/// standalone embedded runs that do not need semantic peer request/response
/// authority.
#[allow(clippy::large_enum_variant)]
pub enum RuntimeBuildMode {
    /// Standalone: factory creates local-only ephemeral bindings.
    StandaloneEphemeral,
    /// Runtime-backed: factory consumes pre-created bindings. The epoch_id
    /// and session_id serve as identity witnesses.
    SessionOwned(SessionRuntimeBindings),
}

impl Clone for RuntimeBuildMode {
    fn clone(&self) -> Self {
        match self {
            Self::StandaloneEphemeral => Self::StandaloneEphemeral,
            Self::SessionOwned(b) => Self::SessionOwned(b.clone()),
        }
    }
}

impl std::fmt::Debug for RuntimeBuildMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::StandaloneEphemeral => write!(f, "StandaloneEphemeral"),
            Self::SessionOwned(b) => f
                .debug_tuple("SessionOwned")
                .field(&b.session_id)
                .field(&b.epoch_id)
                .finish(),
        }
    }
}
